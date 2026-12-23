//! Write-behind for a store whose database is briefly unavailable.
//!
//! Three kinds of write can be accepted now and stored later, when the database refuses them
//! with a storage error (`db` or `io`: busy, I/O error, disk full):
//!
//! - an **admission** ([`JobStore::admit`]): a new job. The caller gets its job id at once
//!   ([`Admitted::Held`]) and the row is inserted under that id when storage recovers. Until then
//!   there is no row, so no runner can see the job: `get` says `job_not_found` and
//!   [`JobStore::provisional_jobs`] lists it;
//! - an **extension write** ([`JobStore::set_ext_later`]): a checkpoint kept in extension
//!   columns. A later held write for the same job is merged into the earlier one (newer values
//!   win), so only the latest checkpoint is stored;
//! - a **delete** ([`JobStore::delete_later`]): the job stays visible until the delete lands.
//!
//! Held writes are retried in the order they were accepted, after the next successful store
//! write and on [`JobStore::flush_deferred`]; there is no timer. A write that can never apply
//! (the job is gone, a newer attempt superseded the fence, a hook refused it) is dropped and
//! reported by the flush that found out.
//!
//! Unlike a held terminal write (see `store/settle.rs`), these are **memory only**: nothing is
//! journalled, so a crash loses them. That is deliberate. A checkpoint is superseded by the next
//! one, a delete is repeated by the app's next cleanup, and an admission that never reached the
//! store was never acknowledged as a stored job. [`JobStore::shutdown_detailed`] flushes them one
//! last time and lists what is still held. The set is bounded by [`MAX_DEFERRED_OPS`]; past it a
//! write is not held and its error is returned.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{
    is_storage_error, DeleteOptions, DeleteReport, JobStore, NewJob, Settlement, SubmitOptions,
    Submitted,
};
use crate::config::Ext;
use crate::error::{JobError, JobResult};

/// Most deferred writes held at once. A write that fails while the set is full is not held: its
/// error is returned.
pub const MAX_DEFERRED_OPS: usize = 256;

/// Retries of one entry that run immediately; later ones wait [`SLOW_RETRY`] between tries.
const FAST_RETRIES: u32 = 3;
const SLOW_RETRY: Duration = Duration::from_secs(1);

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// What a held write is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeferredKind {
    /// A new job ([`JobStore::admit`]).
    Admission,
    /// Extension column values ([`JobStore::set_ext_later`]).
    Ext,
    /// A delete ([`JobStore::delete_later`]).
    Delete,
}

/// A job accepted while storage was unavailable. It has a job id but no row yet.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ProvisionalJob {
    pub job_id: String,
    pub request_id: Option<String>,
    pub kind: String,
    pub request: Value,
    /// When it was accepted.
    pub accepted_at: String,
}

/// Result of [`JobStore::admit`].
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Admitted {
    /// The job is stored, exactly as [`JobStore::submit_with`] returns it.
    Stored(Submitted),
    /// Storage refused the insert. The job is held in memory under this id and inserted when
    /// storage recovers. It is not runnable until then.
    Held(ProvisionalJob),
}

/// Result of [`JobStore::delete_later`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum DeleteLater {
    /// The job is deleted.
    Deleted(DeleteReport),
    /// Storage refused the delete. It is held and retried; the job stays visible meanwhile.
    Deferred,
}

/// A held write, as listed by [`JobStore::pending_deferred`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeferredOp {
    pub kind: DeferredKind,
    pub job_id: String,
    /// Failed attempts so far.
    pub attempts: u32,
    /// The last storage error (empty before the first retry).
    pub last_error: String,
}

/// What a flush did.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct DeferredFlush {
    /// Held writes stored by this flush.
    pub applied: usize,
    /// Job ids of admissions stored by this flush.
    pub admitted: Vec<String>,
    /// Held writes given up because they can never apply, with the reason.
    pub dropped: Vec<(String, JobError)>,
    /// Held writes still pending after the flush.
    pub pending: usize,
}

