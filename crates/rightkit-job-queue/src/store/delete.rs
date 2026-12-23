//! Owned cleanup for `JobStore::delete`: the store removes the job's artifact files and
//! scratch directory, inside the roots the application configured and nowhere else.
//!
//! Crash safety. A delete runs in three steps, each of which can be repeated:
//! 1. one transaction validates every path, cancels a live job and records the job in the
//!    crate-owned `rk_job_deleting` table (the "deleting" mark);
//! 2. the files are removed (a missing file counts as already gone);
//! 3. one transaction removes the job's rows and the mark.
//!
//! A crash after step 1 leaves the job row, its artifact rows and the mark, so
//! [`JobStore::finish_deletions`] can run steps 2 and 3 again. The job stays visible (terminal,
//! `cancelled` if it was live) until step 3.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use rightkit_db::rusqlite::{params, OptionalExtension};
use rightkit_db::write_txn;

use super::{artifact_row, JobStore, PruneReport, Transition, CANCELLED};
use crate::error::{JobError, JobResult};

/// Crate-owned side table: jobs whose deletion has begun and not finished.
pub const DELETING_TABLE: &str = "rk_job_deleting";

pub(super) const DELETING_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS rk_job_deleting (
  job_id TEXT PRIMARY KEY,
  keep_files INTEGER NOT NULL DEFAULT 0,
  started_at TEXT NOT NULL
);
";

/// Stable error code: an artifact path is not inside the configured roots, or reaches outside
/// them through a symlink or `..`. Nothing was deleted.
pub const PATH_OUTSIDE_ROOT: &str = "path_outside_root";

/// Options for [`JobStore::delete_with`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeleteOptions {
    /// Remove the job's rows but leave its artifact files and scratch directory alone (the
    /// behaviour of `delete` before the store owned cleanup).
    pub keep_files: bool,
}

/// What a delete removed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeleteReport {
    /// The rows removed (jobs, events, artifact rows with their paths, submissions).
    pub prune: PruneReport,
    /// Artifact files or directories removed, as recorded on the artifact rows, followed by the
    /// per-request work directories removed (`<work_root>/<request_id>`, see
    /// [`crate::StoreConfig::work_root`]).
    pub removed: Vec<PathBuf>,
    /// Artifact paths that were already missing.
    pub already_gone: Vec<PathBuf>,
    /// Artifact paths left in place: `keep_files` was set, no root is configured on the
    /// store, or the path could not be handled after the rows went (a late artifact).
    pub kept: Vec<PathBuf>,
    /// Artifact paths also recorded by another job: left in place for it.
    pub shared: Vec<PathBuf>,
    /// The per-job scratch directory removed (`<scratch_root>/<job_id>`), if there was one.
    pub scratch_removed: Option<PathBuf>,
}

#[derive(Default)]
struct Plan {
    /// (path as recorded, resolved target) of files owned by this job alone.
    targets: Vec<(PathBuf, PathBuf)>,
    shared: Vec<PathBuf>,
    /// `<artifact_root>/<job_id>` directories, removed only when empty.
    job_dirs: Vec<PathBuf>,
    /// `<scratch_root>/<job_id>`.
    scratch: Option<PathBuf>,
    /// `<work_root>/<request_id>` for each configured work root.
    work_dirs: Vec<PathBuf>,
}

enum Removal {
    Removed,
    Gone,
}

