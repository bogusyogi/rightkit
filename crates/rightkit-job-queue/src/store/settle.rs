//! Settle-later: a terminal write that fails on storage is kept, not lost.
//!
//! When the runner (or a handler, through [`crate::JobControl::settle`]) writes a job's terminal
//! state and the database refuses with a storage error (`db` or `io`: busy, I/O error, disk
//! full), the intended transition is kept in memory with the job's claim (its per-job lock)
//! still held, so no other runner in this process can start the job again. It is retried when
//! the store next completes a write, and on [`JobStore::flush_pending_settlements`]. There is no
//! timer and no sleep: only store activity and that explicit call drive a retry.
//!
//! Who wins. A held write is the runner's or the owner's. An explicit owner settle
//! ([`JobStore::settle_terminal`], [`crate::JobControl::settle`]) on a job whose held write is not
//! stored yet replaces it, extension values included; the runner's own write never replaces a
//! held one; once the terminal row is stored a conflicting settle is `illegal_transition`.
//!
//! Restart. A held transition is also written to a small journal file, one file per job, in
//! `<database file>.settlements/` next to the database, through `rightkit_fs`'s atomic write
//! (temp file, `fsync`, rename). The journal does not depend on the table that refused the write.
//! Opening the store reads the journal and writes each recorded transition, so a job whose
//! handler finished is settled the way the handler left it instead of being run again. A
//! transition that cannot be written yet stays pending, and a runner does not list or run such a
//! job (see [`crate::UnsettledRecovery`]). A journal file that cannot be read (a permission
//! error, a sharing violation while another process replaces it, an I/O error) is not judged bad:
//! it stays where it is, shows in [`JobStore::pending_settlements`] with an empty status and
//! the read error, and is read again by [`JobStore::flush_pending_settlements`]. Only a file that
//! was read and fails to parse or validate is set aside as `.json.bad`. While a file cannot be
//! read, its job counts as unsettled and is not run (unless [`crate::UnsettledRecovery::Rerun`]).
//!
//! Limits. The journal needs a writable directory next to the database: when that fails too
//! (disk full), the entry is memory-only ([`UnsettledJob::durable`] is false) and a crash loses
//! it. The set is bounded by [`MAX_PENDING_SETTLEMENTS`] entries and
//! [`MAX_PENDING_SETTLEMENT_BYTES`] bytes; past either bound the write is not held and its error
//! is returned, as before.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use rightkit_db::write_txn;
use serde_json::{json, Map, Value};

use super::{Event, Expect, Job, JobRecord, JobStore, Transition, CANCELLED, COMPLETE};
use crate::config::StatusModel;
use crate::error::{JobError, JobResult};
use crate::runner::{EventSink, JobLock};

/// Most terminal writes held in memory at once. A write that fails while the set is full is not
/// held: its error is returned.
pub const MAX_PENDING_SETTLEMENTS: usize = 64;
/// Most bytes (results, errors, extension values, ids) held at once, counted from their JSON.
pub const MAX_PENDING_SETTLEMENT_BYTES: usize = 4 * 1024 * 1024;

/// Retries of one entry that run immediately; later ones wait [`SLOW_RETRY`] between tries.
const FAST_RETRIES: u32 = 3;
const SLOW_RETRY: Duration = Duration::from_secs(1);

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A lifecycle event (`complete`, `failed`, ...) written in the same transaction as the terminal
/// state it announces.
#[derive(Debug, Clone)]
pub(crate) struct LifecycleEvent {
    pub(crate) stage: String,
    pub(crate) progress: Option<f64>,
    pub(crate) message: Option<String>,
}

impl LifecycleEvent {
    pub(crate) fn new(stage: &str, progress: Option<f64>, message: Option<&str>) -> Self {
        Self {
            stage: stage.into(),
            progress,
            message: message.map(Into::into),
        }
    }
}

/// One terminal write to make: now, or later if storage refuses it.
pub(crate) struct SettleRequest {
    pub(crate) job_id: String,
    /// Attempt generation the write is fenced to (`None`: unfenced).
    pub(crate) fence: Option<i64>,
    pub(crate) transition: Transition,
    pub(crate) event: Option<LifecycleEvent>,
    /// The job's per-job lock. Kept with the held write, dropped with it, or dropped at once
    /// when the write lands.
    pub(crate) claim: Option<JobLock>,
    /// Receives `event` if the write lands later than this call.
    pub(crate) sink: Option<EventSink>,
    /// Hold a write that fails on storage (otherwise return its error).
    pub(crate) defer: bool,
    /// An explicit settle by the job's owner (`JobStore::settle_terminal`, `JobControl::settle`),
    /// as opposed to the runner's own write. See [`JobStore::settle_terminal`] for the rule.
    pub(crate) owner: bool,
}

#[allow(clippy::large_enum_variant)]
pub(crate) enum Settle {
    /// Committed. `record` is `None` when the job was already terminal (nothing was written).
    Written {
        record: Option<JobRecord>,
        event: Option<Event>,
    },
    /// Storage refused the write; it is held and will be retried.
    Deferred,
}

/// Result of [`JobStore::settle_terminal`] and [`crate::JobControl::settle`].
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Settlement {
    /// The terminal state is stored. `None`: the job was already terminal and nothing changed.
    Written(Option<JobRecord>),
    /// Storage refused the write (`db` or `io`). It is kept in memory and in the journal, with
    /// the job's claim held once the runner has it, and retried (see
    /// [`JobStore::flush_pending_settlements`]). The job reads as non-terminal until it lands.
    Deferred,
}

/// What a flush did.
#[derive(Debug, Clone, Default)]
pub struct FlushReport {
    /// Held writes that are no longer pending because the job's terminal state is stored: written
    /// by this flush, or already there.
    pub settled: usize,
    /// Held writes given up because they can never apply (the job is gone, a newer attempt
    /// superseded the write, a hook refused it), with the reason. They are removed from the
    /// journal.
    pub dropped: Vec<(String, JobError)>,
    /// Held writes still pending after the flush.
    pub pending: usize,
}

/// A job whose handler finished but whose terminal state is not stored yet.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnsettledJob {
    pub job_id: String,
    /// The terminal status the job will get: `complete`, `failed` or `cancelled`. Empty for a
    /// journal file that exists but could not be read at open: its outcome is unknown.
    pub status: String,
    /// The transition is in the journal file, so it survives a crash and is applied at the next
    /// open. False: memory only (the journal could not be written).
    pub durable: bool,
    /// A runner in this process holds the job's lock for it. False: the entry came from the
    /// journal at open.
    pub claimed: bool,
    /// Failed write attempts so far.
    pub attempts: u32,
    /// The last storage error.
    pub last_error: String,
}

/// What [`JobStore::shutdown_detailed`] (also on `Runner` and `StagedPool`) found.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct SettlementShutdown {
    /// Held writes that landed during the shutdown flush.
    pub settled: usize,
    /// Held writes given up (see [`FlushReport::dropped`]).
    pub dropped: Vec<(String, JobError)>,
    /// Jobs that finished but could not be stored: "finished, unsettled". Those with
    /// [`UnsettledJob::durable`] are applied at the next open; the others are lost with the
    /// process, and the next open sees them as unfinished.
    pub unsettled: Vec<UnsettledJob>,
    /// Admissions, extension writes and deletes still held in memory (see
    /// [`JobStore::admit`], [`JobStore::set_ext_later`], [`JobStore::delete_later`]). They are not
    /// journalled: they are lost with the process.
    pub deferred: Vec<crate::DeferredOp>,
}

impl SettlementShutdown {
    /// Nothing finished is left unstored.
    pub fn is_clean(&self) -> bool {
        self.unsettled.is_empty() && self.deferred.is_empty()
    }
}

struct Entry {
    job_id: String,
    generation: Option<i64>,
    transition: Transition,
    event: Option<LifecycleEvent>,
    claim: Option<JobLock>,
    sink: Option<EventSink>,
    last_error: String,
    attempts: u32,
    last_try: Instant,
    durable: bool,
    bytes: usize,
}

impl Entry {
    fn due(&self, force: bool) -> bool {
        force || self.attempts < FAST_RETRIES || self.last_try.elapsed() >= SLOW_RETRY
    }
}

/// Snapshot of an entry taken to write it without holding the pending lock.
struct Work {
    job_id: String,
    generation: Option<i64>,
    transition: Transition,
    event: Option<LifecycleEvent>,
}

pub(super) struct SettleState {
    pending: Mutex<Vec<Entry>>,
    /// `pending.len()`, readable without the lock: the check every write makes.
    len: AtomicUsize,
    /// Serialises flushes; an opportunistic flush skips when one is running.
    flush: Mutex<()>,
    /// Jobs whose runner is still announcing a terminal state: not prunable meanwhile.
    delivering: Mutex<HashMap<String, usize>>,
    /// `<database file>.settlements/`, or `None` for a database without a file name.
    dir: Option<PathBuf>,
    /// Journal files found at open that could not be read (not "unparseable": those are set
    /// aside). They stay where they are, are reported as unsettled, and are read again on an
    /// explicit flush.
    unread: Mutex<Vec<UnreadJournal>>,
}

/// A journal file that exists but could not be read.
struct UnreadJournal {
    path: PathBuf,
    error: String,
    /// Reads that failed so far.
    attempts: u32,
}