#[derive(Clone)]
#[allow(clippy::large_enum_variant)] // Admit carries the full NewJob; the queue is short-lived and private
enum Op {
    Admit {
        job_id: String,
        new: NewJob,
        ext: Ext,
        opts: SubmitOptions,
        accepted_at: String,
    },
    Ext {
        job_id: String,
        fence: Option<i64>,
        ext: Ext,
    },
    Delete {
        job_id: String,
        opts: DeleteOptions,
    },
}

impl Op {
    fn job_id(&self) -> &str {
        match self {
            Op::Admit { job_id, .. } | Op::Ext { job_id, .. } | Op::Delete { job_id, .. } => job_id,
        }
    }
    fn kind(&self) -> DeferredKind {
        match self {
            Op::Admit { .. } => DeferredKind::Admission,
            Op::Ext { .. } => DeferredKind::Ext,
            Op::Delete { .. } => DeferredKind::Delete,
        }
    }
}

struct Held {
    seq: u64,
    op: Op,
    attempts: u32,
    last_error: String,
    last_try: Instant,
}

impl Held {
    fn due(&self, force: bool) -> bool {
        force || self.attempts < FAST_RETRIES || self.last_try.elapsed() >= SLOW_RETRY
    }
}

#[derive(Default)]
pub(super) struct DeferredState {
    ops: Mutex<Vec<Held>>,
    /// `ops.len()`, readable without the lock: the check every write makes.
    len: AtomicUsize,
    next: AtomicU64,
    /// Serialises flushes and every edit of a held write.
    flush: Mutex<()>,
}

impl DeferredState {
    fn sync_len(&self, ops: &[Held]) {
        self.len.store(ops.len(), Ordering::Relaxed);
    }
}

impl JobStore {
    /// [`JobStore::submit_with`] that holds the job when storage refuses the insert.
    ///
    /// The job id is chosen here, so the caller can answer its own caller at once. On a storage
    /// error (`db` or `io`) the job is held in memory and inserted under that id when storage
    /// recovers (after the next successful write, or [`JobStore::flush_deferred`]); the options
    /// (recovery class, single-flight, prune) are applied then. Any other error is returned, as
    /// is a storage error when [`MAX_DEFERRED_OPS`] writes are already held. A repeated
    /// `request_id` of a held job returns the held job again.
    ///
    /// A held job is not in the store: `get` reports `job_not_found`, and no runner sees it.
    /// Run it once it is stored ([`DeferredFlush::admitted`], or [`JobStore::get`] succeeding).
    /// [`JobStore::cancel_provisional`] withdraws one that has not landed.
    pub fn admit(&self, n: &NewJob, ext: &Ext, opts: &SubmitOptions) -> JobResult<Admitted> {
        if let Some(rid) = &n.request_id {
            if let Some(held) = self.provisional_by_request(rid) {
                return Ok(Admitted::Held(held));
            }
        }
        let job_id = opts
            .job_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        match self.submit_with_id(n, ext, opts, Some(&job_id)) {
            Ok(done) => Ok(Admitted::Stored(done)),
            Err(e) if is_storage_error(&e) => {
                let accepted_at = self.cfg.now();
                let op = Op::Admit {
                    job_id: job_id.clone(),
                    new: n.clone(),
                    ext: ext.clone(),
                    opts: opts.clone(),
                    accepted_at: accepted_at.clone(),
                };
                if !self.hold(op, &e) {
                    return Err(e);
                }
                Ok(Admitted::Held(ProvisionalJob {
                    job_id,
                    request_id: n.request_id.clone(),
                    kind: n.kind.clone(),
                    request: n.request.clone(),
                    accepted_at,
                }))
            }
            Err(e) => Err(e),
        }
    }

    /// Jobs accepted by [`JobStore::admit`] that are not stored yet, oldest first.
    pub fn provisional_jobs(&self) -> Vec<ProvisionalJob> {
        lk(&self.deferred.ops)
            .iter()
            .filter_map(|h| match &h.op {
                Op::Admit {
                    job_id,
                    new,
                    accepted_at,
                    ..
                } => Some(ProvisionalJob {
                    job_id: job_id.clone(),
                    request_id: new.request_id.clone(),
                    kind: new.kind.clone(),
                    request: new.request.clone(),
                    accepted_at: accepted_at.clone(),
                }),
                _ => None,
            })
            .collect()
    }