/// `p` with its existing ancestors resolved through symlinks and the not-yet-existing tail
/// appended unchanged (the tail contains no `..`: callers reject it first).
fn canonical_deep(p: &Path) -> JobResult<PathBuf> {
    let mut rest: Vec<OsString> = Vec::new();
    let mut cur = p.to_path_buf();
    loop {
        match std::fs::canonicalize(&cur) {
            Ok(mut out) => {
                for part in rest.iter().rev() {
                    out.push(part);
                }
                return Ok(out);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = cur.file_name().map(|n| n.to_owned()) else {
                    return Err(JobError::new(
                        PATH_OUTSIDE_ROOT,
                        format!("cannot resolve {}", p.display()),
                    ));
                };
                rest.push(name);
                if !cur.pop() {
                    return Err(JobError::new(
                        PATH_OUTSIDE_ROOT,
                        format!("cannot resolve {}", p.display()),
                    ));
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// The path to act on for the recorded artifact `p`: its parent resolved through symlinks, the
/// final component kept as is (a symlink there is unlinked, never followed). Refused unless it
/// lies strictly inside one of the canonical `roots`.
fn resolve_inside(p: &Path, roots: &[PathBuf]) -> JobResult<PathBuf> {
    let outside = |why: &str| {
        JobError::new(
            PATH_OUTSIDE_ROOT,
            format!("artifact path {} {why}; nothing was deleted", p.display()),
        )
    };
    if !p.is_absolute() {
        return Err(outside("is not absolute"));
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(outside("contains .."));
    }
    let name = p.file_name().ok_or_else(|| outside("has no file name"))?;
    let parent = p.parent().ok_or_else(|| outside("has no parent"))?;
    let target = canonical_deep(parent)?.join(name);
    if roots.iter().any(|r| target != *r && target.starts_with(r)) {
        Ok(target)
    } else {
        Err(outside(
            "is outside the configured artifact and scratch roots",
        ))
    }
}

/// `id` as a single plain path component, or `None` (a job id like `../x` gets no directory
/// cleanup).
pub(super) fn single_component(id: &str) -> Option<&str> {
    let mut comps = Path::new(id).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(n)), None) if n == std::ffi::OsStr::new(id) => Some(id),
        _ => None,
    }
}

fn remove_target(t: &Path) -> JobResult<Removal> {
    match std::fs::symlink_metadata(t) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Removal::Gone),
        Err(e) => Err(e.into()),
        Ok(m) => {
            let ft = m.file_type();
            let res = if ft.is_dir() {
                // Real directory (not a link): std's remove_dir_all does not follow links inside.
                std::fs::remove_dir_all(t)
            } else {
                // File or symlink: unlink only. A directory symlink needs remove_dir on Windows.
                std::fs::remove_file(t).or_else(|e| {
                    if ft.is_symlink() {
                        std::fs::remove_dir(t)
                    } else {
                        Err(e)
                    }
                })
            };
            match res {
                Ok(()) => Ok(Removal::Removed),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Removal::Gone),
                Err(e) => Err(e.into()),
            }
        }
    }
}

impl JobStore {
    fn files_managed(&self) -> bool {
        !self.cfg.artifact_roots.is_empty()
            || self.cfg.scratch_root.is_some()
            || !self.cfg.work_roots.is_empty()
    }

    fn work_roots_canonical(&self) -> JobResult<Vec<PathBuf>> {
        self.cfg
            .work_roots
            .iter()
            .map(|r| canonical_deep(r))
            .collect()
    }

    fn artifact_roots_canonical(&self) -> JobResult<Vec<PathBuf>> {
        self.cfg
            .artifact_roots
            .iter()
            .map(|r| canonical_deep(r))
            .collect()
    }

    fn all_roots_canonical(&self) -> JobResult<Vec<PathBuf>> {
        let mut roots = self.artifact_roots_canonical()?;
        if let Some(s) = &self.cfg.scratch_root {
            roots.push(canonical_deep(s)?);
        }
        roots.extend(self.work_roots_canonical()?);
        Ok(roots)
    }