impl SettleState {
    pub(super) fn new(db: &Path) -> Self {
        let dir = db
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty() && *n != ":memory:" && !n.starts_with("file:"))
            .map(|n| db.with_file_name(format!("{n}.settlements")));
        Self {
            pending: Mutex::new(Vec::new()),
            len: AtomicUsize::new(0),
            flush: Mutex::new(()),
            delivering: Mutex::new(HashMap::new()),
            dir,
            unread: Mutex::new(Vec::new()),
        }
    }
}

/// Keeps a job out of `prune` until dropped: its terminal state is written but its runner has
/// not finished announcing it.
pub(crate) struct DeliveryPin<'a> {
    store: &'a JobStore,
    id: String,
}

impl Drop for DeliveryPin<'_> {
    fn drop(&mut self) {
        let mut m = lk(&self.store.settle.delivering);
        if let Some(n) = m.get_mut(&self.id) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.id);
            }
        }
    }
}

/// The row as it will read once `t` lands: `base` with the status, error and result of `t`.
pub(crate) fn projected(base: &Job, t: &Transition, at: String) -> Job {
    let mut job = base.clone();
    if let Some(to) = &t.to {
        job.status = to.clone();
    }
    if let Some(e) = &t.error {
        job.error = e.clone();
    }
    if let Some(r) = &t.result {
        job.result = Some(r.clone());
    }
    job.updated_at = at;
    job
}

/// The event for an explicit settle that replaces a held write which had one.
fn owner_event(status: Option<&str>) -> LifecycleEvent {
    match status {
        Some(COMPLETE) => LifecycleEvent::new("complete", Some(1.0), Some("settled by owner")),
        Some(CANCELLED) => LifecycleEvent::new("cancelled", None, Some("settled by owner")),
        _ => LifecycleEvent::new("failed", None, Some("settled by owner")),
    }
}

/// A write worth holding: the database or the disk refused it.
pub(crate) fn is_storage_error(e: &JobError) -> bool {
    matches!(e.code.as_str(), "db" | "io")
}

/// File-name-safe job id (the rule `JobLocks` applies).
fn journal_safe(job_id: &str) -> bool {
    !job_id.is_empty() && !job_id.contains(['/', '\\', '.'])
}

fn entry_bytes(job_id: &str, t: &Transition, ev: &Option<LifecycleEvent>) -> usize {
    let mut n = 256 + job_id.len();
    if let Some(Some(e)) = &t.error {
        n += e.to_string().len();
    }
    if let Some(r) = &t.result {
        n += r.to_string().len();
    }
    n += Value::Object(t.ext.clone()).to_string().len();
    if let Some(e) = ev {
        n += e.stage.len() + e.message.as_ref().map_or(0, String::len);
    }
    n
}

fn entry_json(e: &Entry, at: String) -> Value {
    let t = &e.transition;
    let mut m = Map::new();
    m.insert("version".into(), json!(1));
    m.insert("job_id".into(), json!(e.job_id));
    m.insert("generation".into(), json!(e.generation));
    m.insert("to".into(), json!(t.to));
    if let Some(err) = &t.error {
        m.insert("error".into(), err.clone().unwrap_or(Value::Null));
    }
    if let Some(r) = &t.result {
        m.insert("result".into(), r.clone());
    }
    if !t.ext.is_empty() {
        m.insert("ext".into(), Value::Object(t.ext.clone()));
    }
    if let Some(ev) = &e.event {
        m.insert(
            "event".into(),
            json!({"stage": ev.stage, "progress": ev.progress, "message": ev.message}),
        );
    }
    m.insert("recorded_at".into(), json!(at));
    Value::Object(m)
}

type Parsed = (String, Option<i64>, Transition, Option<LifecycleEvent>);

fn parse_entry(v: &Value) -> Option<Parsed> {
    let o = v.as_object()?;
    if o.get("version").and_then(Value::as_i64) != Some(1) {
        return None;
    }
    let job_id = o.get("job_id")?.as_str()?.to_string();
    if !journal_safe(&job_id) {
        return None;
    }
    let to = o.get("to")?.as_str()?.to_string();
    if !StatusModel::is_terminal(&to) {
        return None;
    }
    let mut t = Transition::to(to);
    t.error = match o.get("error") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(e) => Some(Some(e.clone())),
    };
    t.result = o.get("result").cloned();
    if let Some(Value::Object(x)) = o.get("ext") {
        t.ext = x.clone();
    }
    let event = o.get("event").and_then(|e| {
        Some(LifecycleEvent {
            stage: e.get("stage")?.as_str()?.to_string(),
            progress: e.get("progress").and_then(Value::as_f64),
            message: e.get("message").and_then(Value::as_str).map(String::from),
        })
    });
    Some((
        job_id,
        o.get("generation").and_then(Value::as_i64),
        t,
        event,
    ))
}

