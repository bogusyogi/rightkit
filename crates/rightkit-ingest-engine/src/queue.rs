//! Queue — sidecar-owned durable queue state and worker.
//!
//! Scope: queue struct, submit/cancel/remove/snapshot/set_settings, event
//! forwarding through the `EventSink` trait, and the engine's use of the shared
//! `rightkit-job-queue` crate. An in-memory registry (`queue_jobs::Shared`) is the
//! authority for every job: what the user sees, cancel, remove and the terminal
//! event act on it and never read the store. The crate's store keeps a
//! write-behind copy in `<app_data>/jobs.sqlite` and its pool runs the staged
//! worker (admission-limited fetch threads, a bounded hand-off, one compute
//! lane). Extraction is owned by the
//! engine; unsupported work transitions to `Error(Unsupported)` instead of
//! being silently marked Done.
//!
//! A job in a non-terminal stage at startup is re-queued in submission order.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rightkit_job_queue::{ClaimScope, JobLocks};

use crate::event_sink::EventSink;
use rightkit_ingest_protocol::{
    duplicate_rejection_text, AuthStateSnapshot, DuplicateSubmission, EntitlementsSnapshot,
    JobInfo, Settings, Stage, SubmitOutcome,
};

/// The live queue, or why the store could not be opened.
struct Core {
    shared: Arc<Shared>,
    /// Jobs recovered at startup, held until the shell has finished Init (#176).
    recovery: RecoveryHold,
}

impl Drop for Core {
    /// Give every store write still owed one more bounded retry. The pool is
    /// never dropped with it: dropping a `StagedPool` joins its threads, and the
    /// queue has always left running work to end with the process
    /// (`Queue::close` stops it).
    fn drop(&mut self) {
        self.shared.shutdown();
    }
}

/// Recovered job ids held until the shell's deferred Init and first snapshot
/// (or about 3 s after Ready) have run, so resumed work sees the entitlements
/// and auth the shell sends on Init (#176).
struct RecoveryHold(Mutex<Option<Vec<String>>>);

impl RecoveryHold {
    fn new(ids: Vec<String>) -> Self {
        Self(Mutex::new(Some(ids)))
    }

    /// The held ids, once. Later calls return nothing.
    fn release(&self) -> Vec<String> {
        lock(&self.0).take().unwrap_or_default()
    }
}

pub struct Queue {
    core: Result<Core, String>,
    settings: Arc<Mutex<Settings>>,
    auth: Arc<Mutex<AuthStateSnapshot>>,
    entitlements: Arc<Mutex<EntitlementsSnapshot>>,
    /// Serialises the duplicate check with the insert, so two identical pastes
    /// racing each other cannot both pass the check (#109).
    submit_gate: Mutex<()>,
}

impl Queue {
    /// Start the queue that owns the warm engine state. The caller holds the
    /// `Queue` handle (the public surface: submit/cancel/etc.) and the pool's
    /// threads emit `JobUpdate` / `JobKind` events through the `EventSink`,
    /// which is an `Arc<dyn EventSink>` so every thread can share it.
    pub fn start(
        settings: Settings,
        auth: AuthStateSnapshot,
        entitlements: EntitlementsSnapshot,
        state_path: PathBuf,
        sink: Arc<dyn EventSink>,
    ) -> Queue {
        Self::start_with_sweep(settings, auth, entitlements, state_path, sink, true)
    }

    /// `sweep_orphans: false` for a second, short-lived queue (the headless
    /// CLI) that shares the output folder with a running app: it must not
    /// delete scratch dirs the app's own queue still owns.
    pub fn start_with_sweep(
        settings: Settings,
        auth: AuthStateSnapshot,
        entitlements: EntitlementsSnapshot,
        state_path: PathBuf,
        sink: Arc<dyn EventSink>,
        sweep_orphans: bool,
    ) -> Queue {
        let settings = Arc::new(Mutex::new(settings));
        let auth = Arc::new(Mutex::new(auth));
        let entitlements = Arc::new(Mutex::new(entitlements));
        let core = open_core(
            &state_path,
            sink,
            &settings,
            &auth,
            &entitlements,
            sweep_orphans,
        );
        Queue {
            core,
            settings,
            auth,
            entitlements,
            submit_gate: Mutex::new(()),
        }
    }