    /// Resolve and validate everything `job_id` owns on disk. Refuses with
    /// [`PATH_OUTSIDE_ROOT`] before anything is touched.
    fn plan_deletion(
        &self,
        conn: &rightkit_db::rusqlite::Connection,
        job_id: &str,
    ) -> JobResult<Plan> {
        let roots = self.all_roots_canonical()?;
        let mut st = conn.prepare(&self.art_sql("WHERE job_id=?1 ORDER BY created_at, rowid"))?;
        let arts = st
            .query_map([job_id], artifact_row)?
            .collect::<Result<Vec<_>, _>>()?;
        let mut plan = Plan::default();
        for a in arts {
            let recorded = PathBuf::from(&a.path);
            let target = resolve_inside(&recorded, &roots)?;
            let others: i64 = conn.query_row(
                &format!(
                    "SELECT COUNT(*) FROM {} WHERE path=?1 AND job_id<>?2",
                    self.cfg.artifacts.table
                ),
                params![a.path, job_id],
                |r| r.get(0),
            )?;
            if others > 0 {
                plan.shared.push(recorded);
            } else if !plan.targets.iter().any(|(_, t)| *t == target) {
                plan.targets.push((recorded, target));
            }
        }
        if let Some(name) = single_component(job_id) {
            for r in self.artifact_roots_canonical()? {
                plan.job_dirs.push(r.join(name));
            }
            if let Some(s) = &self.cfg.scratch_root {
                let dir = canonical_deep(s)?.join(name);
                // Never take a file another job still records down with the scratch directory.
                if !plan.shared.iter().any(|p| p.starts_with(&dir)) {
                    plan.scratch = Some(dir);
                }
            }
        }
        if !self.cfg.work_roots.is_empty() {
            let request_id: Option<String> = conn
                .query_row(
                    &format!("SELECT request_id FROM {} WHERE job_id=?1", self.jt()),
                    [job_id],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten();
            if let Some(name) = request_id.as_deref().and_then(single_component) {
                for root in self.work_roots_canonical()? {
                    let dir = root.join(name);
                    // Never take a file another job still records down with the directory.
                    if !plan.shared.iter().any(|p| p.starts_with(&dir)) {
                        plan.work_dirs.push(dir);
                    }
                }
            }
        }
        Ok(plan)
    }

    /// Step 1 of a delete: validate paths, cancel a live job and mark the job "deleting".
    /// Nothing on disk is touched. [`JobStore::complete_delete`] (or, after a crash,
    /// [`JobStore::finish_deletions`]) does the rest.
    ///
    /// # Errors
    /// `job_not_found`; `illegal_transition` for a held job; [`PATH_OUTSIDE_ROOT`] when a
    /// recorded artifact path is outside the configured roots (checked unless `keep_files`).
    pub fn begin_delete(&self, job_id: &str, opts: &DeleteOptions) -> JobResult<()> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let before = self.load(&tx, job_id)?;
        let mut was_live = false;
        if !before.job.is_terminal() {
            if self.cfg.statuses.is_held(&before.job.status) {
                return Err(JobError::new(
                    "illegal_transition",
                    format!(
                        "job {job_id} is held in {}; resolve it before deleting",
                        before.job.status
                    ),
                ));
            }
            was_live = true;
        }
        if self.files_managed() && !opts.keep_files {
            self.plan_deletion(&tx, job_id)?;
        }
        if was_live {
            self.exec(&tx, &before, &Transition::to(CANCELLED))?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO rk_job_deleting (job_id, keep_files, started_at) VALUES (?1,?2,?3)",
            params![job_id, opts.keep_files as i64, self.cfg.now()],
        )?;
        tx.commit()?;
        drop(conn);
        self.settle(job_id, was_live);
        Ok(())
    }