    fn provisional_by_request(&self, request_id: &str) -> Option<ProvisionalJob> {
        self.provisional_jobs()
            .into_iter()
            .find(|p| p.request_id.as_deref() == Some(request_id))
    }

    /// Withdraw a job that [`JobStore::admit`] held and storage has not taken yet. `true` when it
    /// was held (it will never be stored); `false` when it is not held, because it was stored
    /// already or never existed: use [`JobStore::cancel`] or [`JobStore::delete`] then.
    pub fn cancel_provisional(&self, job_id: &str) -> bool {
        let _guard = lk(&self.deferred.flush);
        let mut ops = lk(&self.deferred.ops);
        let before = ops.len();
        ops.retain(|h| !(matches!(h.op, Op::Admit { .. }) && h.op.job_id() == job_id));
        self.deferred.sync_len(&ops);
        ops.len() != before
    }

    /// [`JobStore::set_ext`] / [`JobStore::set_ext_fenced`] (`fence` is the attempt generation,
    /// `None` for unfenced) that holds the write when storage refuses it. `Written` carries the
    /// stored row; `Deferred` says the values are held and will be stored later, merged with any
    /// later held values for the job. While values are held for a job, a new write for it is
    /// merged into them rather than stored ahead of them. Errors other than storage errors are
    /// returned.
    pub fn set_ext_later(
        &self,
        job_id: &str,
        fence: Option<i64>,
        ext: &Ext,
    ) -> JobResult<Settlement> {
        let guard = lk(&self.deferred.flush);
        if let Some(seq) = self.merge_held_ext(job_id, fence, ext) {
            return self.flush_merged(guard, job_id, seq, || {});
        }
        drop(guard);
        match self.set_ext_in(job_id, fence, ext) {
            Ok(rec) => Ok(Settlement::Written(Some(rec))),
            Err(e) if is_storage_error(&e) => {
                let op = Op::Ext {
                    job_id: job_id.to_string(),
                    fence,
                    ext: ext.clone(),
                };
                if self.hold(op, &e) {
                    Ok(Settlement::Deferred)
                } else {
                    Err(e)
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Flush after a merge and report what became of the held write `seq`, which now carries the
    /// merged values: stored, given up (its error) or still held. Decided before the flush lock
    /// is released, because another flusher may drop a still-held write as soon as it is.
    /// `released` runs right after the release (production passes nothing to do).
    fn flush_merged(
        &self,
        guard: MutexGuard<'_, ()>,
        job_id: &str,
        seq: u64,
        released: impl FnOnce(),
    ) -> JobResult<Settlement> {
        let (report, dropped_seqs) = self.flush_locked(&guard, true);
        let lost = report
            .dropped
            .into_iter()
            .zip(dropped_seqs)
            .find(|(_, dropped)| *dropped == seq);
        let held = lk(&self.deferred.ops).iter().any(|h| h.seq == seq);
        drop(guard);
        released();
        match lost {
            // Given up, not stored: say why instead of claiming it was written.
            Some(((_, e), _)) => Err(e),
            None if held => Ok(Settlement::Deferred),
            None => Ok(Settlement::Written(self.record(job_id).ok())),
        }
    }

    /// Merge `ext` into the held extension write of `job_id`, if there is one, and return that
    /// write's sequence number. The caller holds the flush lock.
    fn merge_held_ext(&self, job_id: &str, fence: Option<i64>, ext: &Ext) -> Option<u64> {
        let mut ops = lk(&self.deferred.ops);
        for h in ops.iter_mut() {
            if let Op::Ext {
                job_id: id,
                fence: held_fence,
                ext: held,
            } = &mut h.op
            {
                if id.as_str() == job_id {
                    for (k, v) in ext {
                        held.insert(k.clone(), v.clone());
                    }
                    if fence.is_some() {
                        *held_fence = fence;
                    }
                    return Some(h.seq);
                }
            }
        }
        None
    }

    /// [`JobStore::delete_with`] that holds the delete when storage refuses it. The job stays
    /// visible until the delete lands; a repeated call while one is held is `Deferred` again.
    /// Errors other than storage errors are returned.
    pub fn delete_later(&self, job_id: &str, opts: &DeleteOptions) -> JobResult<DeleteLater> {
        if self.has_held(job_id, DeferredKind::Delete) {
            return Ok(DeleteLater::Deferred);
        }
        match self.delete_with(job_id, opts) {
            Ok(report) => Ok(DeleteLater::Deleted(report)),
            Err(e) if is_storage_error(&e) => {
                let op = Op::Delete {
                    job_id: job_id.to_string(),
                    opts: *opts,
                };
                if self.hold(op, &e) {
                    Ok(DeleteLater::Deferred)
                } else {
                    Err(e)
                }
            }
            Err(e) => Err(e),
        }
    }

    fn has_held(&self, job_id: &str, kind: DeferredKind) -> bool {
        lk(&self.deferred.ops)
            .iter()
            .any(|h| h.op.kind() == kind && h.op.job_id() == job_id)
    }

    /// Hold `op` after storage refused it with `error`. `false` when the set is full.
    fn hold(&self, op: Op, error: &JobError) -> bool {
        let _guard = lk(&self.deferred.flush);
        let mut ops = lk(&self.deferred.ops);
        if ops.len() >= MAX_DEFERRED_OPS {
            return false;
        }
        ops.push(Held {
            seq: self.deferred.next.fetch_add(1, Ordering::Relaxed),
            op,
            attempts: 0,
            last_error: error.message.clone(),
            last_try: Instant::now(),
        });
        self.deferred.sync_len(&ops);
        true
    }

    /// The writes held for a later retry, oldest first. Empty when nothing is held.
    pub fn pending_deferred(&self) -> Vec<DeferredOp> {
        lk(&self.deferred.ops)
            .iter()
            .map(|h| DeferredOp {
                kind: h.op.kind(),
                job_id: h.op.job_id().to_string(),
                attempts: h.attempts,
                last_error: h.last_error.clone(),
            })
            .collect()
    }

    /// Try every held write now, in the order it was accepted, however recently it was tried.
    /// Stops at the first storage error (the rest would meet the same one). Safe to call at any
    /// time and from any thread.
    pub fn flush_deferred(&self) -> DeferredFlush {
        let guard = lk(&self.deferred.flush);
        self.flush_locked(&guard, true).0
    }

    /// Run after a store write completed: retry the held writes that are due. Cheap when nothing
    /// is held. Never called with the connection locked.
    pub(super) fn after_write_deferred(&self) {
        if self.deferred.len.load(Ordering::Relaxed) == 0 {
            return;
        }
        let guard = match self.deferred.flush.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        let _ = self.flush_locked(&guard, false);
    }

    /// The report, and the sequence number of each write in [`DeferredFlush::dropped`], in the
    /// same order.
    fn flush_locked(&self, _flush: &MutexGuard<'_, ()>, force: bool) -> (DeferredFlush, Vec<u64>) {
        let mut report = DeferredFlush::default();
        let mut dropped_seqs = Vec::new();
        let work: Vec<(u64, Op)> = lk(&self.deferred.ops)
            .iter()
            .filter(|h| h.due(force))
            .map(|h| (h.seq, h.op.clone()))
            .collect();
        for (seq, op) in work {
            match self.apply_deferred(&op) {
                Ok(admitted) => {
                    self.remove_held(seq);
                    report.applied += 1;
                    report.admitted.extend(admitted);
                }
                Err(e) if is_storage_error(&e) => {
                    let mut ops = lk(&self.deferred.ops);
                    if let Some(h) = ops.iter_mut().find(|h| h.seq == seq) {
                        h.attempts += 1;
                        h.last_try = Instant::now();
                        h.last_error = e.message.clone();
                    }
                    break;
                }
                Err(e) => {
                    self.remove_held(seq);
                    report.dropped.push((op.job_id().to_string(), e));
                    dropped_seqs.push(seq);
                }
            }
        }
        report.pending = lk(&self.deferred.ops).len();
        (report, dropped_seqs)
    }

    fn remove_held(&self, seq: u64) {
        let mut ops = lk(&self.deferred.ops);
        ops.retain(|h| h.seq != seq);
        self.deferred.sync_len(&ops);
    }

    /// Store one held write. `Ok(Some(id))` for a stored admission.
    fn apply_deferred(&self, op: &Op) -> JobResult<Option<String>> {
        match op {
            Op::Admit {
                job_id,
                new,
                ext,
                opts,
                ..
            } => {
                let done = self.submit_with_id(new, ext, opts, Some(job_id))?;
                Ok(Some(done.record.job.job_id))
            }
            Op::Ext { job_id, fence, ext } => {
                self.set_ext_in(job_id, *fence, ext)?;
                Ok(None)
            }
            Op::Delete { job_id, opts } => match self.delete_with(job_id, opts) {
                Ok(_) => Ok(None),
                // Gone already (pruned, or an earlier try got further than it reported).
                Err(e) if e.code == "job_not_found" => Ok(None),
                Err(e) => Err(e),
            },
        }
    }
}

#[cfg(all(test, feature = "store"))]
mod deferred_tests {
    // Write-behind for a database that is briefly unavailable: an admission, an extension write
    // (checkpoint) and a delete are accepted now and stored later. Storage failures are injected
    // with SQL triggers that abort every write to `jobs` while a gate row says so, which fails the
    // transaction with a `db` error exactly as a busy or failing database would.

    use std::path::Path;

    use crate::rusqlite::Connection;
    use crate::{
        Admitted, DeferredKind, DeleteLater, DeleteOptions, Ext, ExtColumn, JobStore, NewJob,
        ProvisionalJob, Settlement, StatusModel, StoreConfig, SubmitOptions, MAX_DEFERRED_OPS,
    };
    use serde_json::json;

    const GATE_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS gate (fail INTEGER NOT NULL);
INSERT INTO gate SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM gate);
CREATE TRIGGER IF NOT EXISTS gate_insert BEFORE INSERT ON jobs
  WHEN (SELECT fail FROM gate) = 1
  BEGIN SELECT RAISE(ABORT, 'database is locked (injected)'); END;
CREATE TRIGGER IF NOT EXISTS gate_update BEFORE UPDATE ON jobs
  WHEN (SELECT fail FROM gate) = 1
  BEGIN SELECT RAISE(ABORT, 'database is locked (injected)'); END;
CREATE TRIGGER IF NOT EXISTS gate_delete BEFORE DELETE ON jobs
  WHEN (SELECT fail FROM gate) = 1
  BEGIN SELECT RAISE(ABORT, 'database is locked (injected)'); END;
";

    fn open(dir: &Path) -> JobStore {
        let cfg = StoreConfig::new()
            .column(ExtColumn::text("note"))
            .column(ExtColumn::integer("n"))
            .app_schema(GATE_SCHEMA);
        JobStore::open_configured(dir.join("jobs.db"), cfg).unwrap()
    }

    fn gate(store: &JobStore, fail: bool) {
        store
            .write(|c| {
                c.execute("UPDATE gate SET fail=?1", [fail as i64])?;
                Ok(())
            })
            .unwrap();
    }

    fn new_job(tag: &str, request_id: Option<&str>) -> NewJob {
        NewJob {
            request_id: request_id.map(str::to_string),
            kind: "scan".into(),
            request: json!({"tag": tag}),
        }
    }

    fn ext(note: Option<&str>, n: Option<i64>) -> Ext {
        let mut e = Ext::new();
        if let Some(note) = note {
            e.insert("note".into(), json!(note));
        }
        if let Some(n) = n {
            e.insert("n".into(), json!(n));
        }
        e
    }

    fn ext_unknown() -> Ext {
        let mut e = Ext::new();
        e.insert("no_such_column".into(), json!(1));
        e
    }

    fn held(a: Admitted) -> ProvisionalJob {
        match a {
            Admitted::Held(p) => p,
            other => panic!("expected a held admission, got {other:?}"),
        }
    }

    fn admit(store: &JobStore, request_id: Option<&str>) -> Admitted {
        store
            .admit(
                &new_job("a", request_id),
                &Ext::new(),
                &SubmitOptions::new(),
            )
            .unwrap()
    }

    #[test]
    fn admit_stores_at_once_when_storage_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let Admitted::Stored(done) = admit(&store, None) else {
            panic!("expected a stored job");
        };
        assert!(!done.deduplicated);
        assert!(store.get(&done.record.job.job_id).is_ok());
        assert!(store.pending_deferred().is_empty());
    }

    #[test]
    fn admit_holds_a_job_when_storage_refuses_and_stores_it_under_the_same_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        gate(&store, true);
        let p = held(
            store
                .admit(
                    &new_job("a", Some("req-1")),
                    &ext(Some("x"), None),
                    &SubmitOptions::new(),
                )
                .unwrap(),
        );
        assert_eq!(p.request_id.as_deref(), Some("req-1"));
        assert_eq!(p.kind, "scan");
        // Not a row yet.
        assert_eq!(store.get(&p.job_id).unwrap_err().code, "job_not_found");
        assert_eq!(store.provisional_jobs().len(), 1);
        assert_eq!(store.provisional_jobs()[0].job_id, p.job_id);
        let pending = store.pending_deferred();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].kind, DeferredKind::Admission);