    /// Enqueue a job. Returns `Err` when the job fails the entitlement
    /// re-check or when the queue is not running (the store could not be
    /// opened, or the pool is gone). A rejected or failed job is recorded as
    /// failed so callers can surface a truthful rejection instead of a
    /// silently dead queue that still reports the job as queued forever.
    /// A duplicate of an active job is refused with the duplicate's text (see
    /// `submit_outcome` for the typed result).
    pub fn submit(&self, job: JobInfo) -> Result<(), String> {
        match self.submit_outcome(job)? {
            SubmitOutcome::Queued => Ok(()),
            SubmitOutcome::Duplicate(duplicate) => Err(duplicate_rejection_text(&duplicate)),
        }
    }

    /// Enqueue a job, or report that its URL is already queued or running
    /// (#109). A finished job never counts as a duplicate, so an explicit
    /// re-run of it is queued normally. Errors are the same as `submit`.
    pub fn submit_outcome(&self, job: JobInfo) -> Result<SubmitOutcome, String> {
        let _gate = lock(&self.submit_gate);
        self.submit_gated(job)
    }

    /// Enqueue several jobs under one hold of the submit gate (#237), so a
    /// batch costs one lock round trip instead of one per job. Each job is
    /// checked against the registry as the jobs before it left it, so two
    /// identical URLs in one batch still collapse to one (#109). Results come
    /// back in input order.
    ///
    /// The engine's batch request (`main_requests.rs`, the queue submit arm)
    /// calls this for every multi-job submit. Job state is stored in
    /// `jobs.sqlite` with write-behind row updates.
    pub fn submit_batch(&self, jobs: Vec<JobInfo>) -> Vec<Result<SubmitOutcome, String>> {
        let _gate = lock(&self.submit_gate);
        jobs.into_iter().map(|job| self.submit_gated(job)).collect()
    }

    /// The body of `submit_outcome`. The caller holds `submit_gate`.
    fn submit_gated(&self, job: JobInfo) -> Result<SubmitOutcome, String> {
        let core = self.core.as_ref().map_err(String::clone)?;
        // Defense in depth: the shell gates media requests before submit,
        // but headless CLI callers submit straight to the engine — re-check
        // here so Free-tier entitlement limits can't be bypassed.
        if let Err(err) = rightkit_ingest_protocol::validate_media_spec(
            job.media.as_ref(),
            &self.entitlements_snapshot(),
        ) {
            core.shared.reject(&job, &err);
            return Err(err);
        }
        if let Some(duplicate) = active_duplicate(&core.shared.snapshot(), &job) {
            return Ok(SubmitOutcome::Duplicate(duplicate));
        }
        let uuid = match core.shared.submit(&job)? {
            Admission::Stored(uuid) => uuid,
            // Storage is unavailable: the crate holds the job and the registry
            // shows it queued; the retry thread hands it to the pool once the
            // row lands.
            Admission::Held => return Ok(SubmitOutcome::Queued),
        };
        if core.shared.enqueue(&uuid).is_err() {
            core.shared
                .fail_row(&uuid, crate::text().queue.not_running, false);
            return Err(crate::text().queue.not_running.to_string());
        }
        Ok(SubmitOutcome::Queued)
    }

    /// A job that already finished (Done / Error / Cancelled) has nothing left
    /// to cancel: it is left exactly as it is and nothing is emitted.
    pub fn cancel(&self, id: String) {
        if let Ok(core) = &self.core {
            core.shared.cancel_job(&id);
        }
    }

    pub fn remove(&self, id: String) {
        if let Ok(core) = &self.core {
            core.shared.remove_job(&id);
        }
    }