    /// Steps 2 and 3 of a delete begun with [`JobStore::begin_delete`]: remove the files, then
    /// the rows and the mark. Safe to call again after a failure or a crash.
    ///
    /// # Errors
    /// `job_not_found` when no deletion is pending for `job_id`; [`PATH_OUTSIDE_ROOT`] if the
    /// configuration changed since step 1; `io` when a file cannot be removed (the mark stays,
    /// so a later call resumes).
    pub fn complete_delete(&self, job_id: &str) -> JobResult<DeleteReport> {
        let keep: Option<i64> = {
            let conn = self.c();
            conn.query_row(
                "SELECT keep_files FROM rk_job_deleting WHERE job_id=?1",
                [job_id],
                |r| r.get(0),
            )
            .optional()?
        };
        let Some(keep) = keep else {
            return Err(JobError::new(
                "job_not_found",
                format!("no deletion pending for job {job_id}"),
            ));
        };
        let exists: bool = {
            let conn = self.c();
            conn.query_row(
                &format!("SELECT 1 FROM {} WHERE job_id=?1", self.jt()),
                [job_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        };
        if !exists {
            // Pruned or removed another way since the mark was written: only the mark is left.
            self.c()
                .execute("DELETE FROM rk_job_deleting WHERE job_id=?1", [job_id])?;
            return Ok(DeleteReport::default());
        }
        let remove_files = keep == 0 && self.files_managed();
        let mut report = DeleteReport::default();
        let mut handled: Vec<PathBuf> = Vec::new();
        if remove_files {
            let plan = {
                let conn = self.c();
                self.plan_deletion(&conn, job_id)?
            };
            for (recorded, target) in &plan.targets {
                match remove_target(target)? {
                    Removal::Removed => report.removed.push(recorded.clone()),
                    Removal::Gone => report.already_gone.push(recorded.clone()),
                }
                handled.push(recorded.clone());
            }
            handled.extend(plan.shared.iter().cloned());
            report.shared = plan.shared.clone();
            for dir in &plan.job_dirs {
                // Empty directories only: a shared file may live inside.
                if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_dir()) {
                    let _ = std::fs::remove_dir(dir);
                }
            }
            if let Some(dir) = &plan.scratch {
                if let Removal::Removed = remove_target(dir)? {
                    report.scratch_removed = Some(dir.clone());
                }
            }
            for dir in &plan.work_dirs {
                // Reported with the removed files: the work directory is not an artifact row.
                if let Removal::Removed = remove_target(dir)? {
                    report.removed.push(dir.clone());
                }
            }
        }
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let prune = self.remove_jobs(&tx, vec![job_id.to_string()])?;
        tx.commit()?;
        drop(conn);
        // Artifact rows added after the plan was made (a handler still finishing): handle
        // them now that the rows are gone, best effort.
        let roots = if remove_files {
            self.all_roots_canonical().unwrap_or_default()
        } else {
            Vec::new()
        };
        for a in &prune.artifacts {
            let recorded = PathBuf::from(&a.path);
            if handled.contains(&recorded) {
                continue;
            }
            if !remove_files {
                report.kept.push(recorded);
                continue;
            }
            match resolve_inside(&recorded, &roots).and_then(|t| remove_target(&t)) {
                Ok(Removal::Removed) => report.removed.push(recorded),
                Ok(Removal::Gone) => report.already_gone.push(recorded),
                Err(_) => report.kept.push(recorded),
            }
        }
        report.prune = prune;
        Ok(report)
    }

    /// Remove one job and, when the store has artifact or scratch roots configured
    /// ([`crate::StoreConfig::artifact_root`], [`crate::StoreConfig::scratch_root`]), its
    /// files, in the crash-safe order described in the module docs. See [`JobStore::delete`]
    /// for the cancel and held-job rules.
    ///
    /// With no root configured the store cannot tell which paths are the job's own, so no file
    /// is touched (they are listed in [`DeleteReport::kept`]); that is the behaviour before
    /// roots existed.
    ///
    /// # Errors
    /// As [`JobStore::begin_delete`] and [`JobStore::complete_delete`]. After an `io` failure
    /// the deletion is pending: call [`JobStore::finish_deletions`] later.
    pub fn delete_with(&self, job_id: &str, opts: &DeleteOptions) -> JobResult<DeleteReport> {
        self.begin_delete(job_id, opts)?;
        self.complete_delete(job_id)
    }

    /// Ids of jobs whose deletion began and has not finished, oldest first.
    pub fn pending_deletions(&self) -> JobResult<Vec<String>> {
        let conn = self.c();
        let mut st =
            conn.prepare("SELECT job_id FROM rk_job_deleting ORDER BY started_at, rowid")?;
        let ids = st
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ids)
    }

    /// The recovery pass: finish every interrupted deletion. Call it at startup, after opening
    /// the store with the same roots. Each entry is the job id and the outcome of finishing it;
    /// one failure does not stop the others.
    pub fn finish_deletions(&self) -> JobResult<Vec<(String, JobResult<DeleteReport>)>> {
        Ok(self
            .pending_deletions()?
            .into_iter()
            .map(|id| {
                let r = self.complete_delete(&id);
                (id, r)
            })
            .collect())
    }
}

#[cfg(test)]
mod delete_files_tests {
    #![cfg(feature = "store")]
    // `JobStore::delete` owns cleanup of the job's artifact files and scratch directory, inside
    // the configured roots only, in a crash-safe order.

    use std::path::PathBuf;

    use crate::{DeleteOptions, JobStore, NewJob, StoreConfig, PATH_OUTSIDE_ROOT};
    use serde_json::json;

    fn new_job(tag: &str) -> NewJob {
        NewJob {
            request_id: None,
            kind: "scan".into(),
            request: json!({"tag": tag}),
        }
    }

    struct Env {
        dir: tempfile::TempDir,
        artifacts: PathBuf,
        scratch: PathBuf,
    }