        // Storage still refuses: the flush keeps it.
        let report = store.flush_deferred();
        assert_eq!(report.applied, 0);
        assert_eq!(report.pending, 1);
        assert!(store.get(&p.job_id).is_err());

        gate(&store, false);
        let report = store.flush_deferred();
        assert_eq!(report.applied, 1);
        assert_eq!(report.admitted, vec![p.job_id.clone()]);
        assert_eq!(report.pending, 0);
        let job = store.get(&p.job_id).unwrap();
        assert_eq!(job.request_id.as_deref(), Some("req-1"));
        assert_eq!(store.ext(&p.job_id).unwrap().get("note"), Some(&json!("x")));
        assert!(store.provisional_jobs().is_empty());
    }

    #[test]
    fn a_repeated_request_id_returns_the_held_job() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        gate(&store, true);
        let first = held(admit(&store, Some("same")));
        let again = held(admit(&store, Some("same")));
        assert_eq!(first.job_id, again.job_id);
        assert_eq!(store.pending_deferred().len(), 1);
    }

    #[test]
    fn a_held_admission_lands_after_the_next_successful_write() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        gate(&store, true);
        let p = held(admit(&store, None));
        gate(&store, false);
        // An ordinary write completing drives the retry; no explicit flush.
        store.submit(&new_job("other", None)).unwrap();
        assert!(store.get(&p.job_id).is_ok());
        assert!(store.pending_deferred().is_empty());
    }

    #[test]
    fn cancel_provisional_withdraws_a_held_admission() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        gate(&store, true);
        let p = held(admit(&store, None));
        assert!(store.cancel_provisional(&p.job_id));
        assert!(!store.cancel_provisional(&p.job_id));
        gate(&store, false);
        let report = store.flush_deferred();
        assert_eq!(report.applied, 0);
        assert!(store.get(&p.job_id).is_err());
    }

    #[test]
    fn set_ext_later_reports_a_merged_write_that_was_given_up() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let id = store.submit(&new_job("a", None)).unwrap().0.job_id;
        gate(&store, true);
        store
            .set_ext_later(&id, None, &ext(Some("one"), None))
            .unwrap();
        // Merged into the held write, which can now never apply.
        let err = store.set_ext_later(&id, None, &ext_unknown()).unwrap_err();
        assert_eq!(err.code, "bad_input");
        assert!(store.pending_deferred().is_empty());
    }

    #[test]
    fn set_ext_later_is_written_when_only_the_held_delete_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let statuses = StatusModel::new("queued", ["queued", "held"]).hold("held");
        let cfg = StoreConfig::new()
            .statuses(statuses)
            .column(ExtColumn::text("note"))
            .column(ExtColumn::integer("n"))
            .app_schema(GATE_SCHEMA);
        let store = JobStore::open_configured(dir.path().join("jobs.db"), cfg).unwrap();
        let id = store.submit(&new_job("a", None)).unwrap().0.job_id;
        gate(&store, true);
        store
            .set_ext_later(&id, None, &ext(Some("one"), None))
            .unwrap();
        assert!(matches!(
            store.delete_later(&id, &DeleteOptions::default()).unwrap(),
            DeleteLater::Deferred
        ));
        // Opened outside the store, so no store write retries the held pair early. Writing
        // the note moves the job to a held status, which refuses the delete behind it.
        Connection::open(dir.path().join("jobs.db"))
            .unwrap()
            .execute_batch(
                "UPDATE gate SET fail=0;
                 CREATE TRIGGER hold_on_note AFTER UPDATE OF note ON jobs WHEN NEW.note = 'hold'
                 BEGIN UPDATE jobs SET status = 'held' WHERE rowid = NEW.rowid; END;",
            )
            .unwrap();
        let out = store
            .set_ext_later(&id, None, &ext(Some("hold"), None))
            .unwrap();
        assert!(matches!(out, Settlement::Written(Some(_))));
        assert_eq!(store.ext(&id).unwrap().get("note"), Some(&json!("hold")));
        assert!(
            store.pending_deferred().is_empty(),
            "the delete was dropped"
        );
    }

    #[test]
    fn a_competing_flush_after_the_merge_cannot_turn_a_held_write_into_written() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let id = store.submit(&new_job("a", None)).unwrap().0.job_id;
        store.begin_attempt(&id).unwrap();
        let generation = store.generation(&id).unwrap();
        gate(&store, true);
        store
            .set_ext_later(&id, Some(generation), &ext(Some("one"), None))
            .unwrap();
        let guard = super::lk(&store.deferred.flush);
        let seq = store
            .merge_held_ext(&id, Some(generation), &ext(Some("two"), None))
            .unwrap();
        let out = store
            .flush_merged(guard, &id, seq, || {
                // A newer attempt supersedes the writer, written from outside the store so
                // that only the competing flush below retries the held write.
                Connection::open(dir.path().join("jobs.db"))
                    .unwrap()
                    .execute_batch(
                        "UPDATE gate SET fail=0; UPDATE jobs SET attempt_gen = attempt_gen + 1;",
                    )
                    .unwrap();
                assert_eq!(store.flush_deferred().dropped.len(), 1);
            })
            .unwrap();
        assert!(matches!(out, Settlement::Deferred), "got {out:?}");
        assert_ne!(store.ext(&id).unwrap().get("note"), Some(&json!("two")));
    }

    #[test]
    fn a_non_storage_error_is_returned_not_held() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        gate(&store, true);
        let err = store
            .admit(&new_job("a", None), &ext_unknown(), &SubmitOptions::new())
            .unwrap_err();
        assert_eq!(err.code, "bad_input");
        assert!(store.pending_deferred().is_empty());
    }

    #[test]
    fn the_held_set_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        gate(&store, true);
        for i in 0..MAX_DEFERRED_OPS {
            held(admit(&store, Some(&format!("r{i}"))));
        }
        let err = store
            .admit(
                &new_job("a", Some("overflow")),
                &Ext::new(),
                &SubmitOptions::new(),
            )
            .unwrap_err();
        assert_eq!(
            err.code, "db",
            "past the bound the storage error is returned"
        );
        assert_eq!(store.pending_deferred().len(), MAX_DEFERRED_OPS);
    }

    #[test]
    fn set_ext_later_writes_at_once_when_storage_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let id = store.submit(&new_job("a", None)).unwrap().0.job_id;
        let out = store
            .set_ext_later(&id, None, &ext(Some("one"), Some(1)))
            .unwrap();
        assert!(matches!(out, Settlement::Written(Some(_))));
        assert_eq!(store.ext(&id).unwrap().get("note"), Some(&json!("one")));
    }

    #[test]
    fn set_ext_later_holds_merges_and_stores_the_latest_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let id = store.submit(&new_job("a", None)).unwrap().0.job_id;
        gate(&store, true);

        let first = store
            .set_ext_later(&id, None, &ext(Some("one"), Some(1)))
            .unwrap();
        assert!(matches!(first, Settlement::Deferred));
        // A later checkpoint merges into the held one: one entry, newest values win.
        let second = store
            .set_ext_later(&id, None, &ext(Some("two"), None))
            .unwrap();
        assert!(matches!(second, Settlement::Deferred));
        let pending = store.pending_deferred();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].kind, DeferredKind::Ext);
        assert_eq!(pending[0].job_id, id);
        // Nothing stored yet.
        assert_ne!(store.ext(&id).unwrap().get("note"), Some(&json!("one")));

        gate(&store, false);
        let report = store.flush_deferred();
        assert_eq!(report.applied, 1);
        let stored = store.ext(&id).unwrap();
        assert_eq!(stored.get("note"), Some(&json!("two")));
        assert_eq!(stored.get("n"), Some(&json!(1)));
    }

    #[test]
    fn a_held_ext_write_for_a_deleted_job_goes_away_without_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let id = store.submit(&new_job("a", None)).unwrap().0.job_id;
        gate(&store, true);
        assert!(matches!(
            store
                .set_ext_later(&id, None, &ext(Some("x"), None))
                .unwrap(),
            Settlement::Deferred
        ));
        gate(&store, false);
        // The job goes away before the held write lands.
        store.delete(&id).unwrap();
        // The delete's own commit drove a retry; the held write is gone either way.
        let report = store.flush_deferred();
        assert_eq!(report.pending, 0);
        assert!(store.pending_deferred().is_empty());
    }

    #[test]
    fn a_stale_fence_on_a_held_ext_write_is_dropped_not_retried_forever() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let id = store.submit(&new_job("a", None)).unwrap().0.job_id;
        store.begin_attempt(&id).unwrap();
        let generation = store.generation(&id).unwrap();
        gate(&store, true);
        assert!(matches!(
            store
                .set_ext_later(&id, Some(generation), &ext(Some("late"), None))
                .unwrap(),
            Settlement::Deferred
        ));
        gate(&store, false);
        // A newer attempt supersedes the writer.
        store.fence(&id, generation).unwrap();
        // Dropped by whichever retry runs first: the write the fence itself completed, or this flush.
        let report = store.flush_deferred();
        assert_eq!(report.applied, 0);
        assert_eq!(report.pending, 0);
        assert!(store.pending_deferred().is_empty());
        assert_ne!(store.ext(&id).unwrap().get("note"), Some(&json!("late")));
    }

    #[test]
    fn delete_later_holds_the_delete_and_the_job_stays_visible_until_it_lands() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let id = store.submit(&new_job("a", None)).unwrap().0.job_id;
        store.complete(&id, &json!({})).unwrap();
        gate(&store, true);

        let out = store.delete_later(&id, &DeleteOptions::default()).unwrap();
        assert!(matches!(out, DeleteLater::Deferred));
        assert!(store.get(&id).is_ok(), "still visible");
        // A second request while one is held is the same deferred delete.
        assert!(matches!(
            store.delete_later(&id, &DeleteOptions::default()).unwrap(),
            DeleteLater::Deferred
        ));
        let pending = store.pending_deferred();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].kind, DeferredKind::Delete);

        gate(&store, false);
        let report = store.flush_deferred();
        assert_eq!(report.applied, 1);
        assert_eq!(store.get(&id).unwrap_err().code, "job_not_found");
    }

    #[test]
    fn delete_later_deletes_at_once_when_storage_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let id = store.submit(&new_job("a", None)).unwrap().0.job_id;
        store.complete(&id, &json!({})).unwrap();
        match store.delete_later(&id, &DeleteOptions::default()).unwrap() {
            DeleteLater::Deleted(report) => assert_eq!(report.prune.jobs, vec![id.clone()]),
            other => panic!("expected the delete to land, got {other:?}"),
        }
        // A missing job is an ordinary error, not a held write.
        let err = store
            .delete_later(&id, &DeleteOptions::default())
            .unwrap_err();
        assert_eq!(err.code, "job_not_found");
    }

    #[test]
    fn shutdown_flushes_and_lists_what_is_still_held() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let id = store.submit(&new_job("a", None)).unwrap().0.job_id;
        gate(&store, true);
        store
            .set_ext_later(&id, None, &ext(Some("x"), None))
            .unwrap();
        let report = store.shutdown_detailed();
        assert!(!report.is_clean());
        assert_eq!(report.deferred.len(), 1);
        assert_eq!(report.deferred[0].job_id, id);

        gate(&store, false);
        let report = store.shutdown_detailed();
        assert!(report.is_clean());
        assert_eq!(store.ext(&id).unwrap().get("note"), Some(&json!("x")));
    }
}