    /// Swap in `settings`. `Err` when the output directory changed and the
    /// prior library could not be merged into the new one: the swap is then
    /// refused and the engine keeps its previous settings (and library).
    pub fn set_settings(&self, settings: Settings) -> Result<(), String> {
        // S-10: when `output_dir` changes, carry the prior library forward
        // by merging old `history.db` rows into the new one. The merge runs
        // BEFORE the swap and a failure (corrupt old DB, unwritable new dir)
        // refuses the swap, leaving the engine pointed at the still-live
        // old library — see `history::merge_history`.
        let prev_output_dir = self
            .settings
            .lock()
            .ok()
            .map(|current| current.output_dir.clone());
        let prev_output_dir_path = prev_output_dir
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_default();
        let new_output_dir = PathBuf::from(&settings.output_dir);

        if !prev_output_dir_path.as_os_str().is_empty() && prev_output_dir_path != new_output_dir {
            crate::history::merge_history(&prev_output_dir_path, &new_output_dir).map_err(|e| {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    error = %e,
                    "history merge failed; output folder change refused"
                );
                crate::text()
                    .queue
                    .library_not_moved
                    .replace("{error}", &e.to_string())
            })?;
        }

        if let Ok(mut current) = self.settings.lock() {
            *current = settings;
        }
        Ok(())
    }

    pub fn set_auth(&self, auth: AuthStateSnapshot) {
        if let Ok(mut current) = self.auth.lock() {
            *current = auth;
        }
    }

    pub fn set_entitlements(&self, entitlements: EntitlementsSnapshot) {
        if let Ok(mut current) = self.entitlements.lock() {
            *current = entitlements;
        }
    }

    /// Re-queue the jobs recovered at startup, oldest first. The first call
    /// releases them; later calls do nothing (#176).
    pub fn resume_recovered(&self) {
        let Ok(core) = &self.core else {
            return;
        };
        for id in core.recovery.release() {
            if let Err(e) = core.shared.enqueue(&id) {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "recover",
                    job_id = %id,
                    error = %e,
                    "recovered job could not be queued"
                );
                // Settled visibly, so it is terminal, announced once, and can be
                // cancelled or removed.
                core.shared
                    .fail_row(&id, crate::text().queue.not_restarted, true);
            }
        }
    }

    /// The entitlements the worker gates against — the single source of truth.
    pub fn entitlements_snapshot(&self) -> EntitlementsSnapshot {
        self.entitlements
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn snapshot(&self) -> Vec<JobInfo> {
        match &self.core {
            Ok(core) => core.shared.snapshot(),
            Err(_) => Vec::new(),
        }
    }

    /// The engine is going down and its tools are about to be killed: a tool
    /// failure from here on is the shutdown, not the job's. Running jobs stop at
    /// their next boundary with the retryable handoff error and stay
    /// recoverable (no terminal event, no terminal write); the next start
    /// resumes them. Call it before ending the tools (`terminate_all_owned`).
    pub fn begin_shutdown(&self) {
        if let Ok(core) = &self.core {
            core.shared.gate.request_handoff();
        }
    }

    /// Release the queue's files: stop admission, join the pool threads (this
    /// waits for a `prepare` or `compute` call already running, so callers
    /// close after their jobs ended), flush the terminal writes the store still
    /// holds, then drop the registry and with it the store connection. The
    /// queue is unavailable afterwards (`submit` returns `Err`). A detached
    /// retry thread that still owes a write may hold the store a little longer.
    /// Lets a headless run delete its sqlite files while the process is alive.
    pub fn close(&mut self) {
        let closed: Result<Core, String> = Err(crate::text().queue.closed.to_string());
        let Ok(core) = std::mem::replace(&mut self.core, closed) else {
            return;
        };
        core.shared.stop_pool();
        // `Core::drop` gives owed writes their last bounded retry and wakes the
        // retry thread; the registry and the store handle go with it.
        drop(core);
    }
}

/// A job in a non-terminal stage: queued, fetching, or computing.
fn is_active(stage: Stage) -> bool {
    !matches!(stage, Stage::Done | Stage::Error | Stage::Cancelled)
}

/// The job already queued or running for the same URL as `job`, if any. Only
/// http(s) links are deduplicated; other inputs (local files, images) always
/// queue.
fn active_duplicate(registry: &[JobInfo], job: &JobInfo) -> Option<DuplicateSubmission> {
    let key = dedupe_key(&job.input)?;
    registry
        .iter()
        .find(|existing| {
            is_active(existing.stage)
                && dedupe_key(&existing.input).as_deref() == Some(key.as_str())
        })
        .map(|existing| DuplicateSubmission {
            input: job.input.clone(),
            existing_job_id: existing.id.clone(),
        })
}