impl JobStore {
    /// Apply `t` to `job_id` (inside one write transaction with the hook), together with an
    /// optional lifecycle event. `Ok(None)` when the job is already terminal. The shared body of
    /// [`JobStore::transition`] and the settle-later path.
    pub(super) fn transition_event_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        t: &Transition,
        event: Option<&LifecycleEvent>,
    ) -> JobResult<Option<(JobRecord, Option<Event>)>> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        // Latest coalesced progress lands before the state change, in the same durable commit.
        let done = self.table.transition_on(
            &tx,
            job_id,
            &Expect::fence_only(fence),
            t,
            event,
            &|c, id| self.flush_pending_in(c, id),
        )?;
        let Some((after, ev)) = done else {
            return Ok(None);
        };
        tx.commit()?;
        drop(conn);
        if after.job.is_terminal() {
            self.settle(job_id, after.job.status == CANCELLED);
        }
        Ok(Some((after, ev)))
    }

    /// Write the terminal transition `t` (`complete`, `failed` or `cancelled`) of `job_id`. If
    /// the database refuses it on storage (`db` or `io`), the transition is kept instead of
    /// lost and `Settlement::Deferred` is returned: it is retried when the store next completes a
    /// write and on [`JobStore::flush_pending_settlements`], and journaled so a restart applies
    /// it (see the module notes). Any other error is returned and nothing is kept.
    ///
    /// The rule when the job already has an outcome:
    /// - **Held, not yet stored** (the row is still non-terminal): this explicit settle
    ///   **replaces** the held write, whether the runner or an earlier settle made it. The new
    ///   transition is kept whole, extension values included, the journal file is rewritten, the
    ///   job's claim and sink stay, and a lifecycle event the held write carried is replaced by
    ///   one for the new status. The write is attempted at once; if storage accepts it the stale
    ///   held write is dropped. The runner's own write never replaces a held one.
    /// - **Already stored** (the row is terminal): nothing is written or merged. The same status
    ///   is idempotent (`Written(None)`); a different one is refused with `illegal_transition`.
    pub fn settle_terminal(&self, job_id: &str, t: &Transition) -> JobResult<Settlement> {
        self.settle_terminal_in(job_id, None, t)
    }

    /// [`JobStore::settle_terminal`] for the attempt holding `generation` (fenced).
    pub fn settle_terminal_fenced(
        &self,
        job_id: &str,
        generation: i64,
        t: &Transition,
    ) -> JobResult<Settlement> {
        self.settle_terminal_in(job_id, Some(generation), t)
    }

    fn settle_terminal_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        t: &Transition,
    ) -> JobResult<Settlement> {
        match t.to.as_deref() {
            Some(s) if StatusModel::is_terminal(s) => {}
            _ => {
                return Err(JobError::bad_input(
                    "a settlement moves to complete, failed or cancelled",
                ))
            }
        }
        let out = self.settle_request(SettleRequest {
            job_id: job_id.into(),
            fence,
            transition: t.clone(),
            event: None,
            claim: None,
            sink: None,
            defer: true,
            owner: true,
        })?;
        Ok(match out {
            Settle::Written { record, .. } => Settlement::Written(record),
            Settle::Deferred => Settlement::Deferred,
        })
    }

    /// The terminal write of the runner or of the job's owner: commit it, or hold it.
    pub(crate) fn settle_request(&self, req: SettleRequest) -> JobResult<Settle> {
        let SettleRequest {
            job_id,
            fence,
            transition,
            mut event,
            claim,
            sink,
            defer,
            owner,
        } = req;
        // A settle and a flush never interleave, and neither do two settles of one store. A
        // flush copies a held write, commits the copy and then removes the entry by job id; an
        // owner replacing the held outcome in between would be told `Deferred` while the flush
        // stored the replaced outcome and then removed the owner's entry and its journal file.
        // The runner takes the same lock: otherwise an owner whose write storage refused could
        // hold its outcome between the runner's look at the held writes and the runner's commit,
        // and the runner's commit (then the flush after it, finding the row terminal) would
        // drop the owner's accepted outcome. Held from before the look at the held write until
        // this settle has committed or is held; released before any callback and before the
        // opportunistic flush. Order: flush, then pending, then the connection; nothing takes
        // them the other way round. A `StoreHook` runs with the connection locked and must not
        // call back into the store (it would wait for the connection it is running under).
        let flush_guard = lk(&self.settle.flush);
        let mut prior_sink = None;
        let (claim, sink) = if owner {
            // A later explicit outcome replaces a held one; keep its announcement going.
            if let Some((had_event, held_sink)) = self.pending_info(&job_id) {
                if had_event && event.is_none() {
                    event = Some(owner_event(transition.to.as_deref()));
                }
                prior_sink = held_sink;
            }
            (claim, sink)
        } else if defer {
            // An outcome already held for this job stands; the runner never replaces it.
            match self.adopt(&job_id, claim, sink) {
                Ok(_) => return Ok(Settle::Deferred),
                Err(back) => back,
            }
        } else {
            (claim, sink)
        };
        match self.transition_event_in(&job_id, fence, &transition, event.as_ref()) {
            Ok(Some((record, ev))) => {
                if owner {
                    // The stored outcome is this one; the stale held write is moot.
                    self.take_entry(&job_id);
                }
                // The job is terminal: its lock file goes with its claim.
                if let Some(claim) = claim {
                    if record.job.is_terminal() {
                        claim.release_removing();
                    }
                }
                // A sink may flush; so does `after_write`.
                drop(flush_guard);
                if owner {
                    if let (Some(s), Some(e)) = (&prior_sink, &ev) {
                        let _ = catch_unwind(AssertUnwindSafe(|| s(e)));
                    }
                }
                self.after_write();
                Ok(Settle::Written {
                    record: Some(record),
                    event: ev,
                })
            }
            Ok(None) if owner => {
                // Already terminal: never merged. The same outcome is idempotent.
                let now = self.get(&job_id)?;
                if transition.to.as_deref() != Some(now.status.as_str()) {
                    return Err(JobError::new(
                        "illegal_transition",
                        format!(
                            "job {job_id} is already {}; it cannot be settled as {}",
                            now.status,
                            transition.to.as_deref().unwrap_or("?")
                        ),
                    ));
                }
                self.take_entry(&job_id);
                Ok(Settle::Written {
                    record: None,
                    event: None,
                })
            }
            Ok(None) => {
                // Already terminal (cancelled meanwhile): the claim and its lock file go.
                if let Some(claim) = claim {
                    claim.release_removing();
                }
                Ok(Settle::Written {
                    record: None,
                    event: None,
                })
            }
            Err(e) if defer && is_storage_error(&e) => {
                let bytes = entry_bytes(&job_id, &transition, &event);
                let entry = Entry {
                    job_id,
                    generation: fence,
                    transition,
                    event,
                    claim,
                    sink,
                    last_error: e.message.clone(),
                    attempts: 0,
                    last_try: Instant::now(),
                    durable: false,
                    bytes,
                };
                let held = if owner {
                    self.upsert_entry(entry)
                } else {
                    self.push_entry(entry, true)
                };
                if held {
                    Ok(Settle::Deferred)
                } else {
                    Err(e)
                }
            }
            Err(e) => Err(e),
        }
    }

    /// `(carries a lifecycle event, sink)` of the held write of `job_id`, if any.
    fn pending_info(&self, job_id: &str) -> Option<(bool, Option<EventSink>)> {
        if self.settle.len.load(Ordering::Relaxed) == 0 {
            return None;
        }
        lk(&self.settle.pending)
            .iter()
            .find(|e| e.job_id == job_id)
            .map(|e| (e.event.is_some(), e.sink.clone()))
    }

    /// Hold `entry`, replacing the held write of the same job (its claim and sink stay) and
    /// rewriting the journal file. If the rewrite fails the old file is removed: replaying the
    /// replaced outcome would be worse than none.
    ///
    /// Look and insert are one step under the pending lock: were the lock released between
    /// them, a runner could hold its own outcome in the gap and this call would report the
    /// owner's outcome held while the runner's stood.
    fn upsert_entry(&self, entry: Entry) -> bool {
        let mut p = lk(&self.settle.pending);
        if let Some(e) = p.iter_mut().find(|e| e.job_id == entry.job_id) {
            e.generation = entry.generation;
            e.transition = entry.transition;
            e.event = entry.event;
            e.bytes = entry.bytes;
            e.last_error = entry.last_error;
            if e.claim.is_none() {
                e.claim = entry.claim;
            }
            if e.sink.is_none() {
                e.sink = entry.sink;
            }
            let ok = self.write_journal(e);
            if !ok {
                self.remove_journal(&e.job_id);
            }
            e.durable = ok;
            return true;
        }
        self.push_locked(&mut p, entry, true)
    }

    /// Merge `claim` and `sink` into the held write of `job_id` and return its transition. When
    /// there is none, hand both back.
    #[allow(clippy::type_complexity)]
    // The error hands the caller its own claim (and sink) back, so it is as large as they are;
    // boxing it would only add an allocation to a path that is not hot.
    #[allow(clippy::result_large_err)]
    fn adopt(
        &self,
        job_id: &str,
        claim: Option<JobLock>,
        sink: Option<EventSink>,
    ) -> Result<Transition, (Option<JobLock>, Option<EventSink>)> {
        if self.settle.len.load(Ordering::Relaxed) == 0 {
            return Err((claim, sink));
        }
        let mut p = lk(&self.settle.pending);
        match p.iter_mut().find(|e| e.job_id == job_id) {
            Some(e) => {
                if e.claim.is_none() {
                    e.claim = claim;
                }
                if e.sink.is_none() {
                    e.sink = sink;
                }
                Ok(e.transition.clone())
            }
            None => Err((claim, sink)),
        }
    }

    /// The runner finished a handler and found a write held for the job (the handler deferred it
    /// through `JobControl::settle`): the runner writes nothing, takes over the claim, and
    /// returns the held transition. `Err` gives the claim back.
    // The error hands the caller its own claim (and sink) back, so it is as large as they are;
    // boxing it would only add an allocation to a path that is not hot.
    #[allow(clippy::result_large_err)]
    pub(crate) fn adopt_claim(
        &self,
        job_id: &str,
        claim: JobLock,
        sink: Option<EventSink>,
    ) -> Result<Transition, JobLock> {
        match self.adopt(job_id, Some(claim), sink) {
            Ok(t) => Ok(t),
            Err((claim, _)) => Err(claim.expect("the claim was passed in")),
        }
    }

    /// The held transition of `job_id`, if any.
    pub(crate) fn pending_transition(&self, job_id: &str) -> Option<Transition> {
        if self.settle.len.load(Ordering::Relaxed) == 0 {
            return None;
        }
        lk(&self.settle.pending)
            .iter()
            .find(|e| e.job_id == job_id)
            .map(|e| e.transition.clone())
    }

    /// Whether a terminal write is held for `job_id`, or may be: its journal file exists and
    /// could not be read, so its outcome is not known yet.
    pub(crate) fn has_pending_settlement(&self, job_id: &str) -> bool {
        // `unread` first: a retry moves an entry from there into the held set while holding
        // the `unread` lock, so looking in the other order could miss it in both.
        let unread = lk(&self.settle.unread)
            .iter()
            .any(|u| u.path.file_stem().and_then(|n| n.to_str()) == Some(job_id));
        unread || self.pending_transition(job_id).is_some()
    }

    /// Whether a journal file is waiting to be read again.
    pub(crate) fn has_unread_journal(&self) -> bool {
        !lk(&self.settle.unread).is_empty()
    }

    /// Attach the lifecycle event that announces the held write of `job_id` when it lands
    /// (and journal it again), unless it already has one.
    pub(crate) fn set_pending_event(&self, job_id: &str, event: LifecycleEvent) {
        let mut p = lk(&self.settle.pending);
        if let Some(e) = p.iter_mut().find(|e| e.job_id == job_id) {
            if e.event.is_none() {
                e.event = Some(event);
                e.bytes = entry_bytes(&e.job_id, &e.transition, &e.event);
                if self.write_journal(e) {
                    e.durable = true;
                }
            }
        }
    }

    /// Give up a held write that came from the journal (no runner holds it) so the job is
    /// recovered as unfinished. True when one was discarded.
    pub(crate) fn discard_unclaimed_settlement(&self, job_id: &str) -> bool {
        // Under the flush lock, like a settle: a flush that had already copied this entry would
        // otherwise commit it after the discard, and an owner settle held in between would have
        // its journal file removed below while its entry said the file exists.
        let _flush = lk(&self.settle.flush);
        let entry = {
            let mut p = lk(&self.settle.pending);
            match p
                .iter()
                .position(|e| e.job_id == job_id && e.claim.is_none())
            {
                Some(i) => {
                    let e = p.remove(i);
                    self.settle.len.store(p.len(), Ordering::Relaxed);
                    Some(e)
                }
                None => None,
            }
        };
        match entry {
            Some(e) => {
                self.remove_journal(&e.job_id);
                true
            }
            None => false,
        }
    }

    /// Insert `entry`, journal it, and keep the count. False when the bounds are reached (a
    /// replayed entry is never refused: it is already on disk).
    fn push_entry(&self, entry: Entry, bounded: bool) -> bool {
        let mut p = lk(&self.settle.pending);
        self.push_locked(&mut p, entry, bounded)
    }

    /// [`Self::push_entry`] for a caller that already holds the pending lock.
    fn push_locked(&self, p: &mut Vec<Entry>, mut entry: Entry, bounded: bool) -> bool {
        if p.iter().any(|e| e.job_id == entry.job_id) {
            return true;
        }
        if bounded {
            let held: usize = p.iter().map(|e| e.bytes).sum();
            if p.len() >= MAX_PENDING_SETTLEMENTS
                || held.saturating_add(entry.bytes) > MAX_PENDING_SETTLEMENT_BYTES
            {
                return false;
            }
        }
        if !entry.durable {
            entry.durable = self.write_journal(&entry);
        }
        p.push(entry);
        self.settle.len.store(p.len(), Ordering::Relaxed);
        true
    }

    fn write_journal(&self, e: &Entry) -> bool {
        let Some(dir) = &self.settle.dir else {
            return false;
        };
        if !journal_safe(&e.job_id) {
            return false;
        }
        let bytes = serde_json::to_vec(&entry_json(e, self.cfg.now())).unwrap_or_default();
        let options = rightkit_fs::AtomicOptions {
            private: true,
            create_parents: true,
            durable: true,
        };
        rightkit_fs::atomic_write_with(&dir.join(format!("{}.json", e.job_id)), options, |f| {
            f.write_all(&bytes)
        })
        .is_ok()
    }

    fn remove_journal(&self, job_id: &str) {
        if let Some(dir) = &self.settle.dir {
            if journal_safe(job_id) {
                let _ = std::fs::remove_file(dir.join(format!("{job_id}.json")));
            }
        }
    }

    fn take_entry(&self, job_id: &str) -> Option<Entry> {
        let entry = {
            let mut p = lk(&self.settle.pending);
            let i = p.iter().position(|e| e.job_id == job_id)?;
            let e = p.remove(i);
            self.settle.len.store(p.len(), Ordering::Relaxed);
            e
        };
        self.remove_journal(&entry.job_id);
        Some(entry)
    }

    /// Run after a store write completed: retry the held writes that are due. Cheap when nothing
    /// is held. Never called with the connection locked.
    pub(super) fn after_write(&self) {
        self.after_write_deferred();
        if self.settle.len.load(Ordering::Relaxed) == 0 {
            return;
        }
        let _ = self.flush_impl(false);
    }

    /// Try every held terminal write now, regardless of how recently it was tried. Stops at the
    /// first storage error (the rest would meet the same one) and reports what is still
    /// pending. Safe to call at any time and from any thread; a write that lands removes its
    /// journal file, drops the job's claim and delivers its lifecycle event to the runner's sink.
    pub fn flush_pending_settlements(&self) -> FlushReport {
        self.flush_impl(true)
    }

    fn flush_impl(&self, force: bool) -> FlushReport {
        let mut report = FlushReport::default();
        let guard = if force {
            lk(&self.settle.flush)
        } else {
            match self.settle.flush.try_lock() {
                Ok(g) => g,
                Err(TryLockError::Poisoned(p)) => p.into_inner(),
                Err(TryLockError::WouldBlock) => return report,
            }
        };
        if force {
            self.retry_unread_journal();
        }
        let work: Vec<Work> = lk(&self.settle.pending)
            .iter()
            .filter(|e| e.due(force))
            .map(|e| Work {
                job_id: e.job_id.clone(),
                generation: e.generation,
                transition: e.transition.clone(),
                event: e.event.clone(),
            })
            .collect();
        let mut deliveries: Vec<(EventSink, Event, DeliveryPin<'_>)> = Vec::new();
        for w in work {
            let pin = self.pin_delivery(&w.job_id);
            match self.transition_event_in(&w.job_id, w.generation, &w.transition, w.event.as_ref())
            {
                Ok(done) => {
                    let mut entry = self.take_entry(&w.job_id);
                    if let Some(claim) = entry.as_mut().and_then(|e| e.claim.take()) {
                        claim.release_removing();
                    }
                    if let (Some(Some(sink)), Some((_, Some(ev)))) =
                        (entry.as_ref().map(|e| e.sink.clone()), done)
                    {
                        deliveries.push((sink, ev, pin));
                    }
                    report.settled += 1;
                }
                Err(e) if is_storage_error(&e) => {
                    let mut p = lk(&self.settle.pending);
                    if let Some(entry) = p.iter_mut().find(|x| x.job_id == w.job_id) {
                        entry.attempts += 1;
                        entry.last_try = Instant::now();
                        entry.last_error = e.message.clone();
                    }
                    break;
                }
                Err(e) => {
                    self.take_entry(&w.job_id);
                    report.dropped.push((w.job_id.clone(), e));
                }
            }
        }
        report.pending = lk(&self.settle.pending).len();
        drop(guard);
        for (sink, ev, _pin) in deliveries {
            let _ = catch_unwind(AssertUnwindSafe(|| sink(&ev)));
        }
        report
    }

    /// Jobs whose handler finished but whose terminal state is not stored: "finished,
    /// unsettled", plus any journal file that could not be read (empty `status`). Empty when
    /// nothing is held.
    pub fn pending_settlements(&self) -> Vec<UnsettledJob> {
        let mut out: Vec<UnsettledJob> = lk(&self.settle.pending)
            .iter()
            .map(|e| UnsettledJob {
                job_id: e.job_id.clone(),
                status: e.transition.to.clone().unwrap_or_default(),
                durable: e.durable,
                claimed: e.claim.is_some(),
                attempts: e.attempts,
                last_error: e.last_error.clone(),
            })
            .collect();
        // A journal file that exists but could not be read: its outcome is unknown, so `status`
        // is empty. It is in the journal (`durable`) and is read again on the next explicit flush.
        out.extend(lk(&self.settle.unread).iter().map(|u| {
            UnsettledJob {
                job_id: u
                    .path
                    .file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                status: String::new(),
                durable: true,
                claimed: false,
                attempts: u.attempts,
                last_error: format!("journal file could not be read: {}", u.error),
            }
        }));
        out
    }

    /// The last chance to store what is held: one flush, then the report of what could not be
    /// stored. Call it when the process is about to exit. Entries that are
    /// [`UnsettledJob::durable`] are applied by the next open; the others are lost with the
    /// process. `Runner::shutdown_detailed` and `StagedPool::shutdown_detailed` call this.
    pub fn shutdown_detailed(&self) -> SettlementShutdown {
        let report = self.flush_pending_settlements();
        let deferred = self.flush_deferred();
        let mut dropped = report.dropped;
        dropped.extend(deferred.dropped);
        SettlementShutdown {
            settled: report.settled,
            dropped,
            unsettled: self.pending_settlements(),
            deferred: self.pending_deferred(),
        }
    }

    /// Read one journal file and hold what it records. `Err` only when the file could not be
    /// read; the file is then untouched. A file that was read but is not a valid entry is set
    /// aside as `.json.bad` and is `Ok(false)`: only content that was read and failed to parse
    /// or validate is judged bad.
    fn ingest_journal_file(&self, path: &Path) -> std::io::Result<bool> {
        let bytes = rightkit_fs::read_replaced(path)?;
        let parsed = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| parse_entry(&v));
        let Some((job_id, generation, transition, event)) = parsed else {
            // Not ours or not valid: set it aside, never delete it.
            let _ = std::fs::rename(path, path.with_extension("json.bad"));
            return Ok(false);
        };
        let bytes = entry_bytes(&job_id, &transition, &event);
        Ok(self.push_entry(
            Entry {
                job_id,
                generation,
                transition,
                event,
                claim: None,
                sink: None,
                last_error: "recorded by an earlier run".into(),
                attempts: 0,
                last_try: Instant::now(),
                durable: true,
                bytes,
            },
            false,
        ))
    }

    /// Read again the journal files that could not be read at open. Once, with no sleep: a
    /// file that reads now is held like any other; one that is gone is forgotten; one that
    /// still cannot be read stays listed. Lock order is `unread` then `pending`, and nothing
    /// takes them the other way round.
    fn retry_unread_journal(&self) {
        let mut unread = lk(&self.settle.unread);
        unread.retain_mut(|u| match self.ingest_journal_file(&u.path) {
            Ok(_) => false,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => {
                u.attempts += 1;
                u.error = e.to_string();
                true
            }
        });
    }

    /// Read the journal left by an earlier run and write what it recorded. Run at open.
    ///
    /// Only a missing directory means "no journal". A directory that exists and cannot be
    /// listed (permission, I/O) may hold a durable Done or Cancelled for a job whose row still
    /// reads non-terminal; opening the store without it would let recovery run that job again.
    /// So the listing error is returned and the open fails; nothing is recovered until the
    /// journal can be enumerated.
    pub(super) fn replay_journal(&self) -> JobResult<()> {
        let Some(dir) = self.settle.dir.clone() else {
            return Ok(());
        };
        let unlisted = |e: std::io::Error| {
            JobError::new(
                "io",
                format!(
                    "settlement journal {} could not be listed: {e}",
                    dir.display()
                ),
            )
        };
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(unlisted(e)),
        };
        let mut loaded = false;
        let mut unread = Vec::new();
        for item in rd {
            let path = item.map_err(unlisted)?.path();
            // Temp files of an interrupted atomic write carry another extension.
            if path.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            match self.ingest_journal_file(&path) {
                Ok(pushed) => loaded |= pushed,
                // Gone between the listing and the read: nothing to settle.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // Could not be read (permission, a sharing violation while another process
                // replaces it, an I/O error): not proof the entry is bad. Leave the file
                // where it is, report it, and read it again later.
                Err(e) => unread.push(UnreadJournal {
                    path,
                    error: e.to_string(),
                    attempts: 1,
                }),
            }
        }
        if loaded {
            let _ = self.flush_impl(true);
        }
        // Recorded after the flush above, which reads the unread files again: they were just
        // tried, and the next explicit flush is the retry.
        lk(&self.settle.unread).extend(unread);
        Ok(())
    }

    /// Keep `job_id` out of `prune` until the returned pin drops.
    pub(crate) fn pin_delivery(&self, job_id: &str) -> DeliveryPin<'_> {
        *lk(&self.settle.delivering)
            .entry(job_id.to_string())
            .or_insert(0) += 1;
        DeliveryPin {
            store: self,
            id: job_id.to_string(),
        }
    }

    /// Jobs a runner is still announcing (see [`DeliveryPin`]).
    pub(super) fn delivering_ids(&self) -> HashSet<String> {
        lk(&self.settle.delivering).keys().cloned().collect()
    }
}