    impl Env {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let base = std::fs::canonicalize(dir.path()).unwrap();
            let artifacts = base.join("artifacts");
            let scratch = base.join("scratch");
            std::fs::create_dir_all(&artifacts).unwrap();
            std::fs::create_dir_all(&scratch).unwrap();
            Self {
                dir,
                artifacts,
                scratch,
            }
        }
        fn base(&self) -> PathBuf {
            std::fs::canonicalize(self.dir.path()).unwrap()
        }
        fn cfg(&self) -> StoreConfig {
            StoreConfig::new()
                .artifact_root(&self.artifacts)
                .scratch_root(&self.scratch)
        }
        fn open(&self) -> JobStore {
            JobStore::open_configured(self.base().join("j.db"), self.cfg()).unwrap()
        }
    }

    /// A finished job with one artifact at `<artifacts>/<id>/out.bin` and a scratch directory.
    fn finished(env: &Env, store: &JobStore, tag: &str) -> (String, PathBuf, PathBuf) {
        let id = store.submit(&new_job(tag)).unwrap().0.job_id;
        let art_dir = env.artifacts.join(&id);
        std::fs::create_dir_all(&art_dir).unwrap();
        let file = art_dir.join("out.bin");
        std::fs::write(&file, tag).unwrap();
        store.add_artifact(&id, &file, "text/plain").unwrap();
        let scratch = env.scratch.join(&id);
        std::fs::create_dir_all(scratch.join("sub")).unwrap();
        std::fs::write(scratch.join("sub").join("tmp.dat"), "x").unwrap();
        store.complete(&id, &json!({"tag": tag})).unwrap();
        (id, file, scratch)
    }

    fn job_gone(store: &JobStore, id: &str) -> bool {
        store.get(id).is_err()
    }

    #[test]
    fn delete_removes_artifact_and_scratch_files() {
        let env = Env::new();
        let store = env.open();
        let (id, file, scratch) = finished(&env, &store, "a");
        let report = store.delete_with(&id, &DeleteOptions::default()).unwrap();
        assert!(!file.exists());
        assert!(!scratch.exists());
        assert!(
            !env.artifacts.join(&id).exists(),
            "the emptied job dir goes"
        );
        assert!(env.artifacts.exists() && env.scratch.exists(), "roots stay");
        assert_eq!(report.removed, vec![file]);
        assert_eq!(report.scratch_removed, Some(scratch));
        assert_eq!(report.prune.jobs, vec![id.clone()]);
        assert!(job_gone(&store, &id));
        assert!(store.pending_deletions().unwrap().is_empty());
    }

    #[test]
    fn plain_delete_also_cleans_up_when_roots_are_configured() {
        let env = Env::new();
        let store = env.open();
        let (id, file, scratch) = finished(&env, &store, "b");
        let pr = store.delete(&id).unwrap();
        assert_eq!(pr.artifacts.len(), 1);
        assert!(!file.exists() && !scratch.exists());
    }

    #[test]
    fn keep_files_removes_rows_only() {
        let env = Env::new();
        let store = env.open();
        let (id, file, scratch) = finished(&env, &store, "c");
        let report = store
            .delete_with(&id, &DeleteOptions { keep_files: true })
            .unwrap();
        assert!(file.exists() && scratch.exists());
        assert_eq!(report.kept, vec![file]);
        assert!(report.removed.is_empty() && report.scratch_removed.is_none());
        assert!(job_gone(&store, &id));
    }

    #[test]
    fn a_store_without_roots_leaves_files_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open_configured(dir.path().join("j.db"), StoreConfig::new()).unwrap();
        let id = store.submit(&new_job("d")).unwrap().0.job_id;
        let file = dir.path().join("out.bin");
        std::fs::write(&file, "d").unwrap();
        store.add_artifact(&id, &file, "text/plain").unwrap();
        store.complete(&id, &json!({})).unwrap();
        let report = store.delete_with(&id, &DeleteOptions::default()).unwrap();
        assert!(file.exists());
        assert_eq!(report.kept, vec![file]);
    }

    #[test]
    fn a_path_outside_the_roots_is_an_error_and_deletes_nothing() {
        let env = Env::new();
        let store = env.open();
        let (id, file, scratch) = finished(&env, &store, "e");
        let outside = env.base().join("precious.txt");
        std::fs::write(&outside, "keep me").unwrap();
        store.add_artifact(&id, &outside, "text/plain").unwrap();
        let err = store
            .delete_with(&id, &DeleteOptions::default())
            .unwrap_err();
        assert_eq!(err.code, PATH_OUTSIDE_ROOT);
        assert!(outside.exists() && file.exists() && scratch.exists());
        assert!(!job_gone(&store, &id), "the job is untouched");
        assert!(store.pending_deletions().unwrap().is_empty());
        // The caller can still drop the rows and keep every file.
        store
            .delete_with(&id, &DeleteOptions { keep_files: true })
            .unwrap();
        assert!(outside.exists());
    }

    #[test]
    fn dot_dot_and_relative_paths_are_refused() {
        let env = Env::new();
        let store = env.open();
        let id = store.submit(&new_job("f")).unwrap().0.job_id;
        let outside = env.base().join("precious.txt");
        std::fs::write(&outside, "keep me").unwrap();
        let sneaky: PathBuf = env.artifacts.join("..").join("precious.txt");
        store.add_artifact(&id, &sneaky, "text/plain").unwrap();
        store.complete(&id, &json!({})).unwrap();
        let err = store.delete(&id).unwrap_err();
        assert_eq!(err.code, PATH_OUTSIDE_ROOT);
        assert!(outside.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_directory_cannot_lead_out_of_the_root() {
        use std::os::unix::fs::symlink;
        let env = Env::new();
        let store = env.open();
        let outside_dir = env.base().join("elsewhere");
        std::fs::create_dir_all(&outside_dir).unwrap();
        let secret = outside_dir.join("secret.txt");
        std::fs::write(&secret, "secret").unwrap();
        let link = env.artifacts.join("link");
        symlink(&outside_dir, &link).unwrap();
        let id = store.submit(&new_job("g")).unwrap().0.job_id;
        store
            .add_artifact(&id, &link.join("secret.txt"), "text/plain")
            .unwrap();
        store.complete(&id, &json!({})).unwrap();
        let err = store.delete(&id).unwrap_err();
        assert_eq!(err.code, PATH_OUTSIDE_ROOT);
        assert!(secret.exists());
        assert!(!job_gone(&store, &id));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_artifact_is_unlinked_and_its_target_survives() {
        use std::os::unix::fs::symlink;
        let env = Env::new();
        let store = env.open();
        let target = env.base().join("target.txt");
        std::fs::write(&target, "t").unwrap();
        let link = env.artifacts.join("ln.txt");
        symlink(&target, &link).unwrap();
        let id = store.submit(&new_job("h")).unwrap().0.job_id;
        store.add_artifact(&id, &link, "text/plain").unwrap();
        store.complete(&id, &json!({})).unwrap();
        store.delete(&id).unwrap();
        assert!(
            std::fs::symlink_metadata(&link).is_err(),
            "the link is gone"
        );
        assert!(target.exists(), "what it pointed at is not touched");
    }

    #[cfg(unix)]
    #[test]
    fn a_scratch_symlink_is_unlinked_not_followed() {
        use std::os::unix::fs::symlink;
        let env = Env::new();
        let store = env.open();
        let id = store.submit(&new_job("i")).unwrap().0.job_id;
        let outside_dir = env.base().join("elsewhere");
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::write(outside_dir.join("keep.txt"), "k").unwrap();
        symlink(&outside_dir, env.scratch.join(&id)).unwrap();
        store.complete(&id, &json!({})).unwrap();
        store.delete(&id).unwrap();
        assert!(outside_dir.join("keep.txt").exists());
        assert!(std::fs::symlink_metadata(env.scratch.join(&id)).is_err());
    }

    #[test]
    fn a_file_recorded_by_another_job_is_left_for_it() {
        let env = Env::new();
        let store = env.open();
        let shared = env.artifacts.join("shared.bin");
        std::fs::write(&shared, "s").unwrap();
        let a = store.submit(&new_job("j1")).unwrap().0.job_id;
        let b = store.submit(&new_job("j2")).unwrap().0.job_id;
        store.add_artifact(&a, &shared, "x/y").unwrap();
        store.add_artifact(&b, &shared, "x/y").unwrap();
        store.complete(&a, &json!({})).unwrap();
        store.complete(&b, &json!({})).unwrap();
        let report = store.delete_with(&a, &DeleteOptions::default()).unwrap();
        assert!(shared.exists());
        assert_eq!(report.shared, vec![shared.clone()]);
        store.delete(&b).unwrap();
        assert!(!shared.exists(), "the last job to record it removes it");
    }

    #[test]
    fn an_interrupted_delete_is_finished_by_recovery() {
        let env = Env::new();
        let (id, file, scratch) = {
            let store = env.open();
            let (id, file, scratch) = finished(&env, &store, "k");
            // Step 1 only: the process "dies" before any file is removed.
            store.begin_delete(&id, &DeleteOptions::default()).unwrap();
            assert_eq!(store.pending_deletions().unwrap(), vec![id.clone()]);
            assert!(file.exists() && scratch.exists());
            (id, file, scratch)
        };
        // A partly finished step 2: the artifact is already gone, the scratch directory is not.
        std::fs::remove_file(&file).unwrap();
        let store = env.open();
        assert_eq!(store.pending_deletions().unwrap(), vec![id.clone()]);
        let done = store.finish_deletions().unwrap();
        assert_eq!(done.len(), 1);
        let report = done.into_iter().next().unwrap().1.unwrap();
        assert_eq!(report.already_gone, vec![file]);
        assert_eq!(report.scratch_removed, Some(scratch.clone()));
        assert!(!scratch.exists());
        assert!(job_gone(&store, &id));
        assert!(store.pending_deletions().unwrap().is_empty());
        assert!(store.finish_deletions().unwrap().is_empty());
    }

    #[test]
    fn recovery_honours_keep_files() {
        let env = Env::new();
        let (id, file) = {
            let store = env.open();
            let (id, file, _) = finished(&env, &store, "l");
            store
                .begin_delete(&id, &DeleteOptions { keep_files: true })
                .unwrap();
            (id, file)
        };
        let store = env.open();
        store.finish_deletions().unwrap();
        assert!(file.exists());
        assert!(job_gone(&store, &id));
    }
}

/// `StoreConfig::work_root`: per-request work directories (`<root>/<request_id>`) are claimed by
/// `claimed_paths_with` and removed by `delete`, like the per-job scratch directory. Databases and
/// directories live in a temporary directory.
#[cfg(test)]
mod restored_work_root_tests {
    #![cfg(feature = "store")]
    use std::path::PathBuf;
    use std::sync::Arc;

    use crate::{
        ClaimScope, DeleteOptions, Job, JobControl, JobHandler, JobLocks, JobResult, JobStore,
        NewJob, Runner, StoreConfig, PATH_OUTSIDE_ROOT,
    };
    use serde_json::{json, Value};

    struct Idle;

    impl JobHandler for Idle {
        fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            Ok(json!({}))
        }
    }

    fn new_job(request_id: Option<&str>) -> NewJob {
        NewJob {
            request_id: request_id.map(str::to_string),
            kind: "scrape".into(),
            request: json!({}),
        }
    }

    struct Env {
        _dir: tempfile::TempDir,
        base: PathBuf,
        work: PathBuf,
        store: Arc<JobStore>,
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let work = base.join("output").join("_work");
        std::fs::create_dir_all(&work).unwrap();
        let cfg = StoreConfig::new().work_root(&work);
        let store = Arc::new(JobStore::open_configured(base.join("jobs.db"), cfg).unwrap());
        Env {
            _dir: dir,
            base,
            work,
            store,
        }
    }

    fn work_dir(env: &Env, request_id: &str) -> PathBuf {
        let d = env.work.join(request_id);
        std::fs::create_dir_all(d.join("parts")).unwrap();
        std::fs::write(d.join("parts").join("p0.tmp"), "x").unwrap();
        d
    }

    #[test]
    fn claims_cover_the_work_directory_of_non_terminal_jobs_only_for_that_scope() {
        let env = env();
        let live = env
            .store
            .submit(&new_job(Some("req-live")))
            .unwrap()
            .0
            .job_id;
        let done = env
            .store
            .submit(&new_job(Some("req-done")))
            .unwrap()
            .0
            .job_id;
        env.store.complete(&done, &json!({})).unwrap();
        let _ = live;

        let non_terminal = env
            .store
            .claimed_paths_with(ClaimScope::NonTerminal)
            .unwrap();
        assert_eq!(non_terminal, vec![env.work.join("req-live")]);

        let all = env.store.claimed_paths_with(ClaimScope::All).unwrap();
        assert_eq!(
            all,
            vec![env.work.join("req-live"), env.work.join("req-done")]
        );
    }

    #[test]
    fn a_job_without_a_request_id_or_with_an_unsafe_one_claims_no_work_directory() {
        let env = env();
        env.store.submit(&new_job(None)).unwrap();
        env.store.submit(&new_job(Some("../escape"))).unwrap();
        assert!(env
            .store
            .claimed_paths_with(ClaimScope::All)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_sweep_over_the_work_root_keeps_claimed_directories_and_removes_strays() {
        let env = env();
        let live = work_dir(&env, "req-live");
        let done = work_dir(&env, "req-done");
        let stray = work_dir(&env, "req-stray");
        env.store.submit(&new_job(Some("req-live"))).unwrap();
        let id = env
            .store
            .submit(&new_job(Some("req-done")))
            .unwrap()
            .0
            .job_id;
        env.store.complete(&id, &json!({})).unwrap();

        let runner = Runner::new(
            env.store.clone(),
            JobLocks::new(env.base.join("locks")),
            Arc::new(Idle),
        );
        let removed = runner
            .sweep_unclaimed_with(&env.work, ClaimScope::All)
            .unwrap();
        assert_eq!(removed, vec![stray.clone()]);
        assert!(live.exists() && done.exists() && !stray.exists());
    }

    #[test]
    fn delete_removes_the_work_directory_and_reports_it() {
        let env = env();
        let dir = work_dir(&env, "req-1");
        let other = work_dir(&env, "req-2");
        let id = env.store.submit(&new_job(Some("req-1"))).unwrap().0.job_id;
        env.store.complete(&id, &json!({})).unwrap();

        let report = env
            .store
            .delete_with(&id, &DeleteOptions::default())
            .unwrap();
        assert!(!dir.exists(), "the job's work directory goes");
        assert!(other.exists(), "another request's directory stays");
        assert!(env.work.exists(), "the root stays");
        assert_eq!(report.removed, vec![dir]);
        assert!(env.store.get(&id).is_err());
    }

    #[test]
    fn delete_cancels_a_live_job_and_removes_its_work_directory() {
        let env = env();
        let dir = work_dir(&env, "req-live");
        let id = env
            .store
            .submit(&new_job(Some("req-live")))
            .unwrap()
            .0
            .job_id;
        env.store.delete(&id).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn keep_files_leaves_the_work_directory() {
        let env = env();
        let dir = work_dir(&env, "req-1");
        let id = env.store.submit(&new_job(Some("req-1"))).unwrap().0.job_id;
        env.store.complete(&id, &json!({})).unwrap();
        env.store
            .delete_with(&id, &DeleteOptions { keep_files: true })
            .unwrap();
        assert!(dir.exists());
        assert!(env.store.get(&id).is_err());
    }

    #[test]
    fn a_missing_work_directory_is_not_an_error() {
        let env = env();
        let id = env
            .store
            .submit(&new_job(Some("req-none")))
            .unwrap()
            .0
            .job_id;
        env.store.complete(&id, &json!({})).unwrap();
        let report = env
            .store
            .delete_with(&id, &DeleteOptions::default())
            .unwrap();
        assert!(report.removed.is_empty());
    }

    #[test]
    fn an_artifact_inside_the_work_directory_is_deletable_and_one_outside_every_root_is_refused() {
        let env = env();
        let dir = work_dir(&env, "req-1");
        let part = dir.join("parts").join("p0.tmp");
        let id = env.store.submit(&new_job(Some("req-1"))).unwrap().0.job_id;
        env.store.add_artifact(&id, &part, "text/plain").unwrap();
        env.store.complete(&id, &json!({})).unwrap();

        let outside = env.base.join("precious.txt");
        std::fs::write(&outside, "keep").unwrap();
        env.store.add_artifact(&id, &outside, "text/plain").unwrap();
        let err = env
            .store
            .delete_with(&id, &DeleteOptions::default())
            .unwrap_err();
        assert_eq!(err.code, PATH_OUTSIDE_ROOT);
        assert!(outside.exists() && part.exists() && dir.exists());
    }

    #[test]
    fn a_relative_work_root_is_refused_at_open() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = StoreConfig::new().work_root("relative/_work");
        let err = JobStore::open_configured(dir.path().join("jobs.db"), cfg)
            .err()
            .expect("a relative root is refused");
        assert_eq!(err.code, "config");
    }

    #[test]
    fn a_store_without_a_work_root_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            JobStore::open_configured(dir.path().join("jobs.db"), StoreConfig::new()).unwrap();
        store.submit(&new_job(Some("req-1"))).unwrap();
        assert!(store
            .claimed_paths_with(ClaimScope::All)
            .unwrap()
            .is_empty());
        assert!(StoreConfig::new().work_roots().is_empty());
    }

    #[test]
    fn files_recorded_inside_the_work_directory_are_removed_with_it() {
        let env = env();
        let dir = work_dir(&env, "req-1");
        let part = dir.join("parts").join("p0.tmp");
        let id = env.store.submit(&new_job(Some("req-1"))).unwrap().0.job_id;
        env.store.add_artifact(&id, &part, "text/plain").unwrap();
        env.store.complete(&id, &json!({})).unwrap();
        let report = env
            .store
            .delete_with(&id, &DeleteOptions::default())
            .unwrap();
        assert!(!part.exists() && !dir.exists());
        assert_eq!(report.removed, vec![part, dir]);
    }
}