/// Normalized identity of a web link: lower-case scheme and host, `www.`
/// dropped, fragment and trailing slashes removed, path and query kept.
/// `None` for anything that is not an absolute http(s) URL.
fn dedupe_key(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or_default();
    let (host, path) = match rest.split_once('/') {
        Some((host, path)) => (host, path),
        None => (rest, ""),
    };
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    Some(format!("{scheme}://{host}/{}", path.trim_end_matches('/')))
}

fn open_core(
    state_path: &Path,
    sink: Arc<dyn EventSink>,
    settings: &Arc<Mutex<Settings>>,
    auth: &Arc<Mutex<AuthStateSnapshot>>,
    entitlements: &Arc<Mutex<EntitlementsSnapshot>>,
    sweep_orphans: bool,
) -> Result<Core, String> {
    let db_path = store_path(state_path);
    if let Some(parent) = db_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // The per-request scratch directories live in `<output>/_work/<request id>`. The
    // store claims and deletes them by request id; it needs an absolute root.
    let output_dir = PathBuf::from(&lock(settings).output_dir);
    let work_root = output_dir.is_absolute().then(|| output_dir.join("_work"));
    let (store, quarantined) = open_store(&db_path, work_root.clone()).map_err(|e| {
        eprintln!(
            "{}",
            serde_json::json!({"event": "diagnostic", "code": "queue_store_failed", "message": e.to_string(), "path": db_path})
        );
        tracing::error!(
            target: "rightkit_ingest_engine::queue",
            stage = "store_open",
            path = %db_path.display(),
            error = %e,
            "queue store could not be opened; the queue is unavailable"
        );
        crate::text().queue.store_unavailable.replace("{error}", &e.to_string())
    })?;
    let store = Arc::new(store);
    // Journalled terminal writes first (bounded retry), so recovery and the
    // registry start from reconciled rows; jobs still pending are held.
    let held = replay_settlements(&store);
    let locks_dir = db_path.with_extension("locks");
    recover_rows(&store, &held, &JobLocks::new(locks_dir.clone()))?;
    // The registry is loaded from the recovered store; a store that cannot be
    // listed leaves the queue unavailable.
    let shared = Shared::open(
        store.clone(),
        held,
        sink,
        settings.clone(),
        auth.clone(),
        entitlements.clone(),
    )?;
    let pool = start_pool(&shared, JobLocks::new(locks_dir)).map_err(|e| {
        crate::text()
            .queue
            .not_started
            .replace("{error}", &e.to_string())
    })?;
    // Lock files a crash or an earlier version left behind (the runner removes a
    // job's own once it is stored as finished). A job that may still run keeps its.
    if let Err(e) = pool.runner().sweep_job_locks() {
        tracing::warn!(
            target: "rightkit_ingest_engine::queue",
            stage = "sweep_locks",
            error = %e,
            "stale job lock files not removed"
        );
    }
    // WS-3: reclaim `_work` scratch dirs no row claims; a crash between fetch and
    // the row write leaves orphans behind. Claimed dirs of terminal-but-listed
    // rows stay until the row ages out, matching the keep_media retain semantics
    // the compute stage already applies (`ClaimScope::All`).
    // A fresh store after a corrupt one claims nothing: keep every directory.
    if sweep_orphans && !quarantined {
        if let Some(root) = &work_root {
            if let Err(e) = pool.runner().sweep_unclaimed_with(root, ClaimScope::All) {
                tracing::warn!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "sweep_work",
                    error = %e,
                    "orphan work directories not fully removed"
                );
            }
        }
        // Restore or clear leftovers of an attach publish a crash interrupted.
        crate::history::recover_interrupted_attach_publishes(&output_dir);
        // Replay folders whose row is gone (a crash before the row write).
        crate::history::sweep_orphan_replays(&output_dir);
    }
    shared.set_pool(pool);
    // Non-terminal jobs recovered from disk wait for `Queue::resume_recovered`.
    let recovery = RecoveryHold::new(shared.recoverable());
    Ok(Core { shared, recovery })
}

// ---------------------------------------------------------------------------
// Store mapping and worker — the pool's handler drains prepared work. The
// set_settings snapshot is read per job so each job sees the latest
// shell-provided settings at start time.
// ---------------------------------------------------------------------------