/// An owner settle and a flush of held writes never interleave: a flush that is committing the
/// runner's held outcome finishes first, and the owner is then told the truth (the row is already
/// terminal) instead of a held write for an outcome the flush would drop. The flush is paused
/// inside its commit with a `StoreHook`.
#[cfg(all(test, feature = "store"))]
mod restored_settle_flush_order_tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    use crate::rusqlite::Connection;
    use crate::{
        Job, JobControl, JobError, JobHandler, JobLocks, JobRecord, JobResult, JobStore, NewJob,
        RunOutcome, Runner, StoreConfig, StoreHook, Transition, CANCELLED, FAILED,
    };
    use serde_json::{json, Value};

    /// Fails terminal writes while `fail` is set; pauses the next one while `pause` is set.
    struct Gate {
        fail: AtomicBool,
        pause: AtomicBool,
        entered: Mutex<mpsc::Sender<()>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl StoreHook for Gate {
        fn on_transition(&self, _c: &Connection, _b: &JobRecord, a: &JobRecord) -> JobResult<()> {
            if !a.job.is_terminal() {
                return Ok(());
            }
            if self.fail.load(Ordering::SeqCst) {
                return Err(JobError::new("db", "database is locked (injected)"));
            }
            if self.pause.swap(false, Ordering::SeqCst) {
                self.entered.lock().unwrap().send(()).unwrap();
                let _ = self
                    .release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10));
            }
            Ok(())
        }
    }

    struct Boom;

    impl JobHandler for Boom {
        fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            Err(JobError::new("boom", "generic failure"))
        }
    }

    fn journal_files(dir: &Path) -> usize {
        std::fs::read_dir(dir.join("jobs.db.settlements"))
            .map(|rd| rd.flatten().count())
            .unwrap_or(0)
    }

    #[test]
    fn an_owner_settle_waits_for_a_flush_that_is_committing_the_held_outcome() {
        let dir = tempfile::tempdir().unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let gate = Arc::new(Gate {
            fail: AtomicBool::new(true),
            pause: AtomicBool::new(false),
            entered: Mutex::new(entered_tx),
            release: Mutex::new(release_rx),
        });
        let store = Arc::new(
            JobStore::open_configured(
                dir.path().join("jobs.db"),
                StoreConfig::new().hook(gate.clone()),
            )
            .unwrap(),
        );
        let runner = Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            Arc::new(Boom),
        );
        let id = store
            .submit(&NewJob {
                request_id: None,
                kind: "order".into(),
                request: json!({}),
            })
            .unwrap()
            .0
            .job_id;

        // The runner's FAILED is refused by storage and held.
        let RunOutcome::Unsettled(job) = runner.run(&id).unwrap() else {
            panic!("expected Unsettled");
        };
        assert_eq!(job.status, FAILED);

        // Storage works again; the flush stops inside its commit of the held FAILED.
        gate.fail.store(false, Ordering::SeqCst);
        gate.pause.store(true, Ordering::SeqCst);
        let flushing = {
            let store = store.clone();
            std::thread::spawn(move || store.flush_pending_settlements())
        };
        entered_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the flush reached its commit");

        // The owner settles the same job meanwhile.
        let (done_tx, done_rx) = mpsc::channel();
        let owner = {
            let (store, id) = (store.clone(), id.clone());
            std::thread::spawn(move || {
                let cancelled = Transition::to(CANCELLED).error(Some(
                    json!({"code": "cancelled", "message": "by the user", "retryable": false}),
                ));
                let out = store.settle_terminal(&id, &cancelled);
                done_tx.send(()).unwrap();
                out
            })
        };
        assert!(
            done_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "the owner settle finished while the flush was still committing"
        );

        release_tx.send(()).unwrap();
        let report = flushing.join().unwrap();
        assert_eq!(report.settled, 1);
        let error = owner
            .join()
            .unwrap()
            .expect_err("the row is already failed; a different outcome is refused, not held");
        assert_eq!(error.code, "illegal_transition");
        assert_eq!(store.record(&id).unwrap().job.status, FAILED);
        assert!(store.pending_settlements().is_empty());
        assert_eq!(journal_files(dir.path()), 0);
    }
}