#[path = "queue_jobs.rs"]
mod queue_jobs;
#[path = "queue_worker.rs"]
mod queue_worker;

use queue_jobs::{
    lock, open_store, recover_rows, replay_settlements, store_path, Admission, Shared,
};
use queue_worker::start_pool;

/// The desktop queue state path: `queue.json` under the canonical app-data root, the
/// same location `Engine::new` derives from `EnginePaths::app_data_dir`. Only its
/// directory and name matter now: the queue lives in `jobs.sqlite` beside it (a
/// `queue.json` itself is no longer read).
pub fn default_state_path() -> PathBuf {
    rightkit_ingest_protocol::app_data_root().join("queue.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_ingest_protocol::{Kind, LicenseTier};

    struct NullSink;
    impl EventSink for NullSink {
        fn job_update(&self, _ev: rightkit_ingest_protocol::JobEvent) {}
        fn job_kind(&self, _id: &str, _kind: Kind) {}
    }

    fn job(id: &str, input: &str, stage: Stage) -> JobInfo {
        JobInfo {
            id: id.into(),
            input: input.into(),
            kind: Kind::Reel,
            stage,
            pct: 0,
            title: None,
            error: None,
            error_kind: None,
            needs_auth: None,
            media: None,
            attach_to: None,
            prepared: None,
        }
    }

    fn free_entitlements() -> EntitlementsSnapshot {
        rightkit_ingest_protocol::entitlements_snapshot_for_tier(LicenseTier::Free)
    }

    #[test]
    fn recovered_jobs_are_released_once_in_order() {
        let hold = RecoveryHold::new(vec!["a".into(), "b".into()]);
        assert_eq!(hold.release(), vec!["a".to_string(), "b".to_string()]);
        assert!(hold.release().is_empty());
    }

    // #33: after `close` the run's sqlite files are no longer held, so they can
    // be deleted while the process keeps running (Windows refuses otherwise).
    #[test]
    fn close_releases_the_store_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = dir.path().join("cli-runs").join("queue-1.json");
        let mut queue = Queue::start_with_sweep(
            Settings::default(),
            AuthStateSnapshot::default(),
            free_entitlements(),
            state.clone(),
            Arc::new(NullSink),
            false,
        );
        assert!(queue.core.is_ok(), "queue did not start");
        queue.close();
        assert!(queue
            .submit(job("after-close", "https://example.com", Stage::Queued))
            .is_err());
        let db = store_path(&state);
        let mut held = Vec::new();
        for suffix in ["", "-wal", "-shm"] {
            let mut name = db.as_os_str().to_os_string();
            name.push(suffix);
            let path = PathBuf::from(name);
            if path.exists() {
                if let Err(e) = std::fs::remove_file(&path) {
                    held.push(format!("{}: {e}", path.display()));
                }
            }
        }
        assert!(held.is_empty(), "files still held after close: {held:?}");
    }

    // #237: a batch answers every job with one result per job. On a closed queue every job
    // gets the same error, so this proves the count and the error path only, not input order.
    #[test]
    fn a_closed_queue_answers_every_job_in_a_batch_with_an_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let state = dir.path().join("cli-runs").join("queue-batch.json");
        let mut queue = Queue::start_with_sweep(
            Settings::default(),
            AuthStateSnapshot::default(),
            free_entitlements(),
            state,
            Arc::new(NullSink),
            false,
        );
        queue.close();
        let outcomes = queue.submit_batch(vec![
            job("first", "https://example.com", Stage::Queued),
            job("second", "https://example.com", Stage::Queued),
            job("third", "https://example.com", Stage::Queued),
        ]);
        assert_eq!(outcomes.len(), 3);
        assert!(outcomes.iter().all(|outcome| outcome.is_err()));
        assert!(queue.submit_batch(Vec::new()).is_empty());
    }

    // WS-3 startup sweep, on the crate's claims: a work directory a row claims by request
    // id stays, an orphan goes, and a lock file of a job the store no longer has goes too.
    #[test]
    fn startup_sweep_keeps_claimed_work_dirs_and_drops_orphans_and_stale_locks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let output = dir.path().join("out");
        let root = output.join("_work");
        std::fs::create_dir_all(root.join("keep")).expect("keep");
        std::fs::create_dir_all(root.join("orphan")).expect("orphan");
        let state = dir.path().join("data").join("queue.json");
        let db = store_path(&state);
        std::fs::create_dir_all(db.parent().expect("parent")).expect("data dir");
        let info = job("keep", "https://example.com/a", Stage::Queued);
        {
            let (store, _) = open_store(&db, Some(root.clone())).expect("store");
            let mut ext = rightkit_job_queue::Ext::new();
            ext.insert(
                "info".to_string(),
                serde_json::to_value(&info).expect("info"),
            );
            store
                .submit_with(
                    &rightkit_job_queue::NewJob {
                        request_id: Some("keep".into()),
                        kind: "scrape".into(),
                        request: serde_json::Value::Null,
                    },
                    &ext,
                    &rightkit_job_queue::SubmitOptions::new(),
                )
                .expect("row");
        }
        let locks = db.with_extension("locks");
        std::fs::create_dir_all(&locks).expect("locks dir");
        std::fs::write(locks.join("ghost.lock"), b"").expect("stale lock");

        let settings = Settings {
            output_dir: output.to_string_lossy().into_owned(),
            model_idle_minutes: 0,
            ..Settings::default()
        };
        let mut queue = Queue::start_with_sweep(
            settings,
            AuthStateSnapshot::default(),
            free_entitlements(),
            state,
            Arc::new(NullSink),
            true,
        );
        assert!(queue.core.is_ok(), "queue did not start");
        queue.close();
        assert!(
            root.join("keep").exists(),
            "a claimed work directory was swept"
        );
        assert!(
            !root.join("orphan").exists(),
            "an orphan work directory was kept"
        );
        assert!(
            !locks.join("ghost.lock").exists(),
            "a stale lock file was kept"
        );
    }

    #[test]
    fn dedupe_key_ignores_case_www_fragment_and_trailing_slash() {
        let a = dedupe_key("HTTPS://WWW.Example.com/Clip/#top").unwrap();
        let b = dedupe_key("https://example.com/Clip").unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn dedupe_key_keeps_path_and_query_significant() {
        assert_ne!(
            dedupe_key("https://example.com/a?x=1").unwrap(),
            dedupe_key("https://example.com/a?x=2").unwrap()
        );
        assert_ne!(
            dedupe_key("https://example.com/a").unwrap(),
            dedupe_key("https://example.com/b").unwrap()
        );
    }

    #[test]
    fn dedupe_key_is_none_for_non_web_inputs() {
        assert_eq!(dedupe_key(r"C:\clips.mp4"), None);
        assert_eq!(dedupe_key("ftp://example.com/a"), None);
        assert_eq!(dedupe_key("https://localhost/a"), None);
    }

    #[test]
    fn active_job_for_same_url_is_a_duplicate() {
        let registry = vec![job("job-1", "https://example.com/a", Stage::Downloading)];
        let incoming = job("job-2", "https://www.example.com/a/", Stage::Queued);
        assert_eq!(
            active_duplicate(&registry, &incoming),
            Some(DuplicateSubmission {
                input: "https://www.example.com/a/".into(),
                existing_job_id: "job-1".into(),
            })
        );
    }

    #[test]
    fn finished_job_is_not_a_duplicate_so_rerun_is_allowed() {
        for stage in [Stage::Done, Stage::Error, Stage::Cancelled] {
            let registry = vec![job("job-1", "https://example.com/a", stage)];
            let incoming = job("job-2", "https://example.com/a", Stage::Queued);
            assert_eq!(active_duplicate(&registry, &incoming), None, "{stage:?}");
        }
    }

    #[test]
    fn different_url_is_not_a_duplicate() {
        let registry = vec![job("job-1", "https://example.com/a", Stage::Queued)];
        let incoming = job("job-2", "https://example.com/b", Stage::Queued);
        assert_eq!(active_duplicate(&registry, &incoming), None);
    }

    #[test]
    fn local_file_inputs_are_never_deduplicated() {
        let registry = vec![job("job-1", "/clips/a.mp4", Stage::Queued)];
        let incoming = job("job-2", "/clips/a.mp4", Stage::Queued);
        assert_eq!(active_duplicate(&registry, &incoming), None);
    }
}