/// Settle-later: a terminal write that storage refuses is held (with the job's claim), retried on
/// later store activity and on an explicit flush, journaled for a restart, and reported at
/// shutdown. Storage failures are injected through a `StoreHook` that fails terminal transitions
/// with a `db` error, which rolls the transaction back exactly as a busy or failing database would.
#[cfg(all(test, feature = "store"))]
mod restored_settle_later_tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::rusqlite::Connection;
    use crate::{
        Event, EventSink, HandlerOutcome, Job, JobControl, JobError, JobHandler, JobLocks,
        JobRecord, JobResult, JobStore, NewJob, RunOutcome, Runner, Settlement, StoreConfig,
        StoreHook, Transition, UnsettledRecovery, COMPLETE, MAX_PENDING_SETTLEMENTS, RUNNING,
    };
    use serde_json::{json, Value};

    fn new_job(mode: &str) -> NewJob {
        NewJob {
            request_id: None,
            kind: "settle".into(),
            request: json!({"mode": mode}),
        }
    }

    /// Fails every terminal transition with `code` while `fail` is on.
    struct Flaky {
        fail: AtomicBool,
        code: &'static str,
    }

    impl Flaky {
        fn new(fail: bool) -> Arc<Self> {
            Self::with_code(fail, "db")
        }
        fn with_code(fail: bool, code: &'static str) -> Arc<Self> {
            Arc::new(Self {
                fail: AtomicBool::new(fail),
                code,
            })
        }
        fn set(&self, fail: bool) {
            self.fail.store(fail, Ordering::SeqCst);
        }
    }

    impl StoreHook for Flaky {
        fn on_transition(&self, _c: &Connection, _b: &JobRecord, a: &JobRecord) -> JobResult<()> {
            if self.fail.load(Ordering::SeqCst) && a.job.is_terminal() {
                return Err(JobError::new(self.code, "database is locked (injected)"));
            }
            Ok(())
        }
    }

    /// Counts handler calls and completes (or settles through the control) as the request says.
    #[derive(Default)]
    struct Work {
        calls: AtomicUsize,
    }

    impl Work {
        fn run_shared(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"n": 1}))
        }
    }

    impl JobHandler for Work {
        fn run(&self, job: &Job, ctl: &JobControl) -> JobResult<Value> {
            self.run_shared(job, ctl)
        }

        fn run_outcome(&self, job: &Job, ctl: &Arc<JobControl>) -> JobResult<HandlerOutcome> {
            if job.request["mode"] == "settles_itself" {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let t = Transition::to(COMPLETE)
                    .result(json!({"by": "handler"}))
                    .error(None);
                // Written, or held by the store when storage refuses it: either way the handler is
                // done.
                match ctl.settle(&t)? {
                    Settlement::Written(_) | Settlement::Deferred => Ok(HandlerOutcome::Settled),
                }
            } else {
                self.run_shared(job, ctl).map(HandlerOutcome::Done)
            }
        }
    }

    struct Rig {
        dir: tempfile::TempDir,
        flaky: Arc<Flaky>,
        store: Arc<JobStore>,
        locks: JobLocks,
        work: Arc<Work>,
        events: Arc<Mutex<Vec<Event>>>,
        sink: EventSink,
    }

    fn open(dir: &Path, flaky: &Arc<Flaky>) -> Arc<JobStore> {
        let cfg = StoreConfig::new().hook(flaky.clone());
        Arc::new(JobStore::open_configured(dir.join("jobs.db"), cfg).unwrap())
    }

    fn rig(fail: bool) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let flaky = Flaky::new(fail);
        let store = open(dir.path(), &flaky);
        let locks = JobLocks::new(dir.path().join("locks"));
        let events: Arc<Mutex<Vec<Event>>> = Arc::default();
        let seen = events.clone();
        let sink: EventSink = Arc::new(move |ev: &Event| seen.lock().unwrap().push(ev.clone()));
        Rig {
            dir,
            flaky,
            store,
            locks,
            work: Arc::new(Work::default()),
            events,
            sink,
        }
    }

    impl Rig {
        fn runner(&self) -> Runner {
            Runner::new(self.store.clone(), self.locks.clone(), self.work.clone())
                .with_sink(self.sink.clone())
        }
        fn submit(&self, mode: &str) -> String {
            self.store.submit(&new_job(mode)).unwrap().0.job_id
        }
        fn complete_events(&self, id: &str) -> usize {
            self.events
                .lock()
                .unwrap()
                .iter()
                .filter(|e| e.job_id == id && e.stage == "complete")
                .count()
        }
        fn journal(&self) -> std::path::PathBuf {
            self.dir.path().join("jobs.db.settlements")
        }
    }

    fn journal_files(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                    .count()
            })
            .unwrap_or(0)
    }

    #[test]
    fn a_failed_terminal_write_is_held_with_its_claim_and_lands_on_flush() {
        let rig = rig(true);
        let id = rig.submit("work");
        let runner = rig.runner();

        // The write is refused: the outcome is not lost and not turned into another state.
        let RunOutcome::Unsettled(job) = runner.run(&id).unwrap() else {
            panic!("expected Unsettled");
        };
        assert_eq!(job.status, COMPLETE);
        assert_eq!(job.result, Some(json!({"n": 1})));
        assert_eq!(
            rig.store.get(&id).unwrap().status,
            RUNNING,
            "not stored yet"
        );
        let held = runner.pending_settlements();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].job_id, id);
        assert_eq!(held[0].status, COMPLETE);
        assert!(held[0].claimed && held[0].durable, "{held:?}");
        assert_eq!(held[0].attempts, 0);
        assert_eq!(journal_files(&rig.journal()), 1);

        // The claim is held: nobody runs the finished job again.
        assert!(rig.locks.try_lock(&id).unwrap().is_none());
        assert!(matches!(
            runner.run(&id).unwrap(),
            RunOutcome::LockedElsewhere(_)
        ));
        assert!(runner.recoverable_ids().unwrap().is_empty());
        assert!(runner.resume_recoverable().unwrap().is_empty());
        assert_eq!(rig.work.calls.load(Ordering::SeqCst), 1);

        // Still refused: still pending, the attempt counted.
        let report = runner.flush_pending_settlements();
        assert_eq!((report.settled, report.pending), (0, 1));
        assert_eq!(runner.pending_settlements()[0].attempts, 1);
        assert_eq!(rig.complete_events(&id), 0);

        // Storage recovers: one explicit flush lands the write exactly as the runner meant it.
        rig.flaky.set(false);
        let report = runner.flush_pending_settlements();
        assert_eq!((report.settled, report.pending), (1, 0));
        assert!(report.dropped.is_empty());
        let row = rig.store.get(&id).unwrap();
        assert_eq!(row.status, COMPLETE);
        assert_eq!(row.result, Some(json!({"n": 1})));
        // The terminal event was written with the state, and reaches the sink once, now.
        let stages: Vec<String> = rig
            .store
            .events_after(&id, 0)
            .unwrap()
            .into_iter()
            .map(|e| e.stage)
            .collect();
        assert_eq!(stages, vec!["started", "complete"]);
        assert_eq!(rig.complete_events(&id), 1);
        // Claim released, journal cleaned, nothing pending.
        assert!(rig.locks.try_lock(&id).unwrap().is_some());
        assert_eq!(journal_files(&rig.journal()), 0);
        assert!(runner.pending_settlements().is_empty());
        assert_eq!(rig.work.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_next_successful_store_write_retries_a_held_settlement() {
        let rig = rig(true);
        let id = rig.submit("work");
        let runner = rig.runner();
        assert!(matches!(runner.run(&id).unwrap(), RunOutcome::Unsettled(_)));
        assert_eq!(rig.store.get(&id).unwrap().status, RUNNING);

        // No flush call, no timer: an ordinary successful write is the retry.
        rig.flaky.set(false);
        rig.submit("other");
        assert_eq!(rig.store.get(&id).unwrap().status, COMPLETE);
        assert!(runner.pending_settlements().is_empty());
        assert_eq!(rig.complete_events(&id), 1);
    }

    #[test]
    fn shutdown_persists_what_it_can_and_reports_the_rest() {
        let rig = rig(true);
        let id = rig.submit("work");
        let runner = rig.runner();
        assert!(matches!(runner.run(&id).unwrap(), RunOutcome::Unsettled(_)));

        // Storage is still down at shutdown: the job is reported as finished and unsettled.
        let down = runner.shutdown_detailed();
        assert_eq!(down.settled, 0);
        assert!(!down.is_clean());
        assert_eq!(down.unsettled.len(), 1);
        assert_eq!(down.unsettled[0].job_id, id);
        assert_eq!(down.unsettled[0].status, COMPLETE);
        assert!(
            down.unsettled[0].durable,
            "the journal holds it for the next open"
        );

        // Storage is back: the shutdown flush stores it and the report is clean.
        rig.flaky.set(false);
        let up = runner.shutdown_detailed();
        assert_eq!(up.settled, 1);
        assert!(up.is_clean());
        assert_eq!(rig.store.get(&id).unwrap().status, COMPLETE);
    }

    #[test]
    fn a_restart_applies_the_journal_instead_of_running_the_finished_job_again() {
        let rig = rig(true);
        let id = rig.submit("work");
        let runner = rig.runner();
        assert!(matches!(runner.run(&id).unwrap(), RunOutcome::Unsettled(_)));
        assert_eq!(rig.work.calls.load(Ordering::SeqCst), 1);
        assert_eq!(rig.store.get(&id).unwrap().status, RUNNING);

        // The process goes away with the write still pending.
        drop(runner);
        let Rig {
            dir, work, store, ..
        } = rig;
        drop(store);

        // The next open reads the journal and writes the outcome the handler reached.
        let healthy = Flaky::new(false);
        let reopened = open(dir.path(), &healthy);
        let row = reopened.get(&id).unwrap();
        assert_eq!(row.status, COMPLETE);
        assert_eq!(row.result, Some(json!({"n": 1})));
        assert_eq!(journal_files(&dir.path().join("jobs.db.settlements")), 0);

        // Recovery has nothing to run: the handler is not called a second time.
        let runner = Runner::new(
            reopened.clone(),
            JobLocks::new(dir.path().join("locks")),
            work.clone(),
        );
        assert!(runner.recoverable_ids().unwrap().is_empty());
        assert!(runner.resume_recoverable().unwrap().is_empty());
        assert_eq!(work.calls.load(Ordering::SeqCst), 1);
        let stages: Vec<String> = reopened
            .events_after(&id, 0)
            .unwrap()
            .into_iter()
            .map(|e| e.stage)
            .collect();
        assert_eq!(stages, vec!["started", "complete"]);
    }

    #[test]
    fn a_journaled_outcome_that_still_cannot_be_written_parks_the_job_by_default() {
        let rig = rig(true);
        let id = rig.submit("work");
        let runner = rig.runner();
        assert!(matches!(runner.run(&id).unwrap(), RunOutcome::Unsettled(_)));
        drop(runner);
        let Rig {
            dir, work, store, ..
        } = rig;
        drop(store);

        // The database is still refusing at the next open: the entry comes back unclaimed.
        let down = Flaky::new(true);
        let reopened = open(dir.path(), &down);
        assert_eq!(reopened.get(&id).unwrap().status, RUNNING);
        let held = reopened.pending_settlements();
        assert_eq!(held.len(), 1);
        assert!(!held[0].claimed && held[0].durable);

        // Default: never run a handler that reported success again.
        let locks = JobLocks::new(dir.path().join("locks"));
        let runner = Runner::new(reopened.clone(), locks.clone(), work.clone());
        assert!(runner.recoverable_ids().unwrap().is_empty());
        assert!(runner.resume_recoverable().unwrap().is_empty());
        assert!(matches!(
            runner.run(&id).unwrap(),
            RunOutcome::Unsettled(j) if j.status == COMPLETE
        ));
        assert_eq!(work.calls.load(Ordering::SeqCst), 1);

        // Configured the other way, the held outcome is discarded and the job is recovered.
        down.set(false);
        let rerun = Runner::new(reopened.clone(), locks, work.clone())
            .with_unsettled_recovery(UnsettledRecovery::Rerun);
        assert_eq!(rerun.recoverable_ids().unwrap(), vec![id.clone()]);
        assert!(rerun.pending_settlements().is_empty());
        assert_eq!(journal_files(&dir.path().join("jobs.db.settlements")), 0);
        let outcomes = rerun.resume_recoverable().unwrap();
        assert!(matches!(&outcomes[0], RunOutcome::Finished(j) if j.status == COMPLETE));
        assert_eq!(work.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_handler_can_defer_its_own_terminal_write() {
        let rig = rig(true);
        let id = rig.submit("settles_itself");
        let runner = rig.runner();

        // The handler's write was refused and held; it returned Settled. The runner takes the claim.
        let RunOutcome::Unsettled(job) = runner.run(&id).unwrap() else {
            panic!("expected Unsettled");
        };
        assert_eq!(job.status, COMPLETE);
        assert_eq!(job.result, Some(json!({"by": "handler"})));
        let held = runner.pending_settlements();
        assert_eq!(held.len(), 1);
        assert!(held[0].claimed);
        assert!(rig.locks.try_lock(&id).unwrap().is_none());
        assert!(runner.recoverable_ids().unwrap().is_empty());

        rig.flaky.set(false);
        assert_eq!(runner.flush_pending_settlements().settled, 1);
        let row = rig.store.get(&id).unwrap();
        assert_eq!(row.status, COMPLETE);
        assert_eq!(row.result, Some(json!({"by": "handler"})));
        // The runner's own announcement of a handler-settled job follows the write.
        let stored: Vec<(String, Option<String>)> = rig
            .store
            .events_after(&id, 0)
            .unwrap()
            .into_iter()
            .map(|e| (e.stage, e.message))
            .collect();
        assert_eq!(
            stored,
            vec![
                ("started".to_string(), None),
                (
                    "complete".to_string(),
                    Some("settled by handler".to_string())
                )
            ]
        );
        assert_eq!(rig.work.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn errors_that_are_not_storage_failures_are_not_held() {
        // A hook refusal (a spend cap, say) is the app's decision: it is returned, never retried.
        let rig = {
            let dir = tempfile::tempdir().unwrap();
            let flaky = Flaky::with_code(true, "spend_cap");
            let store = open(dir.path(), &flaky);
            let locks = JobLocks::new(dir.path().join("locks"));
            Rig {
                dir,
                flaky,
                store,
                locks,
                work: Arc::new(Work::default()),
                events: Arc::default(),
                sink: Arc::new(|_: &Event| {}),
            }
        };
        let id = rig.submit("work");
        let runner = rig.runner();
        assert_eq!(runner.run(&id).unwrap_err().code, "spend_cap");
        assert!(runner.pending_settlements().is_empty());
        assert_eq!(journal_files(&rig.journal()), 0);
        assert_eq!(rig.store.get(&id).unwrap().status, RUNNING);
    }

    #[test]
    fn settle_later_can_be_switched_off() {
        let rig = rig(true);
        let id = rig.submit("work");
        let runner = rig.runner().with_settle_later(false);
        assert!(!runner.settle_later());

        // 0.2.9 behaviour: the error is returned, the job stays running and its lock is released.
        assert_eq!(runner.run(&id).unwrap_err().code, "db");
        assert!(runner.pending_settlements().is_empty());
        assert_eq!(journal_files(&rig.journal()), 0);
        assert!(rig.locks.try_lock(&id).unwrap().is_some());
        assert_eq!(runner.recoverable_ids().unwrap(), vec![id]);
    }

    #[test]
    fn the_held_set_is_bounded() {
        let rig = rig(true);
        let runner = rig.runner();
        let ids: Vec<String> = (0..MAX_PENDING_SETTLEMENTS + 1)
            .map(|i| rig.submit(&format!("work{i}")))
            .collect();
        let mut held = 0;
        let mut refused = 0;
        for id in &ids {
            match runner.run(id) {
                Ok(RunOutcome::Unsettled(_)) => held += 1,
                Err(e) => {
                    assert_eq!(e.code, "db");
                    refused += 1;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!((held, refused), (MAX_PENDING_SETTLEMENTS, 1));
        assert_eq!(runner.pending_settlements().len(), MAX_PENDING_SETTLEMENTS);
    }
}

/// An explicit owner settle is not discarded in favour of an earlier held outcome, and a journal
/// replay inside a run hands back the restored row. Storage failure is injected with a
/// `StoreHook` that fails terminal transitions with a `db` error.
#[cfg(all(test, feature = "store"))]
mod restored_settle_owner_tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::rusqlite::Connection;
    use crate::{
        Event, EventSink, ExtColumn, HandlerOutcome, Job, JobControl, JobError, JobHandler,
        JobLocks, JobRecord, JobResult, JobStore, NewJob, RunOutcome, Runner, Settlement,
        StoreConfig, StoreHook, Transition, CANCELLED, COMPLETE, FAILED, RUNNING,
    };
    use serde_json::{json, Value};

    struct Flaky {
        fail: AtomicBool,
    }

    impl StoreHook for Flaky {
        fn on_transition(&self, _c: &Connection, _b: &JobRecord, a: &JobRecord) -> JobResult<()> {
            if self.fail.load(Ordering::SeqCst) && a.job.is_terminal() {
                return Err(JobError::new("db", "database is locked (injected)"));
            }
            Ok(())
        }
    }

    fn flaky(fail: bool) -> Arc<Flaky> {
        Arc::new(Flaky {
            fail: AtomicBool::new(fail),
        })
    }

    fn open(dir: &Path, hook: &Arc<Flaky>) -> Arc<JobStore> {
        let cfg = StoreConfig::new()
            .column(ExtColumn::json("info"))
            .hook(hook.clone());
        Arc::new(JobStore::open_configured(dir.join("jobs.db"), cfg).unwrap())
    }

    /// Fails with a generic error, or settles itself with extension values, as the request says.
    struct Handler;

    impl JobHandler for Handler {
        fn run(&self, job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            match job.request["mode"].as_str() {
                Some("boom") => Err(JobError::new("boom", "generic failure")),
                _ => Ok(json!({})),
            }
        }

        fn run_outcome(&self, job: &Job, ctl: &Arc<JobControl>) -> JobResult<HandlerOutcome> {
            if job.request["mode"] == "settles_itself" {
                let t = Transition::to(COMPLETE)
                    .result(json!({"by": "handler"}))
                    .error(None)
                    .set("info", json!({"restored": true}));
                match ctl.settle(&t)? {
                    Settlement::Written(_) | Settlement::Deferred => Ok(HandlerOutcome::Settled),
                }
            } else {
                self.run(job, ctl).map(HandlerOutcome::Done)
            }
        }
    }

    struct Rig {
        dir: tempfile::TempDir,
        hook: Arc<Flaky>,
        store: Arc<JobStore>,
        events: Arc<Mutex<Vec<Event>>>,
        runner: Runner,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let hook = flaky(true);
        let store = open(dir.path(), &hook);
        let events: Arc<Mutex<Vec<Event>>> = Arc::default();
        let seen = events.clone();
        let sink: EventSink = Arc::new(move |ev: &Event| seen.lock().unwrap().push(ev.clone()));
        let runner = Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            Arc::new(Handler),
        )
        .with_sink(sink);
        Rig {
            dir,
            hook,
            store,
            events,
            runner,
        }
    }

    fn submit(store: &JobStore, mode: &str) -> String {
        store
            .submit(&NewJob {
                request_id: None,
                kind: "owner".into(),
                request: json!({"mode": mode}),
            })
            .unwrap()
            .0
            .job_id
    }

    fn cancelled_with_info() -> Transition {
        Transition::to(CANCELLED)
            .error(Some(
                json!({"code": "cancelled", "message": "by the user", "retryable": false}),
            ))
            .set("info", json!({"why": "user", "files": 3}))
    }

    fn journal_files(dir: &Path) -> usize {
        std::fs::read_dir(dir.join("jobs.db.settlements"))
            .map(|rd| rd.flatten().count())
            .unwrap_or(0)
    }

    #[test]
    fn a_later_owner_settle_replaces_the_runner_journalled_outcome() {
        let rig = rig();
        let id = submit(&rig.store, "boom");

        // The runner's generic FAILED is refused by storage and journalled.
        let RunOutcome::Unsettled(job) = rig.runner.run(&id).unwrap() else {
            panic!("expected Unsettled");
        };
        assert_eq!(job.status, FAILED);

        // The owner settles the same job with its more specific outcome.
        let out = rig
            .store
            .settle_terminal(&id, &cancelled_with_info())
            .unwrap();
        assert!(matches!(out, Settlement::Deferred));
        let held = rig.store.pending_settlements();
        assert_eq!(held.len(), 1, "replaced, not added");
        assert_eq!(held[0].status, CANCELLED);
        assert!(
            held[0].claimed && held[0].durable,
            "claim kept, journal rewritten"
        );

        rig.hook.fail.store(false, Ordering::SeqCst);
        assert_eq!(rig.store.flush_pending_settlements().settled, 1);
        let rec = rig.store.record(&id).unwrap();
        assert_eq!(rec.job.status, CANCELLED);
        assert_eq!(rec.job.error.as_ref().unwrap()["code"], "cancelled");
        assert_eq!(rec.ext["info"], json!({"why": "user", "files": 3}));
        // One terminal event, for the status that was stored, delivered once.
        let stages: Vec<String> = rig
            .store
            .events_after(&id, 0)
            .unwrap()
            .into_iter()
            .map(|e| e.stage)
            .collect();
        assert_eq!(stages, vec!["started", "cancelled"]);
        let sunk: Vec<String> = rig
            .events
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.stage.clone())
            .collect();
        assert_eq!(sunk, vec!["started", "cancelled"]);
        assert_eq!(journal_files(rig.dir.path()), 0);
    }

    #[test]
    fn the_replaced_outcome_is_what_a_restart_applies() {
        let rig = rig();
        let id = submit(&rig.store, "boom");
        assert!(matches!(
            rig.runner.run(&id).unwrap(),
            RunOutcome::Unsettled(_)
        ));
        rig.store
            .settle_terminal(&id, &cancelled_with_info())
            .unwrap();
        let Rig {
            dir, store, runner, ..
        } = rig;
        drop(runner);
        drop(store);

        let reopened = open(dir.path(), &flaky(false));
        let rec = reopened.record(&id).unwrap();
        assert_eq!(rec.job.status, CANCELLED);
        assert_eq!(rec.ext["info"], json!({"why": "user", "files": 3}));
    }

    #[test]
    fn an_owner_settle_with_healthy_storage_replaces_and_writes_at_once() {
        let rig = rig();
        let id = submit(&rig.store, "boom");
        assert!(matches!(
            rig.runner.run(&id).unwrap(),
            RunOutcome::Unsettled(_)
        ));
        rig.hook.fail.store(false, Ordering::SeqCst);

        let out = rig
            .store
            .settle_terminal(&id, &cancelled_with_info())
            .unwrap();
        let Settlement::Written(Some(rec)) = out else {
            panic!("expected Written");
        };
        assert_eq!(rec.job.status, CANCELLED);
        assert_eq!(rec.ext["info"], json!({"why": "user", "files": 3}));
        assert!(
            rig.store.pending_settlements().is_empty(),
            "stale write dropped"
        );
        assert_eq!(journal_files(rig.dir.path()), 0);
    }

    #[test]
    fn once_the_terminal_row_is_stored_a_conflicting_settle_is_refused() {
        let rig = rig();
        let id = submit(&rig.store, "boom");
        assert!(matches!(
            rig.runner.run(&id).unwrap(),
            RunOutcome::Unsettled(_)
        ));
        rig.hook.fail.store(false, Ordering::SeqCst);
        rig.store.flush_pending_settlements();
        assert_eq!(rig.store.get(&id).unwrap().status, FAILED);

        // A different status is refused and nothing is merged.
        let e = rig
            .store
            .settle_terminal(&id, &cancelled_with_info())
            .unwrap_err();
        assert_eq!(e.code, "illegal_transition");
        let rec = rig.store.record(&id).unwrap();
        assert_eq!(rec.job.status, FAILED);
        assert!(rec.ext["info"].is_null(), "{:?}", rec.ext);
        // The same status is idempotent.
        let same = Transition::to(FAILED).error(Some(json!({"code": "x", "message": "y"})));
        assert!(matches!(
            rig.store.settle_terminal(&id, &same).unwrap(),
            Settlement::Written(None)
        ));
    }

    #[test]
    fn a_replay_inside_a_run_returns_the_restored_row_with_its_extension_values() {
        let rig = rig();
        let id = submit(&rig.store, "settles_itself");
        assert!(matches!(
            rig.runner.run(&id).unwrap(),
            RunOutcome::Unsettled(_)
        ));
        assert_eq!(rig.store.get(&id).unwrap().status, RUNNING);
        let Rig {
            dir, store, runner, ..
        } = rig;
        drop(runner);
        drop(store);

        // Still refused at open: the journalled write comes back pending, unclaimed.
        let hook = flaky(true);
        let reopened = open(dir.path(), &hook);
        assert_eq!(reopened.get(&id).unwrap().status, RUNNING);
        let runner = Runner::new(
            reopened.clone(),
            JobLocks::new(dir.path().join("locks")),
            Arc::new(Handler),
        );

        // Storage recovers; the run lands the held write and hands back the whole stored row.
        hook.fail.store(false, Ordering::SeqCst);
        let RunOutcome::Restored(rec) = runner.run(&id).unwrap() else {
            panic!("expected Restored");
        };
        assert_eq!(rec.job.status, COMPLETE);
        assert_eq!(rec.job.result, Some(json!({"by": "handler"})));
        assert_eq!(rec.ext["info"], json!({"restored": true}));
        assert_eq!(rec.ext, reopened.record(&id).unwrap().ext);
    }
}

/// A settle-later journal file that cannot be read is not a bad file: it stays in place, is
/// reported, and is read again on an explicit flush. Only content that was read and failed to
/// parse is set aside. A directory at `<job>.json` makes the read fail with an error that is not
/// `NotFound` (`IsADirectory` on Unix, `PermissionDenied` on Windows). Files live in a temporary
/// directory.
#[cfg(all(test, feature = "store"))]
mod restored_settle_unreadable_journal_tests {
    use std::path::{Path, PathBuf};

    use crate::{JobStore, NewJob, StoreConfig, COMPLETE, RUNNING};
    use serde_json::json;

    fn open(dir: &Path) -> JobStore {
        JobStore::open_configured(dir.join("jobs.db"), StoreConfig::new()).unwrap()
    }

    fn journal(dir: &Path) -> PathBuf {
        dir.join("jobs.db.settlements")
    }

    /// A running job, its store closed, and the journal path of its terminal outcome.
    fn running_job(dir: &Path) -> (String, PathBuf) {
        let store = open(dir);
        let (job, _) = store
            .submit(&NewJob {
                request_id: None,
                kind: "settle".into(),
                request: json!({}),
            })
            .unwrap();
        store.begin_run(&job.job_id, true).unwrap().unwrap();
        std::fs::create_dir_all(journal(dir)).unwrap();
        let file = journal(dir).join(format!("{}.json", job.job_id));
        (job.job_id, file)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn an_unreadable_journal_file_stays_pending_and_is_read_again_on_flush() {
        let dir = tempfile::tempdir().unwrap();
        let (id, file) = running_job(dir.path());
        std::fs::create_dir(&file).unwrap();

        let store = open(dir.path());
        assert_eq!(names(&journal(dir.path())), vec![format!("{id}.json")]);
        assert!(file.is_dir(), "not renamed to .json.bad");
        assert_eq!(store.get(&id).unwrap().status, RUNNING);
        let held = store.pending_settlements();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].job_id, id);
        assert!(held[0].status.is_empty() && held[0].durable && !held[0].claimed);
        assert!(held[0].last_error.contains("could not be read"));
        assert!(!store.shutdown_detailed().is_clean());

        // Still unreadable (the shutdown report above already flushed once): still listed, still
        // in place, one more failed attempt.
        let before = store.pending_settlements()[0].attempts;
        let report = store.flush_pending_settlements();
        assert_eq!((report.settled, report.pending), (0, 0));
        assert!(file.is_dir());
        assert_eq!(store.pending_settlements()[0].attempts, before + 1);

        // Readable now: the recorded outcome is held and written.
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(
            &file,
            json!({"version": 1, "job_id": id, "to": COMPLETE, "result": {"n": 1}}).to_string(),
        )
        .unwrap();
        let report = store.flush_pending_settlements();
        assert_eq!(report.settled, 1);
        assert!(store.pending_settlements().is_empty());
        assert_eq!(store.get(&id).unwrap().status, COMPLETE);
        assert!(names(&journal(dir.path())).is_empty());
    }

    #[test]
    fn an_unreadable_journal_file_that_vanishes_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let (_, file) = running_job(dir.path());
        std::fs::create_dir(&file).unwrap();
        let store = open(dir.path());
        assert_eq!(store.pending_settlements().len(), 1);
        std::fs::remove_dir(&file).unwrap();
        store.flush_pending_settlements();
        assert!(store.pending_settlements().is_empty());
    }

    struct Count(std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl crate::JobHandler for Count {
        fn run(
            &self,
            _job: &crate::Job,
            _ctl: &crate::JobControl,
        ) -> crate::JobResult<serde_json::Value> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(json!({}))
        }
    }

    #[test]
    fn a_job_whose_journal_file_cannot_be_read_is_not_run_again() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let (id, file) = running_job(dir.path());
        std::fs::create_dir(&file).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let runner = crate::Runner::new(
            Arc::new(open(dir.path())),
            crate::JobLocks::new(dir.path().join("locks")),
            Arc::new(Count(calls.clone())),
        );
        assert!(runner.recoverable_ids().unwrap().is_empty());
        assert!(matches!(
            runner.run(&id).unwrap(),
            crate::RunOutcome::Paused(j) if j.status == RUNNING
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // Resolved (the file is gone): the job is runnable again.
        std::fs::remove_dir(&file).unwrap();
        assert!(matches!(
            runner.run(&id).unwrap(),
            crate::RunOutcome::Finished(j) if j.status == COMPLETE
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn recovery_reads_an_unreadable_journal_file_again() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;

        let runner = |dir: &Path| {
            crate::Runner::new(
                Arc::new(open(dir)),
                crate::JobLocks::new(dir.join("locks")),
                Arc::new(Count(Arc::new(AtomicUsize::new(0)))),
            )
        };

        // Readable now: recovery applies the recorded outcome, without a reopen.
        let dir = tempfile::tempdir().unwrap();
        let (id, file) = running_job(dir.path());
        std::fs::create_dir(&file).unwrap();
        let r = runner(dir.path());
        assert!(r.recoverable_ids().unwrap().is_empty());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(
            &file,
            json!({"version": 1, "job_id": id, "to": COMPLETE, "result": {"n": 1}}).to_string(),
        )
        .unwrap();
        assert!(r.recoverable_ids().unwrap().is_empty());
        assert_eq!(r.store().get(&id).unwrap().status, COMPLETE);
        assert!(r.pending_settlements().is_empty());

        // Gone: recovery lists the job again.
        let dir = tempfile::tempdir().unwrap();
        let (id, file) = running_job(dir.path());
        std::fs::create_dir(&file).unwrap();
        let r = runner(dir.path());
        assert!(r.recoverable_ids().unwrap().is_empty());
        std::fs::remove_dir(&file).unwrap();
        assert_eq!(r.recoverable_ids().unwrap(), vec![id]);

        // Two files, both readable now: one scan settles both jobs and lists neither.
        let dir = tempfile::tempdir().unwrap();
        let (first, first_file) = running_job(dir.path());
        let (second, second_file) = running_job(dir.path());
        std::fs::create_dir(&first_file).unwrap();
        std::fs::create_dir(&second_file).unwrap();
        let r = runner(dir.path());
        assert!(r.recoverable_ids().unwrap().is_empty());
        for (id, file) in [(&first, &first_file), (&second, &second_file)] {
            std::fs::remove_dir(file).unwrap();
            std::fs::write(
                file,
                json!({"version": 1, "job_id": id, "to": COMPLETE, "result": {"n": 1}}).to_string(),
            )
            .unwrap();
        }
        assert!(r.recoverable_ids().unwrap().is_empty());
        assert_eq!(r.store().get(&first).unwrap().status, COMPLETE);
        assert_eq!(r.store().get(&second).unwrap().status, COMPLETE);
    }

    #[test]
    fn content_that_was_read_and_does_not_parse_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let (id, file) = running_job(dir.path());
        std::fs::write(&file, b"not json").unwrap();
        let store = open(dir.path());
        assert!(store.pending_settlements().is_empty());
        assert_eq!(names(&journal(dir.path())), vec![format!("{id}.json.bad")]);
        assert_eq!(store.get(&id).unwrap().status, RUNNING);
    }
}
