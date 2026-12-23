use std::collections::{HashMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_fs::{FileLock, FsError, LockOptions};
use serde_json::{json, Value};

use crate::config::Ext;
use crate::error::{JobError, JobResult, HOST_HANDOFF};
use crate::lock_queue::{self, Joined, TicketSlot};
use crate::sched::{Gate, Priority};
use crate::store::{
    is_storage_error, projected, Artifact, CancelToken, ClaimScope, Event, FlushReport, Job,
    JobRecord, JobStore, LifecycleEvent, Recovery, Settle, SettleRequest, Settlement,
    SettlementShutdown, Submission, Transition, UnsettledJob, CANCELLED, COMPLETE, FAILED,
};

/// Attempts allowed before a job is failed with `max_attempts`.
pub const DEFAULT_MAX_ATTEMPTS: i64 = 3;

/// Who counts attempts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AttemptPolicy {
    /// Every run counts one attempt (0.1 behaviour); `max_attempts` bounds runs.
    #[default]
    PerRun,
    /// Runs are free (polling, resuming); the handler counts attempts through
    /// [`JobControl::begin_submission`], bounded by `max_attempts`.
    ByHandler,
}

/// Receives every stored progress event (e.g. stderr NDJSON or a stdio event frame).
pub type EventSink = Arc<dyn Fn(&Event) + Send + Sync>;

/// Exclusive per-job lock; released on drop or process death.
///
/// Backed by `rightkit_fs::FileLock`: a POSIX record lock on unix (process-owned, so a
/// child forked by another thread cannot keep it alive) and `LockFileEx` elsewhere, with an
/// in-process registry so a process never holds two descriptors on one lock file.
pub struct JobLock {
    _lock: FileLock,
}

impl JobLock {
    /// Release the lock and delete its `<id>.lock` file. The runner calls this once the job's
    /// terminal state is stored, so finished jobs leave no lock files behind. Only for a job
    /// that will not run again: a runner that opened the old file just before it was removed
    /// could lock a file nobody else sees (see [`JobLocks::sweep`]). Removal is best effort; a
    /// file that cannot be removed is left for [`JobLocks::sweep`].
    pub(crate) fn release_removing(self) {
        let path = self._lock.path().to_path_buf();
        // Unix: unlink while the lock is still held, so no other process locks the old file
        // between the release and the removal. Elsewhere an open lock file cannot be removed:
        // release first, and a file another process has opened simply stays.
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&path);
            drop(self);
        }
        #[cfg(not(unix))]
        {
            drop(self);
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub(crate) fn lock_error(error: FsError) -> JobError {
    match error {
        FsError::Io { path, source } => JobError::from(std::io::Error::new(
            source.kind(),
            format!("{}: {source}", path.display()),
        )),
        other => JobError::from(std::io::Error::other(other.to_string())),
    }
}

/// How a wait for a job lock ended ([`JobLocks::acquire_cancellable`]).
#[non_exhaustive]
pub enum LockWait {
    Acquired(JobLock),
    TimedOut,
    Cancelled,
}

/// How far [`JobLocks`] waiters are served in arrival order ([`JobLocks::with_fifo_scope`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum FifoScope {
    /// Waiters in this process (clones of one `JobLocks`) are served in arrival order; another
    /// process, or a `JobLocks` built separately, competes for the file lock unordered. The
    /// default.
    #[default]
    Process,
    /// Waiters are served in arrival order across processes and across separate `JobLocks`
    /// values on the same directory, through ticket files under `<dir>/<job id>.queue/`. Every
    /// process that waits on the same lock directory must use this scope: a waiter built with
    /// [`FifoScope::Process`], and [`JobLocks::try_lock`], join no line and can take the lock out
    /// of turn.
    CrossProcess,
}

const LOCK_WAIT_SLICE: Duration = Duration::from_millis(100);
const LOCK_QUEUE_PAUSE: Duration = Duration::from_millis(10);
/// Each poll of a cross-process line reads its directory, so a waiter behind the head polls less.
const LOCK_TICKET_PAUSE: Duration = Duration::from_millis(25);

/// One waiter's place in the same-process FIFO for one job id; leaving on drop.
struct WaitSlot {
    waiters: Arc<Mutex<HashMap<String, VecDeque<u64>>>>,
    job_id: String,
    ticket: u64,
}

impl WaitSlot {
    fn join(
        waiters: &Arc<Mutex<HashMap<String, VecDeque<u64>>>>,
        job_id: &str,
        ticket: u64,
    ) -> Self {
        waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(job_id.to_string())
            .or_default()
            .push_back(ticket);
        Self {
            waiters: Arc::clone(waiters),
            job_id: job_id.to_string(),
            ticket,
        }
    }
    fn is_head(&self) -> bool {
        self.waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&self.job_id)
            .and_then(|q| q.front())
            == Some(&self.ticket)
    }
}

impl Drop for WaitSlot {
    fn drop(&mut self) {
        let mut map = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(q) = map.get_mut(&self.job_id) {
            q.retain(|t| *t != self.ticket);
            if q.is_empty() {
                map.remove(&self.job_id);
            }
        }
    }
}

/// A waiter's place in the line its [`FifoScope`] selects.
enum Turn {
    Process(WaitSlot),
    Ticket(TicketSlot),
}

impl Turn {
    fn is_head(&self) -> JobResult<bool> {
        match self {
            Self::Process(slot) => Ok(slot.is_head()),
            Self::Ticket(slot) => slot.is_head(),
        }
    }
}

/// Directory of per-job lock files. A non-terminal job whose lock is free has
/// no live runner, so it is recoverable.
#[derive(Clone)]
pub struct JobLocks {
    dir: PathBuf,
    waiters: Arc<Mutex<HashMap<String, VecDeque<u64>>>>,
    next_ticket: Arc<AtomicU64>,
    scope: FifoScope,
}

impl JobLocks {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            waiters: Arc::default(),
            next_ticket: Arc::new(AtomicU64::new(1)),
            scope: FifoScope::Process,
        }
    }

    /// Sets how far waiters are served in arrival order (default [`FifoScope::Process`]).
    /// Clones made afterwards keep the scope.
    pub fn with_fifo_scope(mut self, scope: FifoScope) -> Self {
        self.scope = scope;
        self
    }

    /// The arrival-order scope of [`JobLocks::acquire`] and [`JobLocks::acquire_cancellable`].
    pub fn fifo_scope(&self) -> FifoScope {
        self.scope
    }

    /// `<dir>/<job_id>.queue`: where [`FifoScope::CrossProcess`] waiters keep their tickets.
    fn queue_dir(&self, job_id: &str) -> PathBuf {
        self.dir.join(format!("{job_id}.queue"))
    }

    /// Lock-file directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Path of `job_id`'s lock file (`<dir>/<job_id>.lock`); may not exist yet.
    pub fn lock_path(&self, job_id: &str) -> JobResult<PathBuf> {
        self.path(job_id)
    }

    fn path(&self, job_id: &str) -> JobResult<PathBuf> {
        if job_id.is_empty() || job_id.contains(['/', '\\', '.']) {
            return Err(JobError::bad_input("bad job_id"));
        }
        Ok(self.dir.join(format!("{job_id}.lock")))
    }

    /// Waits up to `timeout` for `job_id`'s lock: `Ok(Some)` held, `Ok(None)` timed out.
    /// Same-process waiters (clones share the queue) are served in arrival order; with
    /// [`FifoScope::CrossProcess`] (see [`JobLocks::with_fifo_scope`]) so are waiters in other
    /// processes. Exclusion itself is the file lock's. `try_lock` bypasses the queue.
    pub fn acquire(&self, job_id: &str, timeout: Duration) -> JobResult<Option<JobLock>> {
        Ok(match self.acquire_cancellable(job_id, timeout, || false)? {
            LockWait::Acquired(lock) => Some(lock),
            _ => None,
        })
    }

    /// As [`JobLocks::acquire`]; `cancel` is checked before each attempt & about every
    /// 100 ms. A timed-out/cancelled/errored waiter leaves the FIFO at once, so a later
    /// waiter takes its place. Only the queue head attempts the file lock.
    pub fn acquire_cancellable(
        &self,
        job_id: &str,
        timeout: Duration,
        cancel: impl Fn() -> bool,
    ) -> JobResult<LockWait> {
        let path = self.path(job_id)?;
        std::fs::create_dir_all(&self.dir)?;
        let deadline = Instant::now().checked_add(timeout);
        // One line only: mixing the in-process and the ticket order could leave two waiters each
        // waiting on the other.
        let turn = match self.scope {
            FifoScope::Process => {
                let ticket = self.next_ticket.fetch_add(1, Ordering::Relaxed);
                Turn::Process(WaitSlot::join(&self.waiters, job_id, ticket))
            }
            FifoScope::CrossProcess => {
                match TicketSlot::join(&self.queue_dir(job_id), deadline, &cancel)? {
                    Joined::Slot(slot) => Turn::Ticket(slot),
                    Joined::Cancelled => return Ok(LockWait::Cancelled),
                    Joined::TimedOut => return Ok(LockWait::TimedOut),
                }
            }
        };
        let pause = match self.scope {
            FifoScope::Process => LOCK_QUEUE_PAUSE,
            FifoScope::CrossProcess => LOCK_TICKET_PAUSE,
        };
        loop {
            if cancel() {
                return Ok(LockWait::Cancelled);
            }
            let remaining = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            if turn.is_head()? {
                let slice = remaining.map_or(LOCK_WAIT_SLICE, |r| r.min(LOCK_WAIT_SLICE));
                match FileLock::acquire(&path, &LockOptions::wait(slice)) {
                    Ok(lock) => return Ok(LockWait::Acquired(JobLock { _lock: lock })),
                    Err(FsError::Locked { .. } | FsError::LockTimeout { .. }) => {}
                    Err(error) => return Err(lock_error(error)),
                }
            } else {
                std::thread::sleep(remaining.map_or(pause, |r| r.min(pause)));
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Ok(LockWait::TimedOut);
            }
        }
    }

    /// `Ok(None)` when another holder has the lock, in this process or another.
    pub fn try_lock(&self, job_id: &str) -> JobResult<Option<JobLock>> {
        let path = self.path(job_id)?;
        std::fs::create_dir_all(&self.dir)?;
        match FileLock::try_acquire(&path) {
            Ok(lock) => Ok(Some(JobLock { _lock: lock })),
            Err(FsError::Locked { .. }) => Ok(None),
            Err(error) => Err(lock_error(error)),
        }
    }

    /// Delete the lock file of `job_id` if nobody holds it. `Ok(true)` when a file was removed,
    /// `Ok(false)` when there was none or it is held. Call it only for a job that is finished or
    /// gone: a runner that locks the file while it is being removed could end up holding a lock
    /// on a file nobody else sees.
    pub fn remove(&self, job_id: &str) -> JobResult<bool> {
        let path = self.path(job_id)?;
        // The ticket directory of a cross-process line, when no waiter is left in it.
        lock_queue::discard(&self.queue_dir(job_id));
        if !path.exists() {
            return Ok(false);
        }
        Ok(match self.try_lock(job_id)? {
            Some(lock) => {
                lock.release_removing();
                // A record of a dead owner that an earlier crash left beside the lock file.
                let mut owner = path.as_os_str().to_os_string();
                owner.push(".owner");
                let _ = std::fs::remove_file(PathBuf::from(owner));
                !path.exists()
            }
            None => false,
        })
    }

    /// Remove every unheld `<id>.lock` file in the directory whose job id `keep` rejects (return
    /// `true` for a job that may still run). Held locks are never touched. Returns the job ids
    /// whose files were removed, sorted. Files that are not `<id>.lock` are ignored. This is the
    /// sweep an app runs at startup for locks left by crashed runs and by jobs that ended before
    /// 0.3.2. See [`JobLocks::remove`] for when it is safe.
    pub fn sweep(&self, keep: impl Fn(&str) -> bool) -> JobResult<Vec<String>> {
        let mut removed = Vec::new();
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            return Ok(removed);
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".queue") {
                // An emptied cross-process line of a job `keep` rejects; not reported as a lock.
                if !id.is_empty() && !keep(id) && self.path(id).is_ok() {
                    lock_queue::discard(&entry.path());
                }
                continue;
            }
            let Some(id) = name.strip_suffix(".lock") else {
                continue;
            };
            if id.is_empty() || keep(id) {
                continue;
            }
            // A name `path` would refuse (a dot in the id) is not ours.
            if self.path(id).is_err() {
                continue;
            }
            if self.remove(id)? {
                removed.push(id.to_string());
            }
        }
        removed.sort();
        Ok(removed)
    }
}

/// How a handler attempt ended, when the handler (not the runner) owns the job's outcome.
/// Returned by [`JobHandler::run_outcome`]; an error is returned as `Err` exactly as from
/// [`JobHandler::run`] (a `retryable` error pauses the job, any other fails it).
///
/// Use `Settled` or `Pending` when the handler has itself written the job's terminal state or
/// handed the job to something that will (a provider callback, a held status). The runner then
/// writes nothing for the job: no `FAILED` and no `COMPLETE`. That is how a handler that
/// settles its own jobs avoids a second, conflicting write after it returns.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum HandlerOutcome {
    /// The attempt produced this result and the runner completes the job with it: what
    /// `Ok(value)` from [`JobHandler::run`] has always meant.
    Done(Value),
    /// The handler already wrote the job's terminal state (through [`JobControl::transition`],
    /// [`JobControl::settle`] or the store). The runner writes nothing, checks that the row
    /// really is terminal, releases its claim (the per-job lock) and emits the usual lifecycle
    /// event for that terminal status with the reason "settled by handler". A row that is not
    /// terminal is a handler bug: the job is failed with [`crate::HANDLER_UNSETTLED`] rather
    /// than left running with no owner. A row in a held status counts as `Pending`. If the
    /// handler's own terminal write was deferred by a storage error ([`Settlement::Deferred`]),
    /// the runner takes over the claim and returns [`RunOutcome::Unsettled`].
    Settled,
    /// The outcome is pending with something that will settle the job later: the string says
    /// what, for the event log. The runner writes nothing, releases its claim and emits the
    /// usual `paused` lifecycle event with the reason "pending: ...". The job keeps whatever
    /// status the handler left it in, and the call returns [`RunOutcome::Paused`]. A job in a
    /// held status ([`crate::StatusModel::hold`]) waits for [`JobStore::resolve`] and is never
    /// run again meanwhile. A job that is not held stays recoverable (the next
    /// `resume_recoverable` runs the handler again, which is how a polling handler resumes), so
    /// a `Recovery::Never` job that is not held cannot be `Pending`: it is failed with
    /// [`crate::HANDLER_UNSETTLED`] because recovery would otherwise fail it as `interrupted`.
    Pending(String),
}

/// Reason on the lifecycle event the runner emits for [`HandlerOutcome::Settled`].
const SETTLED_BY_HANDLER: &str = "settled by handler";

/// What recovery does with a job whose handler finished but whose terminal write storage has
/// not taken (see [`Runner::pending_settlements`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum UnsettledRecovery {
    /// Never run a handler again for a job that reported its outcome: `resume_recoverable`,
    /// `recoverable_ids` and `run` skip it (`run` returns [`RunOutcome::Unsettled`]) until the
    /// held write lands, which `flush_pending_settlements` and the next successful store write
    /// retry. The default.
    #[default]
    Settle,
    /// Discard a held write that came from the journal of an earlier run and treat the job as
    /// unfinished: recovery runs the handler again (a `Recovery::Never` job is failed as
    /// `interrupted`). Choose it only for idempotent handlers.
    Rerun,
}

/// What a job does. The only product-specific part of an engine.
pub trait JobHandler: Send + Sync {
    /// Run one attempt. Return the result value; report progress and register
    /// artifacts through `ctl`; poll `ctl.is_cancelled()` between steps.
    /// A `retryable` error pauses the job (still recoverable); any other error fails it.
    fn run(&self, job: &Job, ctl: &JobControl) -> JobResult<Value>;

    /// What [`Runner`] calls first: the same attempt with the shared control handle, for handlers
    /// that hand the control to another thread. The default calls [`JobHandler::run`], so
    /// existing handlers are unchanged.
    fn run_shared(&self, job: &Job, ctl: &Arc<JobControl>) -> JobResult<Value> {
        self.run(job, ctl)
    }

    /// What [`Runner`] actually calls: an attempt that may end with a [`HandlerOutcome`].
    /// The default is [`JobHandler::run_shared`] with `Ok(value)` read as
    /// [`HandlerOutcome::Done`], so a handler that implements only `run` behaves exactly as
    /// before. Override it when the handler settles its own jobs; `run` must still be
    /// implemented (return the same result or an error, it is not called by the runner then).
    fn run_outcome(&self, job: &Job, ctl: &Arc<JobControl>) -> JobResult<HandlerOutcome> {
        self.run_shared(job, ctl).map(HandlerOutcome::Done)
    }
}

/// Handler-facing view of one running job.
pub struct JobControl {
    store: Arc<JobStore>,
    job_id: String,
    sink: Option<EventSink>,
    gate: Arc<Gate>,
    priority: Priority,
    max_attempts: i64,
    cancel: CancelToken,
    /// Attempt generation this control writes under (see [`JobStore::fence`]).
    /// Every write is rejected with `stale_attempt` once a newer one exists.
    generation: i64,
    /// Set by the stall watchdog: this attempt was abandoned and must stop.
    abandoned: AtomicBool,
    started: Instant,
    /// Milliseconds since `started` at the last sign of life.
    beat_ms: AtomicU64,
}

impl JobControl {
    pub fn job_id(&self) -> &str {
        &self.job_id
    }
    pub fn priority(&self) -> Priority {
        self.priority
    }
    pub fn store(&self) -> &Arc<JobStore> {
        &self.store
    }
    pub fn max_attempts(&self) -> i64 {
        self.max_attempts
    }
    /// The attempt generation this control writes under.
    pub fn generation(&self) -> i64 {
        self.generation
    }
    /// Current job row with extension columns.
    pub fn record(&self) -> JobResult<JobRecord> {
        self.store.record(&self.job_id)
    }
    pub fn ext(&self) -> JobResult<Ext> {
        self.store.ext(&self.job_id)
    }
    pub fn set_ext(&self, ext: &Ext) -> JobResult<JobRecord> {
        self.store
            .set_ext_fenced(&self.job_id, self.generation, ext)
    }
    /// Validated status move (see [`JobStore::transition`]). Fenced: a stale
    /// attempt gets `stale_attempt` and writes nothing.
    pub fn transition(&self, t: &Transition) -> JobResult<Option<JobRecord>> {
        self.store
            .transition_fenced(&self.job_id, self.generation, t)
    }
    /// See [`JobStore::begin_submission`]; bounded by the runner's `max_attempts`.
    /// `Ok(None)` when the job went terminal.
    pub fn begin_submission(&self) -> JobResult<Option<Submission>> {
        self.heartbeat();
        self.store
            .begin_submission_fenced(&self.job_id, self.generation, self.max_attempts)
    }
    pub fn accept_submission(
        &self,
        external_id: &str,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.heartbeat();
        self.store
            .accept_submission_fenced(&self.job_id, self.generation, external_id, to)
    }
    pub fn fail_submission(&self, e: &JobError, to: Option<&str>) -> JobResult<Option<JobRecord>> {
        self.heartbeat();
        self.store
            .fail_submission_fenced(&self.job_id, self.generation, e, to)
    }
    /// Store and publish a progress event. Best-effort: never fails the job.
    /// Counts as a sign of life for the stall watchdog. Written under the store's
    /// [`crate::ProgressPolicy`]: with coalescing, a tick inside the interval is held back and
    /// reaches neither the database nor the sink until it is flushed (see
    /// [`JobStore::progress_fenced`]); with the default policy every tick is written at once.
    pub fn progress(&self, stage: &str, progress: Option<f64>, message: Option<&str>) {
        self.heartbeat();
        if let Ok(Some(ev)) =
            self.store
                .progress_fenced(&self.job_id, self.generation, stage, progress, message)
        {
            if let Some(s) = &self.sink {
                s(&ev);
            }
        }
    }
    /// Write this attempt's terminal state (`complete`, `failed` or `cancelled`) itself. If the
    /// database refuses it on storage (`db` or `io`) the write is not lost: it is kept in
    /// memory and in the journal, and `Settlement::Deferred` is returned. Return
    /// [`HandlerOutcome::Settled`] then: the runner takes over the job's claim so it is not
    /// started again, retries the write when the store next completes one (or on
    /// [`JobStore::flush_pending_settlements`]) and returns [`RunOutcome::Unsettled`]. Fenced: a
    /// stale attempt gets `stale_attempt` and writes nothing. No lifecycle event is written; the
    /// handler owns the event stream, or the runner's own event follows the settled outcome.
    /// This is an explicit owner settle: it replaces a write already held for the job (extension
    /// values included) while the row is non-terminal, and once the terminal row is stored a
    /// different status is refused with `illegal_transition` (see [`JobStore::settle_terminal`]).
    pub fn settle(&self, t: &Transition) -> JobResult<Settlement> {
        self.heartbeat();
        if self.abandoned.load(Ordering::SeqCst) {
            return Err(JobError::stalled(self.idle().as_secs_f64()));
        }
        self.store
            .settle_terminal_fenced(&self.job_id, self.generation, t)
    }
    /// Hand a stored event to the sink.
    fn publish(&self, ev: &Event) {
        if let Some(s) = &self.sink {
            s(ev);
        }
    }
    /// A terminal lifecycle event of `job`, a row this run already holds. If the row has since
    /// gone (removed after its terminal write) the event is built from `job` instead of being
    /// dropped: it reaches the sink with `seq` 0, as it is stored nowhere.
    fn lifecycle_terminal(
        &self,
        job: &Job,
        stage: &str,
        progress: Option<f64>,
        message: Option<&str>,
    ) {
        self.heartbeat();
        match self
            .store
            .add_event_fenced(&self.job_id, self.generation, stage, progress, message)
        {
            Ok(ev) => self.publish(&ev),
            Err(e) if e.code == "job_not_found" => self.publish(&Event {
                seq: 0,
                job_id: self.job_id.clone(),
                at: self.store.config().now(),
                status: job.status.clone(),
                stage: stage.into(),
                attempt: job.attempts,
                progress,
                message: message.map(Into::into),
            }),
            Err(_) => {}
        }
    }
    /// A lifecycle event (`started`, `complete`, `preempted`, ...): always written at once and
    /// fully durable, whatever the progress policy.
    fn lifecycle(&self, stage: &str, progress: Option<f64>, message: Option<&str>) {
        self.heartbeat();
        if let Ok(ev) =
            self.store
                .add_event_fenced(&self.job_id, self.generation, stage, progress, message)
        {
            if let Some(s) = &self.sink {
                s(&ev);
            }
        }
    }
    /// Tell the stall watchdog the handler is alive in the middle of a long step.
    pub fn heartbeat(&self) {
        self.beat_ms
            .store(self.started.elapsed().as_millis() as u64, Ordering::SeqCst);
    }
    fn idle(&self) -> Duration {
        self.started
            .elapsed()
            .saturating_sub(Duration::from_millis(self.beat_ms.load(Ordering::SeqCst)))
    }
    /// The in-memory cancel flag: one atomic load, set at once by a cancel in this process
    /// ([`JobStore::cancel`], a single-flight supersede). It does not see a cancel made by
    /// another process; [`JobControl::is_cancelled`] and [`JobControl::step_boundary`] read the
    /// database for that and set the flag when they find the job cancelled. The database status
    /// is the source of truth; the token is its fast path.
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }
    /// True when the job is cancelled. Checks the in-memory flag first, then the database
    /// (cross-process cancel); a cancel found there sets the flag.
    pub fn is_cancelled(&self) -> bool {
        if self.cancel.is_cancelled() {
            return true;
        }
        let cancelled = self.store.is_cancelled(&self.job_id).unwrap_or(false);
        if cancelled {
            self.cancel.set();
        }
        cancelled
    }
    /// Why the handler must stop now, if it must: cancelled, abandoned after a
    /// stall, or the host is handing off. Cheap enough to poll inside a step.
    pub fn abort_reason(&self) -> Option<JobError> {
        if self.abandoned.load(Ordering::SeqCst) {
            return Some(JobError::stalled(self.idle().as_secs_f64()));
        }
        if self.is_cancelled() {
            return Some(JobError::cancelled());
        }
        if self.gate.handoff_requested() {
            return Some(JobError::handoff());
        }
        None
    }
    /// Call between steps (e.g. once per audio window). Returns `Err` when the
    /// job was cancelled, abandoned, or the host is handing off (return it from
    /// the handler as-is). Batch jobs block here, emitting `preempted` and
    /// `resumed` events, while interactive work is active; interactive jobs
    /// never wait.
    pub fn step_boundary(&self) -> JobResult<()> {
        self.heartbeat();
        if let Some(e) = self.abort_reason() {
            return Err(e);
        }
        if self.priority == Priority::Batch && self.gate.interactive_active() > 0 {
            self.lifecycle("preempted", None, Some("paused for interactive work"));
            while self.gate.interactive_active() > 0 {
                self.gate.wait_idle(Duration::from_millis(50));
                self.heartbeat();
                if let Some(e) = self.abort_reason() {
                    return Err(e);
                }
            }
            self.lifecycle("resumed", None, None);
        }
        Ok(())
    }
    /// Artifacts recorded by earlier attempts whose file still matches its
    /// recorded size and sha256, so a resumed attempt can skip finished stages.
    pub fn verified_artifacts(&self) -> JobResult<Vec<Artifact>> {
        let mut ok = Vec::new();
        for a in self.store.artifacts(&self.job_id)? {
            if self.store.verify_artifact(&a)? {
                ok.push(a);
            }
        }
        Ok(ok)
    }
    pub fn add_artifact(&self, path: &Path, mime: &str) -> JobResult<Artifact> {
        if self.abandoned.load(Ordering::SeqCst) {
            return Err(JobError::stalled(self.idle().as_secs_f64()));
        }
        self.store
            .add_artifact_fenced(&self.job_id, self.generation, path, mime)
    }
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum RunOutcome {
    /// Reached a terminal state (complete, failed, or cancelled).
    Finished(Job),
    /// Another runner holds the job.
    LockedElsewhere(String),
    /// A retryable error paused the job; it stays recoverable. Also the result for a job that is
    /// held, and for a handler that reported [`HandlerOutcome::Pending`].
    Paused(Job),
    /// The job's outcome is final but storage refused its terminal write: it is held in memory
    /// and in the journal, with the job's claim, and retried (see
    /// [`JobStore::flush_pending_settlements`]). The `Job` is the row as it will read once the
    /// write lands; the stored row is still non-terminal until then. Before settle-later this case was
    /// an `Err` and the job stayed `running` and recoverable; opt out with
    /// [`Runner::with_settle_later`]`(false)`.
    Unsettled(Job),
    /// A terminal write held from an earlier run (the journal) landed while this call started,
    /// so the handler was not run. The record is the stored row: the job plus every extension
    /// value, including those the held write restored. Use it instead of any state read earlier.
    Restored(JobRecord),
}

impl RunOutcome {
    pub fn job(&self) -> Option<&Job> {
        match self {
            RunOutcome::Finished(j) | RunOutcome::Paused(j) | RunOutcome::Unsettled(j) => Some(j),
            RunOutcome::Restored(r) => Some(&r.job),
            RunOutcome::LockedElsewhere(_) => None,
        }
    }
    pub fn to_value(&self) -> Value {
        match self {
            RunOutcome::Finished(j) => j.to_value(),
            RunOutcome::LockedElsewhere(id) => json!({"job_id": id, "status": "locked_elsewhere"}),
            RunOutcome::Paused(j) => {
                let mut v = j.to_value();
                v["recoverable"] = json!(true);
                v
            }
            RunOutcome::Unsettled(j) => {
                let mut v = j.to_value();
                v["unsettled"] = json!(true);
                v
            }
            RunOutcome::Restored(r) => r.to_value(),
        }
    }
}

pub struct Runner {
    store: Arc<JobStore>,
    locks: JobLocks,
    handler: Arc<dyn JobHandler>,
    sink: Option<EventSink>,
    max_attempts: i64,
    gate: Arc<Gate>,
    stall_timeout: Option<Duration>,
    attempts: AttemptPolicy,
    implicit_events: bool,
    settle_later: bool,
    unsettled: UnsettledRecovery,
}

impl Runner {
    pub fn new(store: Arc<JobStore>, locks: JobLocks, handler: Arc<dyn JobHandler>) -> Self {
        Self {
            store,
            locks,
            handler,
            sink: None,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            gate: Gate::new(),
            stall_timeout: None,
            attempts: AttemptPolicy::PerRun,
            implicit_events: true,
            settle_later: true,
            unsettled: UnsettledRecovery::Settle,
        }
    }
    pub fn with_sink(mut self, sink: EventSink) -> Self {
        self.sink = Some(sink);
        self
    }
    pub fn with_max_attempts(mut self, n: i64) -> Self {
        self.max_attempts = n.max(1);
        self
    }
    /// Share a [`Gate`] with the service handler so interactive work, batch work
    /// and host handoff coordinate.
    pub fn with_gate(mut self, gate: Arc<Gate>) -> Self {
        self.gate = gate;
        self
    }
    /// Pause a run that shows no sign of life (no `progress`, `step_boundary` or
    /// `heartbeat`) for `d`. There is deliberately no total-duration limit: a
    /// long file that keeps making progress is never cut off.
    pub fn with_stall_timeout(mut self, d: Duration) -> Self {
        self.stall_timeout = Some(d);
        self
    }
    pub fn with_attempt_policy(mut self, p: AttemptPolicy) -> Self {
        self.attempts = p;
        self
    }
    /// Whether the runner itself emits `started`, `complete`, `paused`,
    /// `failed` and `cancelled` events (default `true`). With `false` the
    /// handler owns the event stream (via [`JobControl::progress`]); status
    /// changes, attempts, locks and outcomes are unchanged.
    pub fn with_implicit_events(mut self, on: bool) -> Self {
        self.implicit_events = on;
        self
    }
    pub fn implicit_events(&self) -> bool {
        self.implicit_events
    }
    /// Whether a terminal write that storage refuses (`db` or `io`) is held and retried instead
    /// of lost (default `true`). The run then returns [`RunOutcome::Unsettled`], the job's lock
    /// stays held, and the write lands on [`Runner::flush_pending_settlements`] or the store's
    /// next successful write; a restart applies it from the journal. With `false` the write's
    /// error is returned and the job stays `running` and recoverable, as before.
    pub fn with_settle_later(mut self, on: bool) -> Self {
        self.settle_later = on;
        self
    }
    pub fn settle_later(&self) -> bool {
        self.settle_later
    }
    /// What recovery does with a job whose terminal write is held (default
    /// [`UnsettledRecovery::Settle`]: never run its handler again).
    pub fn with_unsettled_recovery(mut self, p: UnsettledRecovery) -> Self {
        self.unsettled = p;
        self
    }
    pub fn unsettled_recovery(&self) -> UnsettledRecovery {
        self.unsettled
    }
    /// [`JobStore::flush_pending_settlements`] on this runner's store.
    pub fn flush_pending_settlements(&self) -> FlushReport {
        self.store.flush_pending_settlements()
    }
    /// Jobs that finished but whose terminal state is not stored ([`JobStore::pending_settlements`]).
    pub fn pending_settlements(&self) -> Vec<UnsettledJob> {
        self.store.pending_settlements()
    }
    /// [`JobStore::shutdown_detailed`]: one last flush, then the jobs that could not be stored.
    /// Call it after the last run ends, before the process exits.
    pub fn shutdown_detailed(&self) -> SettlementShutdown {
        self.store.shutdown_detailed()
    }
    fn implicit(&self, ctl: &JobControl, stage: &str, progress: Option<f64>, msg: Option<&str>) {
        if self.implicit_events {
            ctl.lifecycle(stage, progress, msg);
        }
    }
    pub fn attempt_policy(&self) -> AttemptPolicy {
        self.attempts
    }
    pub fn max_attempts(&self) -> i64 {
        self.max_attempts
    }
    pub fn gate(&self) -> &Arc<Gate> {
        &self.gate
    }
    pub fn store(&self) -> &Arc<JobStore> {
        &self.store
    }
    pub fn locks(&self) -> &JobLocks {
        &self.locks
    }

    fn control(
        &self,
        job_id: &str,
        sink: Option<EventSink>,
        priority: Priority,
        generation: i64,
    ) -> JobControl {
        let cancel = self.store.cancel_token(job_id);
        JobControl {
            cancel,
            store: self.store.clone(),
            job_id: job_id.into(),
            sink,
            gate: self.gate.clone(),
            priority,
            max_attempts: self.max_attempts,
            generation,
            abandoned: AtomicBool::new(false),
            started: Instant::now(),
            beat_ms: AtomicU64::new(0),
        }
    }

    /// Queued/running jobs with no live runner that may be run again. Runs no handler. One
    /// side effect: a `Recovery::Never` job that began an attempt and lost its runner is not
    /// listed; it is failed with the `interrupted` error here (and published to the sink).
    pub fn recoverable_ids(&self) -> JobResult<Vec<String>> {
        Ok(self
            .scan_recoverable()?
            .into_iter()
            .filter_map(|s| match s {
                Scanned::Resume(id) => Some(id),
                Scanned::Interrupted(_) => None,
            })
            .collect())
    }

    /// [`Runner::recoverable_ids`] with a job that cannot be examined reported in its place
    /// instead of ending the scan.
    #[cfg(feature = "contract")]
    pub(crate) fn recoverable_ids_each(&self) -> JobResult<Vec<(String, JobResult<()>)>> {
        let mut out = Vec::new();
        self.reread_unread_journals();
        for id in self.store.non_terminal_ids()? {
            match self.scan_one(id.clone()) {
                Ok(Some(Scanned::Resume(id))) => out.push((id, Ok(()))),
                Ok(_) => {}
                Err(e) => out.push((id, Err(e))),
            }
        }
        Ok(out)
    }

    /// Before a scan, under `Settle`: read again the journal files that could not be read. Only a
    /// forced flush does that. It runs once, before the jobs are listed, so a job it settles is
    /// not listed at all and a job whose file is still unreadable stays out of the scan.
    fn reread_unread_journals(&self) {
        if matches!(self.unsettled, UnsettledRecovery::Settle) && self.store.has_unread_journal() {
            self.store.flush_pending_settlements();
        }
    }

    /// Oldest first: jobs to run again, and `Never` jobs just failed as interrupted.
    fn scan_recoverable(&self) -> JobResult<Vec<Scanned>> {
        let mut out = Vec::new();
        self.reread_unread_journals();
        for id in self.store.non_terminal_ids()? {
            if let Some(s) = self.scan_one(id)? {
                out.push(s);
            }
        }
        Ok(out)
    }

    /// One job's recovery decision. `None`: held, or another runner has it.
    fn scan_one(&self, id: String) -> JobResult<Option<Scanned>> {
        // A held job leaves only through `resolve`; the runner never lists it.
        if self.is_held(&self.store.get(&id)?.status) {
            return Ok(None);
        }
        // The handler of this job finished and storage has not taken its outcome yet.
        if self.store.has_pending_settlement(&id) {
            match self.unsettled {
                UnsettledRecovery::Settle => return Ok(None),
                UnsettledRecovery::Rerun => {
                    self.store.discard_unclaimed_settlement(&id);
                }
            }
        }
        let Some(_lock) = self.locks.try_lock(&id)? else {
            return Ok(None);
        };
        let (recovery, gen) = self.store.run_class(&id)?;
        if recovery.never_reruns() && gen > 0 {
            Ok(self
                .interrupt(&id)?
                .map(|job| Scanned::Interrupted(Box::new(job))))
        } else {
            Ok(Some(Scanned::Resume(id)))
        }
    }

    fn is_held(&self, status: &str) -> bool {
        self.store.config().status_model().is_held(status)
    }

    /// Fail a started `Never` job (its lock is held by the caller) and publish the event.
    fn interrupt(&self, job_id: &str) -> JobResult<Option<Job>> {
        let _pin = self.store.pin_delivery(job_id);
        let Some((job, ev)) = self.store.interrupt(job_id)? else {
            return Ok(None);
        };
        if let Some(s) = &self.sink {
            s(&ev);
        }
        Ok(Some(job))
    }

    /// Explicitly run (or resume) one job. A terminal job is returned as-is. A `Never` job
    /// that already began an attempt is failed as interrupted instead of run (see [`Recovery`]).
    pub fn run(&self, job_id: &str) -> JobResult<RunOutcome> {
        self.run_with(job_id, self.sink.clone())
    }

    /// Like [`Runner::run`], publishing this run's events to `sink` (per-request streaming).
    pub fn run_with(&self, job_id: &str, sink: Option<EventSink>) -> JobResult<RunOutcome> {
        let Some(lock) = self.locks.try_lock(job_id)? else {
            return Ok(RunOutcome::LockedElsewhere(job_id.into()));
        };
        let mut lock = Some(lock);
        let _live = LiveToken(&self.store, job_id);
        // The row stays out of `prune` until this run has announced its terminal state.
        let _pin = self.store.pin_delivery(job_id);
        let job = self.store.get(job_id)?;
        if job.is_terminal() {
            return Ok(RunOutcome::Finished(job));
        }
        // Held: waiting for an operator's `resolve`. Nothing runs, nothing is counted.
        if self.is_held(&job.status) {
            return Ok(RunOutcome::Paused(job));
        }
        // A handler already finished this job and storage has not taken its outcome yet (the
        // journal of an earlier run brought it back): do not run the handler again.
        if self.store.has_pending_settlement(job_id) {
            match self.unsettled {
                UnsettledRecovery::Rerun => {
                    self.store.discard_unclaimed_settlement(job_id);
                }
                UnsettledRecovery::Settle => {
                    self.store.flush_pending_settlements();
                    let now = self.store.get(job_id)?;
                    if now.is_terminal() {
                        // The held write landed (or the outcome was already stored): hand back
                        // the whole row, extension values included, so a caller holding older
                        // state does not write over what was restored.
                        return Ok(RunOutcome::Restored(self.store.record(job_id)?));
                    }
                    if let Some(t) = self.store.pending_transition(job_id) {
                        return Ok(RunOutcome::Unsettled(projected(
                            &now,
                            &t,
                            self.store.config().now(),
                        )));
                    }
                    // Its journal file still cannot be read: the outcome is unknown, so
                    // nothing runs.
                    if self.store.has_pending_settlement(job_id) {
                        return Ok(RunOutcome::Paused(now));
                    }
                }
            }
        }
        let (recovery, started) = self.store.run_class(job_id)?;
        let never = recovery.never_reruns();
        let uncertain = recovery == Recovery::Uncertain;
        if never && started > 0 {
            self.interrupt(job_id)?;
            let parked = self.store.get(job_id)?;
            return Ok(if parked.is_terminal() {
                RunOutcome::Finished(parked)
            } else {
                RunOutcome::Paused(parked)
            });
        }
        let per_run = self.attempts == AttemptPolicy::PerRun;
        if per_run && job.attempts >= self.max_attempts {
            let e = JobError::new("max_attempts", "job used every allowed attempt");
            let gen = self.store.generation(job_id)?;
            self.store.fail_fenced(job_id, gen, &e)?;
            self.implicit(
                &self.control(job_id, sink, Priority::of(&job), gen),
                "failed",
                None,
                Some(&e.message),
            );
            return Ok(RunOutcome::Finished(self.store.get(job_id)?));
        }
        let (job, gen) = match self.store.begin_run_fenced(job_id, per_run) {
            Ok(Some((r, gen))) => (r.job, gen),
            Ok(None) => return Ok(RunOutcome::Finished(self.store.get(job_id)?)),
            // A store hook (e.g. a spend cap) refused the attempt; nothing was counted.
            Err(e) if e.code == "db" => return Err(e),
            Err(e) => {
                let gen = self.store.generation(job_id)?;
                let ctl = self.control(job_id, sink, Priority::of(&job), gen);
                if e.retryable {
                    if self.store.record_pause_error(job_id, gen, &e)? {
                        self.implicit(
                            &ctl,
                            "paused",
                            None,
                            Some(&format!("paused, will resume: {}", e.message)),
                        );
                    }
                    // A cancel may have landed: answer with the row as it is now.
                    let now = self.store.get(job_id)?;
                    return Ok(if now.is_terminal() {
                        RunOutcome::Finished(now)
                    } else {
                        RunOutcome::Paused(now)
                    });
                }
                if self.store.fail_fenced(job_id, gen, &e)? {
                    self.implicit(&ctl, "failed", None, Some(&e.message));
                }
                return Ok(RunOutcome::Finished(self.store.get(job_id)?));
            }
        };
        let priority = Priority::of(&job);
        // Interactive work holds the gate for the whole run so batch jobs yield at their boundaries.
        let _interactive =
            (priority == Priority::Interactive).then(|| self.gate.begin_interactive());
        let ctl = Arc::new(self.control(job_id, sink.clone(), priority, gen));
        // A cancel that landed before the flag existed is still in the database.
        if self.store.is_cancelled(job_id).unwrap_or(false) {
            ctl.cancel.set();
        }
        self.implicit(&ctl, "started", None, None);
        let result = self.run_handler(&job, &ctl);
        // Generation this runner writes under. A stalled attempt is fenced
        // before the lock is released: its worker thread may still be running,
        // but every write it attempts now fails with `stale_attempt`.
        let (owner, ctl) = if ctl.abandoned.load(Ordering::SeqCst) {
            let owner = self.store.fence(job_id, gen)?;
            (owner, Arc::new(self.control(job_id, sink, priority, owner)))
        } else {
            (gen, ctl)
        };
        // A terminal write the handler deferred through `JobControl::settle` is the job's
        // outcome whatever the handler returned: the runner writes nothing and takes the claim.
        if let Some(held) = lock.take() {
            match self.store.adopt_claim(job_id, held, ctl.sink.clone()) {
                Ok(t) => {
                    if self.implicit_events {
                        let status = t.to.as_deref().unwrap_or(FAILED);
                        self.store
                            .set_pending_event(job_id, terminal_event(status, SETTLED_BY_HANDLER));
                    }
                    return Ok(RunOutcome::Unsettled(projected(
                        &job,
                        &t,
                        self.store.config().now(),
                    )));
                }
                Err(held) => lock = Some(held),
            }
        }
        match result {
            Ok(HandlerOutcome::Done(value)) => {
                let t = Transition::to(COMPLETE).result(value).error(None);
                let term = Terminal::new(t, "complete", Some(1.0), None, true);
                self.write_terminal(&ctl, owner, &job, term, lock)
            }
            Ok(HandlerOutcome::Settled) => self.handler_settled(&ctl, owner, &job, lock),
            Ok(HandlerOutcome::Pending(reason)) => {
                self.handler_pending(&ctl, owner, &job, &reason, lock)
            }
            // A job already terminal (cancelled meanwhile) is not paused: it ends like any
            // late error.
            Err(e)
                if e.retryable
                    && !never
                    && self.store.get(job_id).is_ok_and(|j| j.is_terminal()) =>
            {
                let term = self.failure(&e, true);
                self.write_terminal(&ctl, owner, &job, term, lock)
            }
            // The handler began; it may already have had effects, so a `Never` job cannot pause
            // for a later re-run.
            // An `Uncertain` job parks for resolution instead of failing.
            Err(e) if e.retryable && uncertain => {
                // `interrupt` leaves a terminal job alone, so the row after it decides.
                self.interrupt(job_id)?;
                let now = self.store.get(job_id)?;
                if now.is_terminal() {
                    let term = self.failure(&e, true);
                    return self.write_terminal(&ctl, owner, &job, term, lock);
                }
                Ok(RunOutcome::Paused(now))
            }
            Err(e) if e.retryable && never => {
                let e = JobError::interrupted_by(job_id, &e);
                let term = self.failure(&e, false);
                self.write_terminal(&ctl, owner, &job, term, lock)
            }
            Err(e) if e.retryable => {
                // The pause is the outcome; the refund, the error text on the row and the fresh
                // read below are bookkeeping. If storage refuses one of them (disk full, database
                // locked) the job must still come back paused and recoverable: turning that into
                // an `Err` made the caller treat a resumable job as a hard failure. Any other
                // error (a lost fence, say) still ends the run.
                let tolerated = |r: JobResult<()>| match r {
                    Err(w) if is_storage_error(&w) => Ok(()),
                    other => other,
                };
                if e.code == HOST_HANDOFF && per_run {
                    tolerated(self.store.refund_attempt_fenced(job_id, owner))?;
                }
                // The write itself skips a job that went terminal after the read above.
                let pausing = match self.store.record_pause_error(job_id, owner, &e) {
                    Ok(written) => written,
                    Err(w) if is_storage_error(&w) => true,
                    Err(w) => return Err(w),
                };
                if pausing {
                    self.implicit(
                        &ctl,
                        "paused",
                        None,
                        Some(&format!("paused, will resume: {}", e.message)),
                    );
                }
                let now = match self.store.get(job_id) {
                    Ok(now) => now,
                    Err(w) if is_storage_error(&w) => job.clone(),
                    Err(w) => return Err(w),
                };
                // Decided on the row as it is now: a cancelled job did not pause.
                if now.is_terminal() {
                    let term = self.failure(&e, true);
                    return self.write_terminal(&ctl, owner, &job, term, lock);
                }
                Ok(RunOutcome::Paused(now))
            }
            Err(e) => {
                let term = self.failure(&e, true);
                self.write_terminal(&ctl, owner, &job, term, lock)
            }
        }
    }

    /// The terminal write of a failure.
    fn failure(&self, e: &JobError, cancelled_event: bool) -> Terminal {
        let t = Transition::to(FAILED).error(Some(
            e.to_json_with(self.store.config().includes_retryable()),
        ));
        Terminal::new(t, "failed", None, Some(e.message.clone()), cancelled_event)
    }

    /// The runner's own terminal write for the job `ctl` runs: one transaction with its
    /// lifecycle event, from data this run holds. If storage refuses it (and
    /// [`Runner::with_settle_later`] is on) the write is held with `lock` and the run is
    /// `Unsettled`; a job already terminal (cancelled meanwhile) is left as it is.
    fn write_terminal(
        &self,
        ctl: &JobControl,
        owner: i64,
        base: &Job,
        term: Terminal,
        lock: Option<JobLock>,
    ) -> JobResult<RunOutcome> {
        let job_id = ctl.job_id.as_str();
        let event = self
            .implicit_events
            .then(|| LifecycleEvent::new(term.stage, term.progress, term.message.as_deref()));
        let settled = self.store.settle_request(SettleRequest {
            job_id: job_id.to_string(),
            fence: Some(owner),
            transition: term.transition.clone(),
            event,
            claim: lock,
            sink: ctl.sink.clone(),
            defer: self.settle_later,
            owner: false,
        })?;
        match settled {
            Settle::Written {
                record: Some(rec),
                event,
            } => {
                if let Some(ev) = &event {
                    ctl.publish(ev);
                }
                Ok(RunOutcome::Finished(rec.job))
            }
            Settle::Written { record: None, .. } => {
                let now = self.store.get(job_id)?;
                if term.cancelled_event && now.status == CANCELLED {
                    self.implicit_final(ctl, &now, "cancelled", None, None);
                }
                Ok(RunOutcome::Finished(now))
            }
            Settle::Deferred => Ok(RunOutcome::Unsettled(projected(
                base,
                &term.transition,
                self.store.config().now(),
            ))),
        }
    }

    /// Like `implicit`, for a terminal event of a row this run already holds (see
    /// [`JobControl::lifecycle_terminal`]).
    fn implicit_final(
        &self,
        ctl: &JobControl,
        job: &Job,
        stage: &str,
        progress: Option<f64>,
        msg: Option<&str>,
    ) {
        if self.implicit_events {
            ctl.lifecycle_terminal(job, stage, progress, msg);
        }
    }

    /// [`HandlerOutcome::Settled`]: the row must be terminal; the runner writes nothing.
    fn handler_settled(
        &self,
        ctl: &JobControl,
        owner: i64,
        base: &Job,
        lock: Option<JobLock>,
    ) -> JobResult<RunOutcome> {
        let job_id = ctl.job_id.as_str();
        let now = self.store.get(job_id)?;
        if now.is_terminal() {
            let (stage, progress) = match now.status.as_str() {
                COMPLETE => ("complete", Some(1.0)),
                FAILED => ("failed", None),
                _ => ("cancelled", None),
            };
            self.implicit_final(ctl, &now, stage, progress, Some(SETTLED_BY_HANDLER));
            if let Some(lock) = lock {
                lock.release_removing();
            }
            return Ok(RunOutcome::Finished(now));
        }
        // A held row waits for `resolve`: the handler did hand the outcome on.
        if self.is_held(&now.status) {
            return self.handler_pending(ctl, owner, base, "held for resolve", lock);
        }
        // The handler says it settled the job and the row says it did not. Nobody owns the job:
        // fail it with a typed error instead of leaving it running.
        let e = JobError::handler_unsettled(job_id, &now.status);
        let term = self.failure(&e, true);
        self.write_terminal(ctl, owner, base, term, lock)
    }

    /// [`HandlerOutcome::Pending`]: the runner writes nothing and releases its claim.
    fn handler_pending(
        &self,
        ctl: &JobControl,
        owner: i64,
        base: &Job,
        reason: &str,
        lock: Option<JobLock>,
    ) -> JobResult<RunOutcome> {
        let job_id = ctl.job_id.as_str();
        let now = self.store.get(job_id)?;
        // Settled meanwhile (the callback got there first): that is a settled job.
        if now.is_terminal() {
            return self.handler_settled(ctl, owner, base, lock);
        }
        if !self.is_held(&now.status) && self.store.run_class(job_id)?.0.never_reruns() {
            // Recovery would fail it as `interrupted` and lose the pending outcome.
            let e = JobError::handler_pending_unowned(job_id, &now.status);
            let term = self.failure(&e, true);
            return self.write_terminal(ctl, owner, base, term, lock);
        }
        self.implicit(ctl, "paused", None, Some(&format!("pending: {reason}")));
        Ok(RunOutcome::Paused(now))
    }

    /// Run the handler inline, or on a watched worker thread when a stall
    /// timeout is set. A stalled attempt is abandoned: its thread is told to
    /// stop (`abort_reason`), its result is discarded, and the job pauses.
    fn run_handler(&self, job: &Job, ctl: &Arc<JobControl>) -> JobResult<HandlerOutcome> {
        let Some(limit) = self.stall_timeout else {
            return catch_unwind(AssertUnwindSafe(|| self.handler.run_outcome(job, ctl)))
                .unwrap_or_else(|_| Err(JobError::new("panic", "job handler panicked")));
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let (handler, job2, ctl2) = (self.handler.clone(), job.clone(), ctl.clone());
        std::thread::Builder::new()
            .name(format!("rk-job-{}", job.job_id))
            .spawn(move || {
                let r = catch_unwind(AssertUnwindSafe(|| handler.run_outcome(&job2, &ctl2)))
                    .unwrap_or_else(|_| Err(JobError::new("panic", "job handler panicked")));
                let _ = tx.send(r);
            })
            .map_err(JobError::from)?;
        let poll = (limit / 4).clamp(Duration::from_millis(10), Duration::from_millis(250));
        loop {
            match rx.recv_timeout(poll) {
                Ok(r) => return r,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if ctl.idle() > limit {
                        ctl.abandoned.store(true, Ordering::SeqCst);
                        return Err(JobError::stalled(ctl.idle().as_secs_f64()));
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(JobError::new(
                        "panic",
                        "job handler thread ended without a result",
                    ))
                }
            }
        }
    }

    /// Remove the lock files of jobs that are terminal or no longer in the store, and are not
    /// held (see [`JobLocks::sweep`]). A job that is queued, running or held keeps its file.
    /// Returns the job ids whose files were removed.
    pub fn sweep_job_locks(&self) -> JobResult<Vec<String>> {
        let live: std::collections::HashSet<String> =
            self.store.non_terminal_ids()?.into_iter().collect();
        self.locks.sweep(|id| live.contains(id))
    }

    /// Remove per-job scratch directories (`<root>/<job_id>`) that no
    /// queued/running job owns, e.g. left by a crash. Returns removed names.
    /// Pass `root` only when this process is the sole engine for it.
    pub fn sweep_orphan_scratch(&self, root: &Path) -> JobResult<Vec<String>> {
        let live: std::collections::HashSet<String> =
            self.store.non_terminal_ids()?.into_iter().collect();
        let mut removed = Vec::new();
        let Ok(rd) = std::fs::read_dir(root) else {
            return Ok(removed);
        };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() && self.store.get(&name).is_ok() && !live.contains(&name) {
                std::fs::remove_dir_all(entry.path())?;
                removed.push(name);
            }
        }
        Ok(removed)
    }

    /// Remove child directories of `root` that contain no path claimed by a non-terminal job's
    /// artifacts (see [`JobStore::claimed_paths`]). Plain files and symlinks under `root` are
    /// left alone, and a symlink is never followed out of `root`. Returns the removed
    /// directories. Pass `root` only when this process is the sole engine for it. The files of
    /// a finished job are not claimed: an app that keeps them until the job is deleted uses
    /// [`Runner::sweep_unclaimed_with`]`(root, `[`ClaimScope::All`]`)`.
    pub fn sweep_unclaimed(&self, root: &Path) -> JobResult<Vec<PathBuf>> {
        self.sweep_unclaimed_with(root, ClaimScope::NonTerminal)
    }

    /// [`Runner::sweep_unclaimed`] with the claim scope chosen: [`ClaimScope::NonTerminal`] is
    /// what `sweep_unclaimed` does; [`ClaimScope::All`] also claims the artifact paths (and, with
    /// a scratch root configured, the `<scratch_root>/<job_id>` directory) recorded on terminal
    /// rows still in the store, so a sweep never removes the media of a finished job that has not
    /// been deleted or pruned.
    pub fn sweep_unclaimed_with(&self, root: &Path, scope: ClaimScope) -> JobResult<Vec<PathBuf>> {
        let mut claimed: Vec<PathBuf> = Vec::new();
        for p in self.store.claimed_paths_with(scope)? {
            if let Some(c) = canonical_or_none(&p) {
                claimed.push(c);
            }
            claimed.push(p);
        }
        let mut removed = Vec::new();
        let Ok(rd) = std::fs::read_dir(root) else {
            return Ok(removed);
        };
        for entry in rd.flatten() {
            let path = entry.path();
            // `file_type` does not follow symlinks: a link to a directory is not a directory.
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if !is_dir {
                continue;
            }
            let canon = std::fs::canonicalize(&path).ok();
            let owned = claimed
                .iter()
                .any(|c| c.starts_with(&path) || canon.as_ref().is_some_and(|d| c.starts_with(d)));
            if owned {
                continue;
            }
            std::fs::remove_dir_all(&path)?;
            removed.push(path);
        }
        Ok(removed)
    }

    /// Like [`Runner::resume_recoverable`], but one failing job never stops the rest: every
    /// recoverable job is attempted, oldest first, and its id is returned with its own result.
    /// A job that cannot even be examined is reported by id too. `Err` only when the job list
    /// itself cannot be read.
    pub fn resume_recoverable_each(&self) -> JobResult<Vec<(String, JobResult<RunOutcome>)>> {
        let mut out = Vec::new();
        self.reread_unread_journals();
        for id in self.store.non_terminal_ids()? {
            match self.scan_one(id.clone()) {
                Ok(None) => {}
                Ok(Some(Scanned::Resume(id))) => {
                    let r = self.run(&id);
                    out.push((id, r));
                }
                Ok(Some(Scanned::Interrupted(job))) => {
                    out.push((job.job_id.clone(), Ok(RunOutcome::Finished(*job))));
                }
                Err(e) => out.push((id, Err(e))),
            }
        }
        Ok(out)
    }

    /// Explicitly resume every recoverable job, oldest first. Never called by
    /// passive reads.
    pub fn resume_recoverable(&self) -> JobResult<Vec<RunOutcome>> {
        let mut out = Vec::new();
        for scanned in self.scan_recoverable()? {
            out.push(match scanned {
                Scanned::Resume(id) => self.run(&id)?,
                Scanned::Interrupted(job) => RunOutcome::Finished(*job),
            });
        }
        Ok(out)
    }
}

/// Canonical form of `p`, or of its nearest existing parent joined with the rest.
fn canonical_or_none(p: &Path) -> Option<PathBuf> {
    if let Ok(c) = std::fs::canonicalize(p) {
        return Some(c);
    }
    let parent = std::fs::canonicalize(p.parent()?).ok()?;
    Some(parent.join(p.file_name()?))
}

enum Scanned {
    Resume(String),
    Interrupted(Box<Job>),
}

/// A terminal write the runner makes, with the lifecycle event that announces it.
struct Terminal {
    transition: Transition,
    stage: &'static str,
    progress: Option<f64>,
    message: Option<String>,
    /// When the job turns out to be cancelled already, announce that instead.
    cancelled_event: bool,
}

impl Terminal {
    fn new(
        transition: Transition,
        stage: &'static str,
        progress: Option<f64>,
        message: Option<String>,
        cancelled_event: bool,
    ) -> Self {
        Self {
            transition,
            stage,
            progress,
            message,
            cancelled_event,
        }
    }
}

/// The lifecycle event for a job that ended `status`, with `reason`.
fn terminal_event(status: &str, reason: &str) -> LifecycleEvent {
    match status {
        COMPLETE => LifecycleEvent::new("complete", Some(1.0), Some(reason)),
        FAILED => LifecycleEvent::new("failed", None, Some(reason)),
        _ => LifecycleEvent::new("cancelled", None, Some(reason)),
    }
}

/// Drops the job's cancel flag from the store registry when its run ends, however it ends.
struct LiveToken<'a>(&'a JobStore, &'a str);

impl Drop for LiveToken<'_> {
    fn drop(&mut self) {
        self.0.release_cancel_token(self.1);
    }
}

#[cfg(test)]
mod lock_wait_tests {
    use super::*;

    #[test]
    fn a_cancelled_waiter_reports_cancelled_and_leaves_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let locks = JobLocks::new(dir.path().join("locks"));
        let held = locks.try_lock("job-c").unwrap().unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let waiter = {
            let (locks, cancel) = (locks.clone(), Arc::clone(&cancel));
            std::thread::spawn(move || {
                matches!(
                    locks.acquire_cancellable("job-c", Duration::from_secs(30), || {
                        cancel.load(Ordering::SeqCst)
                    }),
                    Ok(LockWait::Cancelled)
                )
            })
        };
        std::thread::sleep(Duration::from_millis(150));
        cancel.store(true, Ordering::SeqCst);
        assert!(waiter.join().unwrap());
        drop(held);
        let Ok(LockWait::Acquired(_held)) =
            locks.acquire_cancellable("job-c", Duration::ZERO, || false)
        else {
            panic!("a free lock is acquired at once");
        };
        assert!(matches!(
            locks.acquire_cancellable("job-c", Duration::ZERO, || false),
            Ok(LockWait::TimedOut)
        ));
    }
}

#[cfg(all(test, feature = "store"))]
mod cancel_signal_tests {
    // The in-memory cancel token is the fast path; the database flag stays the source of truth.

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::{
        Job, JobControl, JobError, JobHandler, JobLocks, JobResult, JobStore, NewJob, RunOutcome,
        Runner, CANCELLED,
    };
    use serde_json::{json, Value};

    fn new_job() -> NewJob {
        NewJob {
            request_id: None,
            kind: "scan".into(),
            request: json!({}),
        }
    }

    /// Spins on the token only (never reads the database) until it is set or a deadline passes.
    struct TokenSpinner {
        entered: Mutex<mpsc::Sender<()>>,
        saw_token: AtomicBool,
    }

    impl JobHandler for TokenSpinner {
        fn run(&self, _job: &Job, ctl: &JobControl) -> JobResult<Value> {
            let token = ctl.cancel_token();
            assert!(!token.is_cancelled());
            self.entered.lock().unwrap().send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if token.is_cancelled() {
                    self.saw_token.store(true, Ordering::SeqCst);
                    return Err(JobError::cancelled());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(json!({"timed_out": true}))
        }
    }

    #[test]
    fn in_process_cancel_sets_the_token_the_handler_polls() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(JobStore::open(dir.path().join("j.db")).unwrap());
        let (tx, rx) = mpsc::channel();
        let handler = Arc::new(TokenSpinner {
            entered: Mutex::new(tx),
            saw_token: AtomicBool::new(false),
        });
        let runner = Arc::new(Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            handler.clone(),
        ));
        let (job, _) = store.submit(&new_job()).unwrap();
        let id = job.job_id;
        let t = {
            let (runner, id) = (runner.clone(), id.clone());
            std::thread::spawn(move || runner.run(&id).unwrap())
        };
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        store.cancel(&id).unwrap();
        let out = t.join().unwrap();
        assert!(handler.saw_token.load(Ordering::SeqCst), "token fired");
        assert!(matches!(out, RunOutcome::Finished(j) if j.status == CANCELLED));
    }

    /// Records what a handler sees when the cancel arrives through another store handle (another
    /// process in production): the token cannot know, the database check does, and then the token follows.
    struct CrossHandle {
        other: Arc<JobStore>,
        seen: Mutex<Vec<(bool, bool, bool)>>,
    }

    impl JobHandler for CrossHandle {
        fn run(&self, job: &Job, ctl: &JobControl) -> JobResult<Value> {
            let token = ctl.cancel_token();
            self.other.cancel(&job.job_id).unwrap();
            let before = token.is_cancelled();
            let db = ctl.is_cancelled();
            let after = token.is_cancelled();
            self.seen.lock().unwrap().push((before, db, after));
            assert!(matches!(ctl.abort_reason(), Some(e) if e.code == "cancelled"));
            Err(JobError::cancelled())
        }
    }

    #[test]
    fn cross_process_cancel_is_found_through_the_database_and_then_sets_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("j.db");
        let store = Arc::new(JobStore::open(&path).unwrap());
        let other = Arc::new(JobStore::open(&path).unwrap());
        let handler = Arc::new(CrossHandle {
            other,
            seen: Mutex::new(vec![]),
        });
        let runner = Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            handler.clone(),
        );
        let (job, _) = store.submit(&new_job()).unwrap();
        runner.run(&job.job_id).unwrap();
        assert_eq!(*handler.seen.lock().unwrap(), vec![(false, true, true)]);
        assert_eq!(store.get(&job.job_id).unwrap().status, CANCELLED);
    }

    #[test]
    fn token_is_shared_flag_and_cloneable() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(JobStore::open(dir.path().join("j.db")).unwrap());
        let (job, _) = store.submit(&new_job()).unwrap();
        let a = store.cancel_token(&job.job_id);
        let b = a.clone();
        let flag = a.flag();
        assert!(!b.is_cancelled() && !flag.load(Ordering::SeqCst));
        store.cancel(&job.job_id).unwrap();
        assert!(a.is_cancelled() && b.is_cancelled() && flag.load(Ordering::SeqCst));
    }
}

#[cfg(all(test, feature = "store"))]
mod claim_scope_tests {
    // `ClaimScope`: which jobs' files a sweep treats as owned. `NonTerminal` is what the sweep has
    // always done; `All` also claims the artifact and work paths of finished jobs still in the store.

    use std::path::PathBuf;
    use std::sync::Arc;

    use crate::{
        ClaimScope, Job, JobControl, JobHandler, JobLocks, JobResult, JobStore, NewJob, Runner,
        StoreConfig,
    };
    use serde_json::{json, Value};

    struct Idle;

    impl JobHandler for Idle {
        fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            Ok(json!({}))
        }
    }

    fn new_job(tag: &str) -> NewJob {
        NewJob {
            request_id: None,
            kind: "media".into(),
            request: json!({"tag": tag}),
        }
    }

    struct Rig {
        dir: tempfile::TempDir,
        store: Arc<JobStore>,
        runner: Runner,
        /// A running job with a file, a finished job with a file, and a stray directory.
        active_file: PathBuf,
        done_file: PathBuf,
        stray: PathBuf,
        active: String,
        done: String,
    }

    fn rig(scratch: Option<&str>) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = StoreConfig::new();
        if let Some(name) = scratch {
            cfg = cfg.scratch_root(dir.path().join(name));
        }
        let store = Arc::new(JobStore::open_configured(dir.path().join("jobs.db"), cfg).unwrap());
        let media = dir.path().join("media");
        let make = |name: &str| {
            let d = media.join(name);
            std::fs::create_dir_all(&d).unwrap();
            let f = d.join("out.bin");
            std::fs::write(&f, name).unwrap();
            f
        };
        let (active_file, done_file) = (make("active"), make("done"));
        let stray = media.join("stray");
        std::fs::create_dir_all(&stray).unwrap();
        std::fs::write(stray.join("junk.bin"), b"junk").unwrap();

        let active = store.submit(&new_job("active")).unwrap().0.job_id;
        store.add_artifact(&active, &active_file, "x/y").unwrap();
        let done = store.submit(&new_job("done")).unwrap().0.job_id;
        store.add_artifact(&done, &done_file, "x/y").unwrap();
        store.complete(&done, &json!({})).unwrap();

        let runner = Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            Arc::new(Idle),
        );
        Rig {
            dir,
            store,
            runner,
            active_file,
            done_file,
            stray,
            active,
            done,
        }
    }

    impl Rig {
        fn media(&self) -> PathBuf {
            self.dir.path().join("media")
        }
    }

    #[test]
    fn the_existing_calls_keep_their_scope() {
        let rig = rig(None);
        assert_eq!(
            rig.store.claimed_paths().unwrap(),
            vec![rig.active_file.clone()]
        );
        assert_eq!(
            rig.store
                .claimed_paths_with(ClaimScope::NonTerminal)
                .unwrap(),
            vec![rig.active_file.clone()]
        );
        assert_eq!(ClaimScope::default(), ClaimScope::NonTerminal);

        // The default sweep still treats a finished job's directory as unclaimed.
        let mut removed = rig.runner.sweep_unclaimed(&rig.media()).unwrap();
        removed.sort();
        let mut want = vec![rig.stray.clone(), rig.media().join("done")];
        want.sort();
        assert_eq!(removed, want);
        assert!(rig.active_file.exists());
        assert!(!rig.done_file.exists());
    }

    #[test]
    fn all_claims_the_files_of_finished_jobs_still_in_the_store() {
        let rig = rig(None);
        let mut all = rig.store.claimed_paths_with(ClaimScope::All).unwrap();
        all.sort();
        let mut want = vec![rig.active_file.clone(), rig.done_file.clone()];
        want.sort();
        assert_eq!(all, want);

        let removed = rig
            .runner
            .sweep_unclaimed_with(&rig.media(), ClaimScope::All)
            .unwrap();
        assert_eq!(removed, vec![rig.stray.clone()]);
        assert!(rig.active_file.exists(), "the running job's file stays");
        assert!(rig.done_file.exists(), "the finished job's media stays");

        // Once the finished job is gone from the store, its directory is an orphan again.
        rig.store
            .delete_with(&rig.done, &crate::DeleteOptions { keep_files: true })
            .unwrap();
        let removed = rig
            .runner
            .sweep_unclaimed_with(&rig.media(), ClaimScope::All)
            .unwrap();
        assert_eq!(removed, vec![rig.media().join("done")]);
        assert!(rig.active_file.exists());
    }

    #[test]
    fn all_also_claims_the_work_directory_of_every_row() {
        let rig = rig(Some("work"));
        let work = rig.dir.path().join("work");
        for id in [&rig.active, &rig.done] {
            std::fs::create_dir_all(work.join(id)).unwrap();
        }
        std::fs::create_dir_all(work.join("orphan")).unwrap();

        // Non-terminal scope claims artifacts only: the work directories are unclaimed.
        let nt = rig
            .store
            .claimed_paths_with(ClaimScope::NonTerminal)
            .unwrap();
        assert!(!nt.iter().any(|p| p.starts_with(&work)), "{nt:?}");

        let all = rig.store.claimed_paths_with(ClaimScope::All).unwrap();
        assert!(all.contains(&work.join(&rig.active)));
        assert!(all.contains(&work.join(&rig.done)));
        assert!(!all.contains(&work.join("orphan")));

        let removed = rig
            .runner
            .sweep_unclaimed_with(&work, ClaimScope::All)
            .unwrap();
        assert_eq!(removed, vec![work.join("orphan")]);
        assert!(work.join(&rig.active).exists() && work.join(&rig.done).exists());
    }
}

#[cfg(all(test, feature = "store"))]
mod job_lock_tests {
    // Job locks must not look held because another thread forked a child.

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use crate::JobLocks;

    #[test]
    fn released_lock_is_free_while_other_threads_spawn_children() {
        let dir = tempfile::tempdir().unwrap();
        let locks = JobLocks::new(dir.path().join("locks"));
        let stop = Arc::new(AtomicBool::new(false));
        let spawner = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    let _ = std::process::Command::new("sh")
                        .args(["-c", "true"])
                        .status();
                }
            })
        };
        for round in 0..3000 {
            let held = locks
                .try_lock("job-1")
                .unwrap()
                .unwrap_or_else(|| panic!("round {round}: free lock reported busy"));
            assert!(
                locks.try_lock("job-1").unwrap().is_none(),
                "round {round}: live holder must block"
            );
            drop(held);
            assert!(
                locks.try_lock("job-1").unwrap().is_some(),
                "round {round}: released lock reported busy"
            );
        }
        stop.store(true, Ordering::SeqCst);
        spawner.join().unwrap();
    }

    #[test]
    fn acquire_waits_times_out_and_serves_waiters_in_arrival_order() {
        use std::sync::Mutex;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let locks = JobLocks::new(dir.path().join("locks"));
        assert_eq!(locks.dir(), dir.path().join("locks"));
        assert_eq!(
            locks.lock_path("job-9").unwrap(),
            dir.path().join("locks").join("job-9.lock")
        );
        assert!(locks.lock_path("a/b").is_err());
        let held = locks.try_lock("job-9").unwrap().unwrap();
        // Bounded wait against a live holder times out with no lock.
        assert!(locks
            .acquire("job-9", Duration::from_millis(150))
            .unwrap()
            .is_none());
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut waiters = Vec::new();
        for n in 0..3 {
            let (locks, order) = (locks.clone(), Arc::clone(&order));
            waiters.push(std::thread::spawn(move || {
                let got = locks.acquire("job-9", Duration::from_secs(10)).unwrap();
                assert!(got.is_some());
                order.lock().unwrap().push(n);
                drop(got);
            }));
            std::thread::sleep(Duration::from_millis(60));
        }
        drop(held);
        for w in waiters {
            w.join().unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2], "FIFO within process");
    }
}

#[cfg(all(test, unix, feature = "store"))]
mod job_lock_process_tests {
    // A job lock held by another process reads as busy, and frees when that process dies.

    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    use crate::JobLocks;

    const HOLDER_ENV: &str = "RIGHTKIT_JOBS_TEST_LOCK_HOLDER";

    #[test]
    fn holder_entry_point() {
        let Ok(dir) = std::env::var(HOLDER_ENV) else {
            return;
        };
        let locks = JobLocks::new(dir);
        let _held = locks
            .try_lock("job-x")
            .unwrap()
            .expect("free in the holder");
        println!("HELD");
        std::io::stdout().flush().unwrap();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }

    #[test]
    fn lock_in_another_process_is_busy_until_that_process_dies() {
        let dir = tempfile::tempdir().unwrap();
        let locks_dir = dir.path().join("locks");
        let mut holder = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "runner::job_lock_process_tests::holder_entry_point",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(HOLDER_ENV, &locks_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut reader = BufReader::new(holder.stdout.take().unwrap());
        let mut line = String::new();
        while !line.contains("HELD") {
            line.clear();
            assert!(
                reader.read_line(&mut line).unwrap() > 0,
                "holder exited early"
            );
        }

        let locks = JobLocks::new(&locks_dir);
        assert!(
            locks.try_lock("job-x").unwrap().is_none(),
            "live holder must block"
        );
        assert!(
            locks.try_lock("job-y").unwrap().is_some(),
            "other jobs stay free"
        );

        holder.kill().unwrap();
        holder.wait().unwrap();
        assert!(
            locks.try_lock("job-x").unwrap().is_some(),
            "a dead runner's job is recoverable"
        );
    }
}

#[cfg(all(test, feature = "store"))]
mod job_lock_fifo_tests {
    // `FifoScope::CrossProcess`: waiters for one job lock are served in arrival order across
    // separate `JobLocks` values and across processes, and a waiter that dies leaves the line.

    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::{FifoScope, JobLocks, LockWait};

    const DIR_ENV: &str = "RIGHTKIT_JOBS_TEST_FIFO_DIR";
    const INDEX_ENV: &str = "RIGHTKIT_JOBS_TEST_FIFO_INDEX";
    const OUT_ENV: &str = "RIGHTKIT_JOBS_TEST_FIFO_OUT";
    const HOLD_ENV: &str = "RIGHTKIT_JOBS_TEST_FIFO_HOLD_MS";
    const JOB: &str = "job-f";

    fn cross(dir: &Path) -> JobLocks {
        JobLocks::new(dir).with_fifo_scope(FifoScope::CrossProcess)
    }

    fn tickets(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir.join(format!("{JOB}.queue")))
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.ends_with(".ticket"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !ready() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Entry point of the waiter child processes; does nothing in a normal run.
    #[test]
    fn waiter_entry_point() {
        let Ok(dir) = std::env::var(DIR_ENV) else {
            return;
        };
        let index = std::env::var(INDEX_ENV).unwrap();
        let out = std::env::var(OUT_ENV).unwrap();
        let hold: u64 = std::env::var(HOLD_ENV)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(40);
        let locks = cross(Path::new(&dir));
        // Diagnostics: stage markers on stderr, read back by the parent when this child fails.
        let began = Instant::now();
        eprintln!("waiter {index} pid {} waiting", std::process::id());
        let held = locks
            .acquire(JOB, Duration::from_secs(60))
            .unwrap_or_else(|e| {
                panic!(
                    "waiter {index}: acquire failed after {:?}: {e:?}",
                    began.elapsed()
                )
            })
            .expect("acquired within the wait");
        eprintln!("waiter {index} acquired after {:?}", began.elapsed());
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(out)
            .unwrap();
        writeln!(file, "{index}").unwrap();
        file.flush().unwrap();
        std::thread::sleep(Duration::from_millis(hold));
        drop(held);
        eprintln!("waiter {index} released after {:?}", began.elapsed());
    }

    /// A spawned waiter child with its stdout and stderr redirected to files beside `order.txt`, so a
    /// failing child can say why (diagnostics only).
    struct Waiter {
        child: Child,
        index: usize,
        spawned: Instant,
        stdout: PathBuf,
        stderr: PathBuf,
    }

    impl Waiter {
        /// Waits for the child and asserts it succeeded. On failure the message carries the exit
        /// status (and code), the time since spawn, the child's stdout and stderr, the order file
        /// so far and the ticket files still on disk.
        fn assert_success(&mut self, locks_dir: &Path, out: &Path) {
            let status = self.child.wait().unwrap();
            let took = self.spawned.elapsed();
            let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_else(|e| format!("<{e}>"));
            assert!(
                status.success(),
                "waiter {} (pid {}) exited {status:?} (code {:?}) {took:?} after spawn; \
             stdout: {:?}; stderr: {:?}; order so far: {:?}; tickets left: {:?}",
                self.index,
                self.child.id(),
                status.code(),
                read(&self.stdout),
                read(&self.stderr),
                read_order(out),
                tickets(locks_dir),
            );
        }
    }

    fn spawn_waiter(dir: &Path, index: usize, out: &Path) -> Waiter {
        let log = |ext: &str| out.with_file_name(format!("waiter-{index}.{ext}"));
        let (stdout, stderr) = (log("stdout"), log("stderr"));
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "runner::job_lock_fifo_tests::waiter_entry_point",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(DIR_ENV, dir)
            .env(INDEX_ENV, index.to_string())
            .env(OUT_ENV, out)
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(&stdout).unwrap())
            .stderr(std::fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap();
        Waiter {
            child,
            index,
            spawned: Instant::now(),
            stdout,
            stderr,
        }
    }

    fn read_order(out: &Path) -> Vec<usize> {
        std::fs::read_to_string(out)
            .unwrap_or_default()
            .lines()
            .map(|l| l.trim().parse().unwrap())
            .collect()
    }

    #[test]
    fn default_scope_is_per_process_and_leaves_no_ticket_files() {
        let dir = tempfile::tempdir().unwrap();
        let locks = JobLocks::new(dir.path().join("locks"));
        assert_eq!(locks.fifo_scope(), FifoScope::Process);
        let lock = locks.acquire(JOB, Duration::from_millis(200)).unwrap();
        assert!(lock.is_some());
        assert!(!dir
            .path()
            .join("locks")
            .join(format!("{JOB}.queue"))
            .exists());
    }

    #[test]
    fn separate_job_locks_values_are_served_in_arrival_order() {
        let dir = tempfile::tempdir().unwrap();
        let locks_dir = dir.path().join("locks");
        let held = cross(&locks_dir).try_lock(JOB).unwrap().unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut waiters = Vec::new();
        for n in 0..4usize {
            let (waiter_dir, order) = (locks_dir.clone(), Arc::clone(&order));
            waiters.push(std::thread::spawn(move || {
                // A fresh value per waiter: no shared in-process queue, only the ticket files.
                let locks = cross(&waiter_dir);
                let got = locks.acquire(JOB, Duration::from_secs(20)).unwrap();
                assert!(got.is_some());
                order.lock().unwrap().push(n);
                std::thread::sleep(Duration::from_millis(20));
                drop(got);
            }));
            wait_until("the waiter's ticket", || tickets(&locks_dir).len() == n + 1);
        }
        drop(held);
        for w in waiters {
            w.join().unwrap();
        }
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3]);
        assert!(tickets(&locks_dir).is_empty(), "every ticket is gone");
    }

    #[test]
    fn exclusion_still_holds_and_try_lock_still_bypasses_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let locks = cross(&dir.path().join("locks"));
        let held = locks.acquire(JOB, Duration::ZERO).unwrap().unwrap();
        assert!(locks.try_lock(JOB).unwrap().is_none());
        assert!(locks
            .acquire(JOB, Duration::from_millis(150))
            .unwrap()
            .is_none());
        assert!(tickets(&dir.path().join("locks")).is_empty());
        drop(held);
        assert!(locks.try_lock(JOB).unwrap().is_some());
    }

    #[test]
    fn timed_out_and_cancelled_waiters_leave_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let locks_dir = dir.path().join("locks");
        let held = cross(&locks_dir).try_lock(JOB).unwrap().unwrap();
        assert!(cross(&locks_dir)
            .acquire(JOB, Duration::from_millis(150))
            .unwrap()
            .is_none());
        assert!(tickets(&locks_dir).is_empty(), "timed-out waiter left");

        let cancel = Arc::new(AtomicBool::new(false));
        let waiter = {
            let (locks_dir, cancel) = (locks_dir.clone(), Arc::clone(&cancel));
            std::thread::spawn(move || {
                matches!(
                    cross(&locks_dir).acquire_cancellable(JOB, Duration::from_secs(30), || {
                        cancel.load(Ordering::SeqCst)
                    }),
                    Ok(LockWait::Cancelled)
                )
            })
        };
        wait_until("the waiter's ticket", || tickets(&locks_dir).len() == 1);
        cancel.store(true, Ordering::SeqCst);
        assert!(waiter.join().unwrap());
        assert!(tickets(&locks_dir).is_empty(), "cancelled waiter left");
        drop(held);
        assert!(matches!(
            cross(&locks_dir).acquire_cancellable(JOB, Duration::ZERO, || false),
            Ok(LockWait::Acquired(_))
        ));
    }

    #[test]
    fn a_ticket_nobody_holds_is_swept_and_does_not_block() {
        let dir = tempfile::tempdir().unwrap();
        let locks_dir = dir.path().join("locks");
        let queue = locks_dir.join(format!("{JOB}.queue"));
        std::fs::create_dir_all(&queue).unwrap();
        // What a crashed waiter leaves: a ticket file whose owner (and so whose lock) is gone.
        std::fs::write(queue.join("00000000000000000001-4242.ticket"), b"").unwrap();
        std::fs::write(queue.join("00000000000000000002-4243.ticket"), b"").unwrap();
        let got = cross(&locks_dir)
            .acquire(JOB, Duration::from_secs(5))
            .unwrap();
        assert!(got.is_some(), "dead tickets must not block the line");
        assert_eq!(tickets(&locks_dir).len(), 0);
    }

    #[test]
    fn remove_and_sweep_clear_an_empty_queue_directory_only() {
        let dir = tempfile::tempdir().unwrap();
        let locks_dir = dir.path().join("locks");
        let locks = cross(&locks_dir);
        drop(locks.acquire(JOB, Duration::ZERO).unwrap().unwrap());
        let queue = locks_dir.join(format!("{JOB}.queue"));
        assert!(queue.exists(), "the line's directory outlives the lock");
        assert!(locks.remove(JOB).unwrap());
        assert!(!queue.exists());

        // A waiter in line keeps the directory.
        let held = locks.try_lock(JOB).unwrap().unwrap();
        let waiter = {
            let locks_dir = locks_dir.clone();
            std::thread::spawn(move || {
                cross(&locks_dir)
                    .acquire(JOB, Duration::from_secs(20))
                    .unwrap()
                    .is_some()
            })
        };
        wait_until("the waiter's ticket", || tickets(&locks_dir).len() == 1);
        locks.sweep(|_| false).unwrap();
        assert!(queue.exists() && tickets(&locks_dir).len() == 1);
        drop(held);
        assert!(waiter.join().unwrap());
        // Sweep of a finished job's emptied line.
        locks.sweep(|_| false).unwrap();
        assert!(!queue.exists());
    }

    #[test]
    fn processes_are_served_in_arrival_order() {
        let dir = tempfile::tempdir().unwrap();
        let locks_dir: PathBuf = dir.path().join("locks");
        let out = dir.path().join("order.txt");
        let held = cross(&locks_dir).try_lock(JOB).unwrap().unwrap();
        let mut children = Vec::new();
        for n in 0..4usize {
            children.push(spawn_waiter(&locks_dir, n, &out));
            wait_until("the child's ticket", || tickets(&locks_dir).len() == n + 1);
        }
        drop(held);
        for mut child in children {
            child.assert_success(&locks_dir, &out);
        }
        assert_eq!(read_order(&out), vec![0, 1, 2, 3]);
    }

    #[test]
    fn a_waiter_process_that_dies_leaves_the_line() {
        let dir = tempfile::tempdir().unwrap();
        let locks_dir: PathBuf = dir.path().join("locks");
        let out = dir.path().join("order.txt");
        let held = cross(&locks_dir).try_lock(JOB).unwrap().unwrap();
        let mut doomed = spawn_waiter(&locks_dir, 0, &out);
        wait_until("the first ticket", || tickets(&locks_dir).len() == 1);
        let mut survivors = Vec::new();
        for n in 1..3usize {
            survivors.push(spawn_waiter(&locks_dir, n, &out));
            wait_until("the next ticket", || tickets(&locks_dir).len() == n + 1);
        }
        doomed.child.kill().unwrap();
        doomed.child.wait().unwrap();
        drop(held);
        for mut child in survivors {
            child.assert_success(&locks_dir, &out);
        }
        assert_eq!(
            read_order(&out),
            vec![1, 2],
            "the dead head did not block or reorder"
        );
    }
}

#[cfg(all(test, feature = "store"))]
mod fencing_tests {
    // Attempt fencing: a stalled attempt's worker thread may outlive its
    // abandonment, but every write it attempts must be rejected once a newer
    // generation owns the job. Generations are durable across restarts.

    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    use crate::{
        Job, JobControl, JobError, JobHandler, JobLocks, JobResult, JobStore, NewJob, RunOutcome,
        Runner, Transition, COMPLETE, STALE_ATTEMPT,
    };
    use serde_json::{json, Value};

    fn new_job() -> NewJob {
        NewJob {
            request_id: None,
            kind: "fence".into(),
            request: json!({}),
        }
    }

    fn code<T>(r: JobResult<T>) -> String {
        match r {
            Ok(_) => "ok".into(),
            Err(e) => e.code,
        }
    }

    type Report = mpsc::Receiver<(i64, Vec<String>)>;

    /// Stall limit of the watchdog. Only the first attempt is meant to exceed it (it blocks on the
    /// gate below, without a sign of life), so it costs one limit of wall time. Later attempts must
    /// beat it under host load: their first store write can take well over the 100 ms this once was,
    /// which fenced the second attempt too and paused it with a stale-generation error. 500 ms still
    /// fenced it once on a hosted Windows runner (native run 40073029556); 2 s costs 2 s per test.
    const STALL: Duration = Duration::from_secs(2);

    /// First attempt stalls past the watchdog, then keeps writing through its
    /// control (as a zombie worker would). Later attempts complete at once.
    struct Zombie {
        calls: AtomicUsize,
        report: Mutex<mpsc::Sender<(i64, Vec<String>)>>,
        /// The zombie waits here until the test releases it (or drops the sender), so the order
        /// "new attempt finished, then the zombie writes" does not depend on a sleep.
        gate: Mutex<mpsc::Receiver<()>>,
    }

    impl JobHandler for Zombie {
        fn run(&self, _job: &Job, ctl: &JobControl) -> JobResult<Value> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 1 {
                let gen = ctl.generation();
                let _ = self
                    .gate
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(30));
                ctl.progress("late", None, Some("zombie progress"));
                let codes = vec![
                    code(ctl.transition(&Transition::to(COMPLETE).result(json!({"late": true})))),
                    code(ctl.set_ext(&Default::default())),
                ];
                let _ = self.report.lock().unwrap().send((gen, codes));
                return Err(JobError::new("late", "zombie finished"));
            }
            ctl.progress("work", Some(0.5), None);
            Ok(json!({"attempt": n}))
        }
    }

    /// The extra sender releases the zombie; dropping it releases it too.
    fn rig(dir: &Path) -> (Arc<JobStore>, Runner, Report, mpsc::Sender<()>) {
        let store = Arc::new(JobStore::open(dir.join("jobs.db")).unwrap());
        let (tx, rx) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let handler = Arc::new(Zombie {
            calls: AtomicUsize::new(0),
            report: Mutex::new(tx),
            gate: Mutex::new(gate),
        });
        let runner = Runner::new(store.clone(), JobLocks::new(dir.join("locks")), handler)
            .with_stall_timeout(STALL);
        (store, runner, rx, release)
    }

    #[test]
    fn abandoned_worker_writes_are_rejected_and_new_attempt_proceeds() {
        let dir = tempfile::tempdir().unwrap();
        let (store, runner, rx, release) = rig(dir.path());
        let (job, _) = store.submit(&new_job()).unwrap();
        let id = job.job_id.clone();

        let first = runner.run(&id).unwrap();
        assert!(
            matches!(first, RunOutcome::Paused(_)),
            "stall pauses the run"
        );
        assert_eq!(
            store.generation(&id).unwrap(),
            2,
            "the watchdog fences attempt 1 (generation 1 -> 2) before releasing ownership"
        );

        // A new attempt takes ownership and completes.
        match runner.run(&id).unwrap() {
            RunOutcome::Finished(j) => assert_eq!(j.status, COMPLETE),
            other => panic!("second attempt should finish, got {other:?}"),
        }
        assert_eq!(store.get(&id).unwrap().result, Some(json!({"attempt": 2})));

        // The zombie wakes after the new attempt finished: every write is fenced.
        release.send(()).unwrap();
        let (gen, codes) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(gen, 1);
        assert_eq!(codes, vec![STALE_ATTEMPT, STALE_ATTEMPT]);

        let after = store.get(&id).unwrap();
        assert_eq!(after.status, COMPLETE);
        assert_eq!(
            after.result,
            Some(json!({"attempt": 2})),
            "zombie result must not land"
        );
        let stages: Vec<String> = store
            .events_after(&id, 0)
            .unwrap()
            .into_iter()
            .map(|e| e.stage)
            .collect();
        assert!(
            !stages.iter().any(|s| s == "late"),
            "zombie progress rejected: {stages:?}"
        );
    }

    #[test]
    fn stale_generation_rejected_at_store_level_for_every_write_kind() {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open(dir.path().join("jobs.db")).unwrap();
        let (job, _) = store.submit(&new_job()).unwrap();
        let id = job.job_id.clone();

        let (_, gen1) = store.begin_run_fenced(&id, true).unwrap().unwrap();
        assert_eq!(gen1, 1);
        let gen2 = store.fence(&id, gen1).unwrap();
        assert_eq!(gen2, 2);

        let art = dir.path().join("out.txt");
        std::fs::write(&art, b"x").unwrap();
        let e = JobError::new("x", "x");
        let stale = |r: JobResult<()>| r.unwrap_err().code;
        assert_eq!(
            stale(
                store
                    .transition_fenced(&id, gen1, &Transition::to(COMPLETE))
                    .map(|_| ())
            ),
            STALE_ATTEMPT
        );
        assert_eq!(
            stale(
                store
                    .set_ext_fenced(&id, gen1, &Default::default())
                    .map(|_| ())
            ),
            STALE_ATTEMPT
        );
        assert_eq!(
            stale(store.record_error_fenced(&id, gen1, &e)),
            STALE_ATTEMPT
        );
        assert_eq!(stale(store.refund_attempt_fenced(&id, gen1)), STALE_ATTEMPT);
        assert_eq!(
            stale(
                store
                    .add_event_fenced(&id, gen1, "s", None, None)
                    .map(|_| ())
            ),
            STALE_ATTEMPT
        );
        assert_eq!(
            stale(
                store
                    .add_artifact_fenced(&id, gen1, &art, "text/plain")
                    .map(|_| ())
            ),
            STALE_ATTEMPT
        );
        assert!(
            store.artifacts(&id).unwrap().is_empty(),
            "stale artifact not indexed"
        );
        assert_eq!(
            store.get(&id).unwrap().status,
            "running",
            "stale complete not applied"
        );

        // The current generation still writes.
        store
            .add_artifact_fenced(&id, gen2, &art, "text/plain")
            .unwrap();
        assert_eq!(store.artifacts(&id).unwrap().len(), 1);
    }

    #[test]
    fn generation_survives_restart_and_keeps_fencing_old_attempts() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jobs.db");
        let id = {
            let store = JobStore::open(&db).unwrap();
            let (job, _) = store.submit(&new_job()).unwrap();
            let (_, gen) = store.begin_run_fenced(&job.job_id, true).unwrap().unwrap();
            assert_eq!(gen, 1);
            assert_eq!(store.fence(&job.job_id, gen).unwrap(), 2);
            job.job_id
            // store dropped: simulates a crash after the fence committed
        };
        let reopened = JobStore::open(&db).unwrap();
        assert_eq!(
            reopened.generation(&id).unwrap(),
            2,
            "generation is durable"
        );
        let stale = reopened
            .transition_fenced(&id, 1, &Transition::to(COMPLETE))
            .unwrap_err();
        assert_eq!(
            stale.code, STALE_ATTEMPT,
            "pre-restart attempt stays fenced"
        );
        let (_, next) = reopened.begin_run_fenced(&id, true).unwrap().unwrap();
        assert_eq!(
            next, 3,
            "the next run continues from the durable generation"
        );
    }

    #[test]
    fn second_attempt_completes_under_the_current_generation() {
        let dir = tempfile::tempdir().unwrap();
        let (store, runner, _rx, _release) = rig(dir.path());
        // The first attempt stalls and is fenced; the second completes normally.
        let (job, _) = store.submit(&new_job()).unwrap();
        let id = job.job_id.clone();
        let _ = runner.run(&id).unwrap();
        let finished = runner.run(&id).unwrap();
        let RunOutcome::Finished(j) = finished else {
            panic!("expected finished");
        };
        assert_eq!(j.status, COMPLETE);
        assert_eq!(
            store.generation(&id).unwrap(),
            3,
            "run 2 began at 3 after the fence"
        );
        let events = store.events_after(&id, 0).unwrap();
        assert!(
            events.iter().any(|e| e.stage == "work" && e.attempt == 2),
            "current attempt's progress is stored"
        );
    }
}

#[cfg(all(test, feature = "store"))]
mod handler_outcome_tests {
    // `HandlerOutcome`: a handler that already settled its job (or handed it on) owns the outcome,
    // and the runner writes nothing more for it.

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use crate::rusqlite::Connection;
    use crate::{
        Event, EventSink, ExtColumn, HandlerOutcome, Job, JobControl, JobError, JobHandler,
        JobLocks, JobRecord, JobResult, JobStore, NewJob, PoolConfig, Recovery, RunOutcome, Runner,
        Staged, StagedHandler, StagedPool, StatusModel, StoreConfig, StoreHook, SubmitOptions,
        Transition, COMPLETE, FAILED, HANDLER_UNSETTLED, RUNNING,
    };
    use serde_json::{json, Value};

    const WAIT: Duration = Duration::from_secs(30);

    fn new_job(mode: &str) -> NewJob {
        NewJob {
            request_id: None,
            kind: "outcome".into(),
            request: json!({"mode": mode}),
        }
    }

    /// Counts every status change the store hook sees.
    #[derive(Default)]
    struct Moves {
        n: AtomicUsize,
    }

    impl StoreHook for Moves {
        fn on_transition(&self, _c: &Connection, _b: &JobRecord, _a: &JobRecord) -> JobResult<()> {
            self.n.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn held_config(moves: Arc<Moves>) -> StoreConfig {
        StoreConfig::new()
            .column(ExtColumn::text("provider_job_id"))
            .external_id("provider_job_id")
            .statuses(
                StatusModel::new("queued", ["queued", "running", "held"])
                    .allow("queued", "running")
                    .hold("held")
                    .run_status(Some("running")),
            )
            .hook(moves)
    }

    struct Rig {
        _dir: tempfile::TempDir,
        store: Arc<JobStore>,
        locks: JobLocks,
        moves: Arc<Moves>,
        events: Arc<Mutex<Vec<Event>>>,
        sink: EventSink,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let moves = Arc::new(Moves::default());
        let store = Arc::new(
            JobStore::open_configured(dir.path().join("jobs.db"), held_config(moves.clone()))
                .unwrap(),
        );
        let locks = JobLocks::new(dir.path().join("locks"));
        let events: Arc<Mutex<Vec<Event>>> = Arc::default();
        let seen = events.clone();
        let sink: EventSink = Arc::new(move |ev: &Event| seen.lock().unwrap().push(ev.clone()));
        Rig {
            _dir: dir,
            store,
            locks,
            moves,
            events,
            sink,
        }
    }

    impl Rig {
        fn runner(&self, handler: Arc<dyn JobHandler>) -> Runner {
            Runner::new(self.store.clone(), self.locks.clone(), handler)
                .with_sink(self.sink.clone())
        }
        fn stages(&self) -> Vec<String> {
            self.events
                .lock()
                .unwrap()
                .iter()
                .map(|e| e.stage.clone())
                .collect()
        }
    }

    /// A handler that settles its own jobs, or hands them on, as the request says.
    struct Owns;

    impl JobHandler for Owns {
        fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            Err(JobError::new("unused", "the runner calls run_outcome"))
        }

        fn run_outcome(&self, job: &Job, ctl: &Arc<JobControl>) -> JobResult<HandlerOutcome> {
            match job.request["mode"].as_str().unwrap_or("") {
                "complete" => {
                    let t = Transition::to(COMPLETE)
                        .result(json!({"by": "handler"}))
                        .error(None);
                    ctl.transition(&t)?;
                    Ok(HandlerOutcome::Settled)
                }
                "fail" => {
                    let t = Transition::to(FAILED).error(Some(
                    json!({"code": "mine", "message": "the handler failed it", "retryable": false}),
                ));
                    ctl.transition(&t)?;
                    Ok(HandlerOutcome::Settled)
                }
                "settle_then_error" => {
                    let t = Transition::to(COMPLETE).result(json!({"by": "handler"}));
                    ctl.transition(&t.error(None))?;
                    Err(JobError::new("late", "an error after the job was settled"))
                }
                "lie" => Ok(HandlerOutcome::Settled),
                "pending" => Ok(HandlerOutcome::Pending(
                    "waiting for the provider callback".into(),
                )),
                "hold" => {
                    ctl.store().hold_submission_fenced(
                        &job.job_id,
                        ctl.generation(),
                        &JobError::new("outcome_unknown", "may have been sent"),
                        "held",
                    )?;
                    Ok(HandlerOutcome::Pending("held for an operator".into()))
                }
                "hold_then_settled" => {
                    ctl.store().hold_submission_fenced(
                        &job.job_id,
                        ctl.generation(),
                        &JobError::new("outcome_unknown", "may have been sent"),
                        "held",
                    )?;
                    Ok(HandlerOutcome::Settled)
                }
                _ => Ok(HandlerOutcome::Done(json!({"by": "runner"}))),
            }
        }
    }

    fn submit(rig: &Rig, mode: &str) -> String {
        rig.store.submit(&new_job(mode)).unwrap().0.job_id
    }

    #[test]
    fn a_handler_settled_job_gets_no_second_write() {
        let rig = rig();
        let id = submit(&rig, "complete");
        let runner = rig.runner(Arc::new(Owns));

        let RunOutcome::Finished(job) = runner.run(&id).unwrap() else {
            panic!("expected Finished");
        };
        assert_eq!(job.status, COMPLETE);
        let row = rig.store.get(&id).unwrap();
        assert_eq!(row.status, COMPLETE);
        assert_eq!(
            row.result,
            Some(json!({"by": "handler"})),
            "the handler's result stands; the runner wrote none"
        );
        assert!(row.error.is_none());

        // queued -> running (the runner) and running -> complete (the handler): nothing else moved.
        assert_eq!(rig.moves.n.load(Ordering::SeqCst), 2);

        // One lifecycle event for the terminal state, with its own reason; no FAILED, no second one.
        assert_eq!(rig.stages(), vec!["started", "complete"]);
        let stored = rig.store.events_after(&id, 0).unwrap();
        let stored: Vec<(&str, Option<&str>)> = stored
            .iter()
            .map(|e| (e.stage.as_str(), e.message.as_deref()))
            .collect();
        assert_eq!(
            stored,
            vec![("started", None), ("complete", Some("settled by handler"))]
        );
        // The claim is released.
        assert!(rig.locks.try_lock(&id).unwrap().is_some());
    }

    #[test]
    fn a_handler_failure_is_not_overwritten_by_the_runner() {
        let rig = rig();
        let id = submit(&rig, "fail");
        let runner = rig.runner(Arc::new(Owns));

        let RunOutcome::Finished(job) = runner.run(&id).unwrap() else {
            panic!("expected Finished");
        };
        assert_eq!(job.status, FAILED);
        let row = rig.store.get(&id).unwrap();
        assert_eq!(row.error.as_ref().unwrap()["code"], "mine");
        assert_eq!(rig.moves.n.load(Ordering::SeqCst), 2);
        assert_eq!(rig.stages(), vec!["started", "failed"]);
    }

    #[test]
    fn an_error_after_the_handler_settled_the_job_changes_nothing() {
        let rig = rig();
        let id = submit(&rig, "settle_then_error");
        let runner = rig.runner(Arc::new(Owns));

        let RunOutcome::Finished(job) = runner.run(&id).unwrap() else {
            panic!("expected Finished");
        };
        assert_eq!(job.status, COMPLETE);
        let row = rig.store.get(&id).unwrap();
        assert_eq!(row.result, Some(json!({"by": "handler"})));
        assert!(row.error.is_none(), "no FAILED over a settled job");
        assert_eq!(rig.moves.n.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn settled_but_not_terminal_is_a_typed_handler_bug() {
        let rig = rig();
        let id = submit(&rig, "lie");
        let runner = rig.runner(Arc::new(Owns));

        let RunOutcome::Finished(job) = runner.run(&id).unwrap() else {
            panic!("expected Finished");
        };
        assert_eq!(job.status, FAILED);
        let row = rig.store.get(&id).unwrap();
        assert_eq!(row.status, FAILED);
        assert_eq!(row.error.as_ref().unwrap()["code"], HANDLER_UNSETTLED);
        assert!(row.error.as_ref().unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("still running"));
        assert_eq!(rig.stages(), vec!["started", "failed"]);
        // Nothing is left running with no owner.
        assert!(rig.store.non_terminal_ids().unwrap().is_empty());
    }

    #[test]
    fn pending_writes_nothing_and_releases_the_claim() {
        let rig = rig();
        let id = submit(&rig, "pending");
        let runner = rig.runner(Arc::new(Owns));

        let RunOutcome::Paused(job) = runner.run(&id).unwrap() else {
            panic!("expected Paused");
        };
        assert_eq!(
            job.status, RUNNING,
            "the row is exactly as the handler left it"
        );
        let row = rig.store.get(&id).unwrap();
        assert_eq!(row.status, RUNNING);
        assert!(row.error.is_none() && row.result.is_none());
        assert_eq!(
            rig.moves.n.load(Ordering::SeqCst),
            1,
            "only queued -> running"
        );
        let stored = rig.store.events_after(&id, 0).unwrap();
        let last = stored.last().unwrap();
        assert_eq!(last.stage, "paused");
        assert_eq!(
            last.message.as_deref(),
            Some("pending: waiting for the provider callback")
        );
        assert!(rig.locks.try_lock(&id).unwrap().is_some(), "claim released");
        // A job that is not held stays recoverable: a polling handler resumes through recovery.
        assert_eq!(runner.recoverable_ids().unwrap(), vec![id.clone()]);

        // The callback settles it later; that is the only terminal write.
        rig.store.complete(&id, &json!({"by": "callback"})).unwrap();
        assert_eq!(rig.store.get(&id).unwrap().status, COMPLETE);
    }

    #[test]
    fn pending_in_a_held_status_waits_for_resolve() {
        let rig = rig();
        let id = submit(&rig, "hold");
        let runner = rig.runner(Arc::new(Owns));

        let RunOutcome::Paused(job) = runner.run(&id).unwrap() else {
            panic!("expected Paused");
        };
        assert_eq!(job.status, "held");
        assert_eq!(rig.store.get(&id).unwrap().status, "held");
        assert!(runner.recoverable_ids().unwrap().is_empty());
        assert!(matches!(
            runner.run(&id).unwrap(),
            RunOutcome::Paused(j) if j.status == "held"
        ));

        // A handler that says "settled" about a row it parked is understood as pending, not failed.
        let id2 = submit(&rig, "hold_then_settled");
        let RunOutcome::Paused(job) = runner.run(&id2).unwrap() else {
            panic!("expected Paused");
        };
        assert_eq!(job.status, "held");
    }

    #[test]
    fn a_never_job_cannot_be_pending_outside_a_held_status() {
        let rig = rig();
        let id = rig
            .store
            .submit_with(
                &new_job("pending"),
                &Default::default(),
                &SubmitOptions::new().recovery(Recovery::Never),
            )
            .unwrap()
            .record
            .job
            .job_id;
        let runner = rig.runner(Arc::new(Owns));

        // Recovery would fail it as `interrupted` and lose the pending outcome: failed up front.
        let RunOutcome::Finished(job) = runner.run(&id).unwrap() else {
            panic!("expected Finished");
        };
        assert_eq!(job.status, FAILED);
        assert_eq!(
            rig.store.get(&id).unwrap().error.as_ref().unwrap()["code"],
            HANDLER_UNSETTLED
        );
    }

    /// Implements only `run`: nothing about it changes.
    struct Plain;

    impl JobHandler for Plain {
        fn run(&self, job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            match job.request["mode"].as_str() {
                Some("error") => Err(JobError::new("boom", "this one fails")),
                _ => Ok(json!({"by": "runner"})),
            }
        }
    }

    #[test]
    fn existing_handlers_behave_as_before() {
        let rig = rig();
        let ok = submit(&rig, "ok");
        let bad = submit(&rig, "error");
        let runner = rig.runner(Arc::new(Plain));

        let RunOutcome::Finished(done) = runner.run(&ok).unwrap() else {
            panic!("expected Finished");
        };
        assert_eq!(done.status, COMPLETE);
        assert_eq!(done.result, Some(json!({"by": "runner"})));
        let RunOutcome::Finished(failed) = runner.run(&bad).unwrap() else {
            panic!("expected Finished");
        };
        assert_eq!(failed.status, FAILED);
        assert_eq!(failed.error.as_ref().unwrap()["code"], "boom");
        assert_eq!(
            rig.stages(),
            vec!["started", "complete", "started", "failed"]
        );
    }

    /// Settles in `prepare` or in `compute`, as the request says.
    struct StagedOwns;

    impl StagedHandler for StagedOwns {
        type Prepared = ();
        type Lane = ();

        fn new_lane(&self) {}

        fn prepare(&self, job: &Job, ctl: &JobControl) -> JobResult<Staged<()>> {
            if job.request["mode"] == "prepare" {
                ctl.transition(&Transition::to(COMPLETE).result(json!({"in": "prepare"})))?;
                Ok(Staged::Handled(HandlerOutcome::Settled))
            } else {
                Ok(Staged::Compute(()))
            }
        }

        fn compute(
            &self,
            _lane: &mut (),
            _job: &Job,
            _work: (),
            _ctl: &JobControl,
        ) -> JobResult<Value> {
            Err(JobError::new("unused", "the lane calls compute_outcome"))
        }

        fn compute_outcome(
            &self,
            _lane: &mut (),
            job: &Job,
            _work: (),
            ctl: &JobControl,
        ) -> JobResult<HandlerOutcome> {
            ctl.transition(&Transition::to(COMPLETE).result(json!({"in": "compute"})))?;
            assert_eq!(job.request["mode"], "compute");
            Ok(HandlerOutcome::Settled)
        }
    }

    #[test]
    fn the_staged_pool_carries_handler_owned_outcomes() {
        let rig = rig();
        let (tx, rx) = mpsc::channel::<(String, JobResult<RunOutcome>)>();
        let tx = Mutex::new(tx);
        let pool = StagedPool::start(
            rig.store.clone(),
            rig.locks.clone(),
            Arc::new(StagedOwns),
            PoolConfig::new(|| 2).on_outcome(Arc::new(
                move |id: &str, res: JobResult<RunOutcome>| {
                    let _ = tx.lock().unwrap().send((id.to_string(), res));
                },
            )),
            |runner| runner,
        )
        .unwrap();

        let a = submit(&rig, "prepare");
        let b = submit(&rig, "compute");
        pool.enqueue(&a).unwrap();
        pool.enqueue(&b).unwrap();
        for _ in 0..2 {
            let (id, res) = rx.recv_timeout(WAIT).expect("an outcome");
            let RunOutcome::Finished(job) = res.unwrap() else {
                panic!("expected Finished for {id}");
            };
            assert_eq!(job.status, COMPLETE, "{id}");
        }
        pool.shutdown();
        assert_eq!(
            rig.store.get(&a).unwrap().result,
            Some(json!({"in": "prepare"}))
        );
        assert_eq!(
            rig.store.get(&b).unwrap().result,
            Some(json!({"in": "compute"}))
        );
        // Per job: queued -> running, running -> complete. No runner write on top.
        assert_eq!(rig.moves.n.load(Ordering::SeqCst), 4);
    }
}

/// Per-job lock files do not outlive the job: the runner removes `<id>.lock` once the job is
/// terminal, and `JobLocks::remove` / `JobLocks::sweep` / `Runner::sweep_job_locks` clear what
/// crashed runs and older versions left behind. Lock files live in a temporary directory.
#[cfg(test)]
mod restored_lock_cleanup_tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use crate::{
        Job, JobControl, JobError, JobHandler, JobLocks, JobResult, JobStore, NewJob, RunOutcome,
        Runner, StoreConfig,
    };
    use serde_json::{json, Value};

    struct Probe {
        locks_dir: PathBuf,
        fail: bool,
        saw_lock_while_running: AtomicBool,
    }

    impl JobHandler for Probe {
        fn run(&self, job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            if self.locks_dir.join(format!("{}.lock", job.job_id)).exists() {
                self.saw_lock_while_running.store(true, Ordering::SeqCst);
            }
            if self.fail {
                return Err(JobError::new("boom", "handler failed"));
            }
            Ok(json!({}))
        }
    }

    fn new_job() -> NewJob {
        NewJob {
            request_id: None,
            kind: "k".into(),
            request: json!({}),
        }
    }

    struct Rig {
        _dir: tempfile::TempDir,
        locks_dir: PathBuf,
        store: Arc<JobStore>,
        locks: JobLocks,
        handler: Arc<Probe>,
        runner: Runner,
    }

    fn rig(fail: bool) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().to_path_buf();
        let locks_dir = base.join("locks");
        let store =
            Arc::new(JobStore::open_configured(base.join("jobs.db"), StoreConfig::new()).unwrap());
        let locks = JobLocks::new(&locks_dir);
        let handler = Arc::new(Probe {
            locks_dir: locks_dir.clone(),
            fail,
            saw_lock_while_running: AtomicBool::new(false),
        });
        let runner = Runner::new(store.clone(), locks.clone(), handler.clone());
        Rig {
            _dir: dir,
            locks_dir,
            store,
            locks,
            handler,
            runner,
        }
    }

    fn lock_files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = match std::fs::read_dir(dir) {
            Ok(rd) => rd
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        names
    }

    #[test]
    fn a_completed_job_leaves_no_lock_file() {
        let rig = rig(false);
        let id = rig.store.submit(&new_job()).unwrap().0.job_id;
        match rig.runner.run(&id).unwrap() {
            RunOutcome::Finished(job) => assert_eq!(job.status, "complete"),
            other => panic!("expected the job to finish, got {other:?}"),
        }
        assert!(
            rig.handler.saw_lock_while_running.load(Ordering::SeqCst),
            "the lock exists while the handler runs"
        );
        assert_eq!(lock_files(&rig.locks_dir), Vec::<String>::new());
    }

    #[test]
    fn a_failed_job_leaves_no_lock_file() {
        let rig = rig(true);
        let id = rig.store.submit(&new_job()).unwrap().0.job_id;
        match rig.runner.run(&id).unwrap() {
            RunOutcome::Finished(job) => assert_eq!(job.status, "failed"),
            other => panic!("expected the job to finish, got {other:?}"),
        }
        assert_eq!(lock_files(&rig.locks_dir), Vec::<String>::new());
    }

    #[test]
    fn remove_deletes_a_free_lock_file_and_never_a_held_one() {
        let dir = tempfile::tempdir().unwrap();
        let locks = JobLocks::new(dir.path().join("locks"));

        // Nothing there yet.
        assert!(!locks.remove("job-1").unwrap());

        drop(locks.try_lock("job-1").unwrap().unwrap());
        assert_eq!(lock_files(&dir.path().join("locks")), vec!["job-1.lock"]);
        assert!(locks.remove("job-1").unwrap());
        assert!(lock_files(&dir.path().join("locks")).is_empty());

        let held = locks.try_lock("job-2").unwrap().unwrap();
        assert!(
            !locks.remove("job-2").unwrap(),
            "a held lock is not removed"
        );
        assert!(locks.try_lock("job-2").unwrap().is_none(), "still held");
        drop(held);
        assert!(locks.remove("job-2").unwrap());

        // An id that cannot be a lock name is refused like try_lock refuses it.
        assert!(locks.remove("../x").is_err());
    }

    #[test]
    fn a_lock_can_be_taken_again_after_its_file_was_removed() {
        let dir = tempfile::tempdir().unwrap();
        let locks = JobLocks::new(dir.path().join("locks"));
        drop(locks.try_lock("job-1").unwrap().unwrap());
        assert!(locks.remove("job-1").unwrap());
        let again = locks.try_lock("job-1").unwrap();
        assert!(again.is_some());
        assert!(locks.try_lock("job-1").unwrap().is_none());
    }

    #[test]
    fn sweep_removes_only_unheld_files_the_predicate_rejects() {
        let dir = tempfile::tempdir().unwrap();
        let locks_dir = dir.path().join("locks");
        let locks = JobLocks::new(&locks_dir);
        for id in ["live", "gone-a", "gone-b"] {
            drop(locks.try_lock(id).unwrap().unwrap());
        }
        let held = locks.try_lock("gone-held").unwrap().unwrap();
        std::fs::write(locks_dir.join("notes.txt"), "keep").unwrap();

        let removed = locks.sweep(|id| id == "live").unwrap();
        assert_eq!(removed, vec!["gone-a".to_string(), "gone-b".to_string()]);
        let left = lock_files(&locks_dir);
        assert!(left.contains(&"live.lock".to_string()));
        assert!(left.contains(&"gone-held.lock".to_string()));
        assert!(left.contains(&"notes.txt".to_string()));
        assert!(!left.contains(&"gone-a.lock".to_string()));
        drop(held);
    }

    #[test]
    fn sweep_of_a_missing_directory_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let locks = JobLocks::new(dir.path().join("never-created"));
        assert!(locks.sweep(|_| false).unwrap().is_empty());
    }

    #[test]
    fn runner_sweep_job_locks_keeps_queued_jobs_and_clears_finished_and_unknown_ones() {
        let rig = rig(false);
        let queued = rig.store.submit(&new_job()).unwrap().0.job_id;
        let finished = rig.store.submit(&new_job()).unwrap().0.job_id;
        rig.store.complete(&finished, &json!({})).unwrap();
        for id in [queued.as_str(), finished.as_str(), "unknown-job"] {
            drop(rig.locks.try_lock(id).unwrap().unwrap());
        }

        let mut removed = rig.runner.sweep_job_locks().unwrap();
        removed.sort();
        let mut want = vec![finished.clone(), "unknown-job".to_string()];
        want.sort();
        assert_eq!(removed, want);
        assert_eq!(lock_files(&rig.locks_dir), vec![format!("{queued}.lock")]);
    }
}

/// Per-job recovery class (`Recovery::Never`): a job that began an attempt and then lost its
/// runner (crash, lost lock) is failed with `interrupted` and is never handed to a handler again.
/// The crash case re-runs this test binary as a child process; the rows live in a temporary
/// directory.
#[cfg(test)]
mod restored_recovery_tests {
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use crate::{
        Job, JobControl, JobError, JobHandler, JobLocks, JobResult, JobStore, NewJob, Recovery,
        RunOutcome, Runner, StoreConfig, SubmitOptions, FAILED, INTERRUPTED,
    };
    use serde_json::{json, Value};

    const CHILD_DIR: &str = "RIGHTKIT_JOBS_TEST_CRASH_DIR";
    const CHILD_ID: &str = "RIGHTKIT_JOBS_TEST_CRASH_ID";
    /// The test path of [`crash_child_entry`] within this test binary, for `--exact`.
    const CHILD_TEST: &str = "runner::restored_recovery_tests::crash_child_entry";

    fn new_job() -> NewJob {
        NewJob {
            request_id: None,
            kind: "uninstall".into(),
            request: json!({"app": "x"}),
        }
    }

    struct Counter {
        calls: AtomicUsize,
    }

    impl Counter {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                calls: AtomicUsize::new(0),
            })
        }
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl JobHandler for Counter {
        fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"ran": true}))
        }
    }

    /// Records the kind of every job handed to it.
    struct KindLog(std::sync::Mutex<Vec<String>>);

    impl JobHandler for KindLog {
        fn run(&self, job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            self.0.lock().unwrap().push(job.kind.clone());
            Ok(json!({"ran": true}))
        }
    }

    struct Retrying(AtomicUsize);

    impl JobHandler for Retrying {
        fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(JobError::retryable("net_down", "network went away"))
        }
    }

    /// Appends one line per handler call, then dies without finishing (a crash).
    struct Crasher(std::path::PathBuf);

    impl JobHandler for Crasher {
        fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.0)
                .unwrap();
            writeln!(f, "call").unwrap();
            f.sync_all().unwrap();
            std::process::abort();
        }
    }

    #[test]
    fn crash_child_entry() {
        let (Ok(dir), Ok(id)) = (std::env::var(CHILD_DIR), std::env::var(CHILD_ID)) else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let store = Arc::new(JobStore::open(dir.join("jobs.db")).unwrap());
        let runner = Runner::new(
            store,
            JobLocks::new(dir.join("locks")),
            Arc::new(Crasher(dir.join("calls.log"))),
        );
        let _ = runner.run(&id);
    }

    fn rig(dir: &std::path::Path) -> (Arc<JobStore>, JobLocks) {
        (
            Arc::new(JobStore::open(dir.join("jobs.db")).unwrap()),
            JobLocks::new(dir.join("locks")),
        )
    }

    fn submit(store: &JobStore, recovery: Recovery) -> String {
        store
            .submit_with(
                &new_job(),
                &Default::default(),
                &SubmitOptions::new().recovery(recovery),
            )
            .unwrap()
            .record
            .job
            .job_id
    }

    /// What the runner does at the start of an attempt; dropping it models a crash with the lock
    /// free.
    fn start_and_lose(store: &JobStore, id: &str) {
        store.begin_run_fenced(id, true).unwrap().unwrap();
    }

    fn error_code(job: &Job) -> Option<String> {
        job.error.as_ref()?["code"].as_str().map(String::from)
    }

    #[test]
    fn never_job_is_not_rerun_after_a_real_process_crash() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let id = submit(&store, Recovery::Never);
        drop(store);

        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
            .env(CHILD_DIR, dir.path())
            .env(CHILD_ID, &id)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success(), "the child must have crashed");
        let log = std::fs::read_to_string(dir.path().join("calls.log")).unwrap();
        assert_eq!(log.lines().count(), 1, "the handler ran once in the child");

        // New process: reopen, resume.
        let store = Arc::new(JobStore::open(dir.path().join("jobs.db")).unwrap());
        assert_eq!(
            store.recovery(&id).unwrap(),
            Recovery::Never,
            "class is persisted"
        );
        let counter = Counter::new();
        let runner = Runner::new(store.clone(), locks, counter.clone());
        let outcomes = runner.resume_recoverable().unwrap();

        assert_eq!(
            counter.calls(),
            0,
            "a Never job is never handed to a handler again"
        );
        assert_eq!(outcomes.len(), 1);
        let RunOutcome::Finished(job) = &outcomes[0] else {
            panic!("expected a terminal outcome, got {:?}", outcomes[0]);
        };
        assert_eq!(job.status, FAILED);
        assert_eq!(error_code(job).as_deref(), Some(INTERRUPTED));
        assert!(store
            .events_after(&id, 0)
            .unwrap()
            .iter()
            .any(|e| e.stage == "interrupted"));

        // A second pass and an explicit run both leave it alone.
        assert!(runner.resume_recoverable().unwrap().is_empty());
        assert!(matches!(runner.run(&id).unwrap(), RunOutcome::Finished(_)));
        assert_eq!(counter.calls(), 0);
    }

    #[test]
    fn recoverable_ids_interrupts_never_jobs_and_lists_resume_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let never = submit(&store, Recovery::Never);
        let resume = submit(&store, Recovery::Resume);
        start_and_lose(&store, &never);
        start_and_lose(&store, &resume);

        let runner = Runner::new(store.clone(), locks, Counter::new());
        assert_eq!(runner.recoverable_ids().unwrap(), vec![resume.clone()]);
        let job = store.get(&never).unwrap();
        assert_eq!(job.status, FAILED);
        assert_eq!(error_code(&job).as_deref(), Some(INTERRUPTED));
        assert!(!store.get(&resume).unwrap().is_terminal());
    }

    #[test]
    fn run_refuses_a_started_never_job() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let id = submit(&store, Recovery::Never);
        start_and_lose(&store, &id);
        let counter = Counter::new();
        let runner = Runner::new(store.clone(), locks, counter.clone());

        let RunOutcome::Finished(job) = runner.run(&id).unwrap() else {
            panic!("run must end terminal");
        };
        assert_eq!(job.status, FAILED);
        assert_eq!(error_code(&job).as_deref(), Some(INTERRUPTED));
        assert_eq!(counter.calls(), 0);
        assert_eq!(store.get(&id).unwrap().attempts, 1, "no attempt was spent");
    }

    #[test]
    fn never_job_that_never_started_still_runs_once() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let id = submit(&store, Recovery::Never);
        let counter = Counter::new();
        let runner = Runner::new(store.clone(), locks, counter.clone());
        assert_eq!(runner.recoverable_ids().unwrap(), vec![id.clone()]);
        let out = runner.resume_recoverable().unwrap();
        assert_eq!(counter.calls(), 1);
        assert!(matches!(&out[0], RunOutcome::Finished(j) if j.status == "complete"));
    }

    #[test]
    fn never_job_does_not_pause_on_a_retryable_error() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let id = submit(&store, Recovery::Never);
        let handler = Arc::new(Retrying(AtomicUsize::new(0)));
        let runner = Runner::new(store.clone(), locks, handler.clone());

        let RunOutcome::Finished(job) = runner.run(&id).unwrap() else {
            panic!("a Never job must not pause after its handler ran");
        };
        assert_eq!(job.status, FAILED);
        assert_eq!(error_code(&job).as_deref(), Some(INTERRUPTED));
        assert!(job.error.as_ref().unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("net_down"));
        assert!(runner.resume_recoverable().unwrap().is_empty());
        assert_eq!(handler.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn default_class_resumes_exactly_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let (job, _) = store.submit(&new_job()).unwrap();
        assert_eq!(store.recovery(&job.job_id).unwrap(), Recovery::Resume);
        start_and_lose(&store, &job.job_id);
        let counter = Counter::new();
        let runner = Runner::new(store.clone(), locks, counter.clone());
        assert_eq!(runner.recoverable_ids().unwrap(), vec![job.job_id.clone()]);
        runner.resume_recoverable().unwrap();
        assert_eq!(counter.calls(), 1);
    }

    #[test]
    fn rows_written_by_0_2_7_read_as_resume() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jobs.db");
        {
            let conn = crate::rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE jobs (
  job_id TEXT PRIMARY KEY, request_id TEXT UNIQUE, kind TEXT NOT NULL,
  request_json TEXT NOT NULL, status TEXT NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
  error_json TEXT, result_json TEXT, acked_by TEXT, acked_at TEXT,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL, attempt_gen INTEGER NOT NULL DEFAULT 0);
INSERT INTO jobs (job_id, kind, request_json, status, attempts, created_at, updated_at, attempt_gen)
  VALUES ('old-1', 'k', '{}', 'running', 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', 1);",
            )
            .unwrap();
        }
        let store = Arc::new(JobStore::open(&path).unwrap());
        assert!(
            store.adoption().added_columns.is_empty(),
            "the app's jobs table is not altered: the class lives in a crate-owned side table"
        );
        assert_eq!(store.recovery("old-1").unwrap(), Recovery::Resume);
        let counter = Counter::new();
        let runner = Runner::new(
            store,
            JobLocks::new(dir.path().join("locks")),
            counter.clone(),
        );
        runner.resume_recoverable().unwrap();
        assert_eq!(
            counter.calls(),
            1,
            "an old started row is resumed, as in 0.2.7"
        );
    }

    #[test]
    fn deduplicated_submit_keeps_the_original_class() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = rig(dir.path());
        let n = NewJob {
            request_id: Some("r1".into()),
            kind: "k".into(),
            request: json!({}),
        };
        let a = store
            .submit_with(
                &n,
                &Default::default(),
                &SubmitOptions::new().recovery(Recovery::Never),
            )
            .unwrap();
        let b = store
            .submit_with(&n, &Default::default(), &SubmitOptions::new())
            .unwrap();
        assert!(b.deduplicated);
        assert_eq!(a.record.job.job_id, b.record.job.job_id);
        assert_eq!(
            store.recovery(&a.record.job.job_id).unwrap(),
            Recovery::Never
        );
    }

    #[test]
    fn a_kind_class_applies_to_jobs_of_that_kind_only() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = StoreConfig::default().recovery_for_kind("uninstall", Recovery::Never);
        assert_eq!(cfg.kind_recovery("uninstall"), Some(Recovery::Never));
        assert_eq!(cfg.kind_recovery("sync"), None);
        let store = JobStore::open_configured(dir.path().join("jobs.db"), cfg).unwrap();
        let submit_kind = |kind: &str, opts: &SubmitOptions| {
            let n = NewJob {
                request_id: None,
                kind: kind.into(),
                request: json!({}),
            };
            store
                .submit_with(&n, &Default::default(), opts)
                .unwrap()
                .record
                .job
                .job_id
        };
        let named = submit_kind("uninstall", &SubmitOptions::new());
        let other = submit_kind("sync", &SubmitOptions::new());
        assert_eq!(store.recovery(&named).unwrap(), Recovery::Never);
        assert_eq!(store.recovery(&other).unwrap(), Recovery::Resume);

        // The class does the work: a started job of the named kind is failed, not re-run. The
        // queued job of the other kind is recoverable and does run, so the handler must see that
        // kind and only that kind.
        start_and_lose(&store, &named);
        let store = Arc::new(store);
        let log = Arc::new(KindLog(std::sync::Mutex::new(Vec::new())));
        let runner = Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            log.clone(),
        );
        runner.resume_recoverable().unwrap();
        assert_eq!(
            *log.0.lock().unwrap(),
            vec!["sync".to_string()],
            "the named kind is never handed to a handler; the other kind is"
        );
        let job = store.get(&named).unwrap();
        assert_eq!(job.status, FAILED);
        assert_eq!(error_code(&job).as_deref(), Some(INTERRUPTED));
    }
}

/// Resume without all-or-nothing, the claimed-path sweep's symlink rule, held jobs, and the
/// cancel/late-error race. Jobs and directories live in a temporary directory.
#[cfg(test)]
mod restored_resume_sweep_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use crate::rusqlite::Connection;
    use crate::{
        ExtColumn, Job, JobControl, JobError, JobHandler, JobLocks, JobRecord, JobResult, JobStore,
        NewJob, Recovery, RunOutcome, Runner, StatusModel, StoreConfig, StoreHook, SubmitOptions,
        CANCELLED, FAILED,
    };
    use serde_json::{json, Value};

    fn new_job(kind: &str) -> NewJob {
        NewJob {
            request_id: None,
            kind: kind.into(),
            request: json!({}),
        }
    }

    fn rig(dir: &std::path::Path) -> (Arc<JobStore>, JobLocks) {
        (
            Arc::new(JobStore::open(dir.join("jobs.db")).unwrap()),
            JobLocks::new(dir.join("locks")),
        )
    }

    fn submit(store: &JobStore, kind: &str) -> String {
        store.submit(&new_job(kind)).unwrap().0.job_id
    }

    /// Fails the job kinds named `bad`, completes the rest; counts every call.
    struct Picky {
        calls: AtomicUsize,
    }

    impl JobHandler for Picky {
        fn run(&self, job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if job.kind == "bad" {
                Err(JobError::new("boom", "this one fails"))
            } else {
                Ok(json!({"ok": true}))
            }
        }
    }

    #[test]
    fn one_failing_job_does_not_stop_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let ids = [
            submit(&store, "good"),
            submit(&store, "bad"),
            submit(&store, "good"),
        ];
        let handler = Arc::new(Picky {
            calls: AtomicUsize::new(0),
        });
        let runner = Runner::new(store.clone(), locks, handler.clone());

        let results = runner.resume_recoverable_each().unwrap();
        assert_eq!(handler.calls.load(Ordering::SeqCst), 3);
        let got: Vec<&str> = results.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(got, ids.iter().map(String::as_str).collect::<Vec<_>>());
        for (id, r) in &results {
            let outcome = r.as_ref().unwrap();
            let job = outcome.job().unwrap();
            assert_eq!(&job.job_id, id);
            let want = if id == &ids[1] { FAILED } else { "complete" };
            assert_eq!(job.status, want);
        }
        assert!(runner.recoverable_ids().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn sweep_never_follows_a_symlink_out_of_root() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("precious.txt"), b"keep").unwrap();
        let root = dir.path().join("scratch");
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let runner = Runner::new(
            store,
            locks,
            Arc::new(Picky {
                calls: AtomicUsize::new(0),
            }),
        );

        let removed = runner.sweep_unclaimed(&root).unwrap();
        assert!(removed.is_empty());
        assert!(outside.join("precious.txt").exists());
        assert!(root.join("link").exists());
    }

    fn held_config() -> StoreConfig {
        StoreConfig::new()
            .column(ExtColumn::text("provider_job_id"))
            .external_id("provider_job_id")
            .statuses(
                StatusModel::new("queued", ["queued", "running", "held"])
                    .allow("queued", "running")
                    .hold("held")
                    .run_status(Some("running")),
            )
    }

    #[test]
    fn held_job_is_not_recoverable() {
        let dir = tempfile::tempdir().unwrap();
        let store =
            Arc::new(JobStore::open_configured(dir.path().join("jobs.db"), held_config()).unwrap());
        let locks = JobLocks::new(dir.path().join("locks"));
        let held = submit(&store, "good");
        let plain = submit(&store, "good");
        store.begin_submission(&held, 3).unwrap().unwrap();
        store
            .hold_submission(
                &held,
                &JobError::new("outcome_unknown", "may have been sent"),
                "held",
            )
            .unwrap()
            .unwrap();
        assert_eq!(store.get(&held).unwrap().status, "held");

        let handler = Arc::new(Picky {
            calls: AtomicUsize::new(0),
        });
        let runner = Runner::new(store.clone(), locks, handler.clone());

        assert_eq!(runner.recoverable_ids().unwrap(), vec![plain.clone()]);
        let results = runner.resume_recoverable_each().unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, plain);
        assert_eq!(runner.resume_recoverable().unwrap().len(), 0);

        // An explicit run is refused with Paused and counts nothing.
        let attempts_before = store.get(&held).unwrap().attempts;
        match runner.run(&held).unwrap() {
            RunOutcome::Paused(job) => assert_eq!(job.status, "held"),
            other => panic!("expected Paused, got {other:?}"),
        }
        assert_eq!(
            handler.calls.load(Ordering::SeqCst),
            1,
            "only the plain job ran"
        );
        let after = store.get(&held).unwrap();
        assert_eq!(after.status, "held");
        assert_eq!(after.attempts, attempts_before);
    }

    /// Cancels its own job, then fails with an ordinary error.
    struct CancelThenFail;

    impl JobHandler for CancelThenFail {
        fn run(&self, job: &Job, ctl: &JobControl) -> JobResult<Value> {
            ctl.store().cancel(&job.job_id)?;
            Err(JobError::new("late", "failed after the cancel landed"))
        }
    }

    struct CancelThenRetryable;

    impl JobHandler for CancelThenRetryable {
        fn run(&self, job: &Job, ctl: &JobControl) -> JobResult<Value> {
            ctl.store().cancel(&job.job_id)?;
            Err(JobError::retryable("busy", "try later"))
        }
    }

    #[test]
    fn retryable_error_after_cancel_ends_cancelled_not_paused() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let id = submit(&store, "good");
        let runner = Runner::new(store.clone(), locks, Arc::new(CancelThenRetryable));
        match runner.run(&id).unwrap() {
            RunOutcome::Finished(job) => assert_eq!(job.status, CANCELLED),
            other => panic!("expected Finished, got {other:?}"),
        }
        assert_eq!(store.get(&id).unwrap().status, CANCELLED);
    }

    /// Always fails with a retryable error; `handoff` also makes the runner refund the attempt.
    struct Retryable {
        handoff: bool,
    }

    impl JobHandler for Retryable {
        fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            Err(if self.handoff {
                JobError::handoff()
            } else {
                JobError::retryable("busy", "try later")
            })
        }
    }

    /// Cancels the job inside the database when `event` happens, so the cancel lands at that
    /// exact point of the runner's settlement.
    fn cancel_when(dir: &std::path::Path, event: &str) {
        Connection::open(dir.join("jobs.db"))
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER cancel_now AFTER UPDATE OF {event}
                 BEGIN UPDATE jobs SET status = 'cancelled' WHERE rowid = NEW.rowid; END;"
            ))
            .unwrap();
    }

    fn assert_cancelled(store: &JobStore, id: &str, outcome: RunOutcome) {
        match outcome {
            RunOutcome::Finished(job) => assert_eq!(job.status, CANCELLED),
            other => panic!("expected Finished, got {other:?}"),
        }
        assert_eq!(store.get(id).unwrap().status, CANCELLED);
    }

    #[test]
    fn a_cancel_after_the_terminal_read_gets_no_error_and_no_pause() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let id = submit(&store, "good");
        // The handoff refund is the write between the terminal read and the error write.
        cancel_when(
            dir.path(),
            "attempts ON jobs WHEN NEW.attempts < OLD.attempts",
        );
        let runner = Runner::new(store.clone(), locks, Arc::new(Retryable { handoff: true }));
        let outcome = runner.run(&id).unwrap();
        assert_cancelled(&store, &id, outcome);
        assert!(store.get(&id).unwrap().error.is_none());
        let events = store.events_after(&id, 0).unwrap();
        assert!(events.iter().all(|e| e.stage != "paused"));
    }

    #[test]
    fn a_cancel_that_lands_with_the_pause_write_is_not_reported_paused() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let id = submit(&store, "good");
        cancel_when(
            dir.path(),
            "error_json ON jobs WHEN NEW.error_json IS NOT NULL",
        );
        let runner = Runner::new(store.clone(), locks, Arc::new(Retryable { handoff: false }));
        let outcome = runner.run(&id).unwrap();
        assert_cancelled(&store, &id, outcome);
    }

    /// Refuses every attempt with a retryable error, as a spend cap would.
    struct Capped;

    impl StoreHook for Capped {
        fn on_attempt(&self, _c: &Connection, _job: &JobRecord, _n: i64) -> JobResult<()> {
            Err(JobError::retryable("cap", "try later"))
        }
    }

    #[test]
    fn a_cancel_while_a_refused_start_pauses_is_not_reported_paused() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = StoreConfig::new().hook(Arc::new(Capped));
        let store = Arc::new(JobStore::open_configured(dir.path().join("jobs.db"), cfg).unwrap());
        let id = submit(&store, "good");
        cancel_when(
            dir.path(),
            "error_json ON jobs WHEN NEW.error_json IS NOT NULL",
        );
        let locks = JobLocks::new(dir.path().join("locks"));
        let runner = Runner::new(store.clone(), locks, Arc::new(Retryable { handoff: false }));
        let outcome = runner.run(&id).unwrap();
        assert_cancelled(&store, &id, outcome);
    }

    #[test]
    fn an_uncertain_job_cancelled_before_a_retryable_error_ends_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = StoreConfig::new().statuses(StatusModel::default().with_uncertain());
        let store = JobStore::open_configured(dir.path().join("jobs.db"), cfg).unwrap();
        let (store, locks) = (Arc::new(store), JobLocks::new(dir.path().join("locks")));
        let options = SubmitOptions::new().recovery(Recovery::Uncertain);
        let id = store
            .submit_with(&new_job("good"), &Default::default(), &options)
            .unwrap()
            .record
            .job
            .job_id;
        let runner = Runner::new(store.clone(), locks, Arc::new(CancelThenRetryable));
        let outcome = runner.run(&id).unwrap();
        assert_cancelled(&store, &id, outcome);
    }

    #[test]
    fn late_error_after_cancel_ends_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let (store, locks) = rig(dir.path());
        let id = submit(&store, "good");
        let runner = Runner::new(store.clone(), locks, Arc::new(CancelThenFail));

        match runner.run(&id).unwrap() {
            RunOutcome::Finished(job) => {
                assert_eq!(job.status, CANCELLED);
                assert_ne!(job.status, FAILED);
            }
            other => panic!("expected Finished, got {other:?}"),
        }
        assert_eq!(store.get(&id).unwrap().status, CANCELLED);
    }
}

/// A job's terminal event is announced once, from data the runner holds, and its row cannot be
/// pruned before that announcement has gone out. Also: the runner's implicit events can be turned
/// off. Databases live in a temporary directory.
#[cfg(all(test, feature = "store"))]
mod restored_terminal_announce_tests {
    use std::sync::{Arc, Mutex};

    use crate::{
        Event, EventSink, Job, JobControl, JobHandler, JobLocks, JobResult, JobStore, NewJob,
        PrunePolicy, RunOutcome, Runner, SubmitOptions, COMPLETE, FAILED,
    };
    use serde_json::{json, Value};

    fn new_job(tag: &str) -> NewJob {
        NewJob {
            request_id: None,
            kind: "announce".into(),
            request: json!({"tag": tag}),
        }
    }

    struct Done;

    impl JobHandler for Done {
        fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            Ok(json!({"ok": true}))
        }
    }

    /// What the sink saw when a `complete` event reached it.
    #[derive(Debug, Default)]
    struct Seen {
        complete_events: usize,
        /// Status of the row, read from inside the sink.
        row_in_sink: Option<String>,
        /// Jobs a prune made from inside the sink removed.
        pruned_in_sink: Vec<String>,
    }

    fn rig(
        dir: &std::path::Path,
        prune_in_sink: Option<PrunePolicy>,
    ) -> (Arc<JobStore>, Runner, Arc<Mutex<Seen>>) {
        let store = Arc::new(JobStore::open(dir.join("jobs.db")).unwrap());
        let seen: Arc<Mutex<Seen>> = Arc::default();
        let (s, st) = (seen.clone(), store.clone());
        let sink: EventSink = Arc::new(move |ev: &Event| {
            if ev.stage != "complete" {
                return;
            }
            let mut seen = s.lock().unwrap();
            seen.complete_events += 1;
            seen.row_in_sink = st.get(&ev.job_id).ok().map(|j| j.status);
            if let Some(policy) = &prune_in_sink {
                seen.pruned_in_sink = st.prune(policy).unwrap().jobs;
            }
        });
        let runner = Runner::new(
            store.clone(),
            JobLocks::new(dir.join("locks")),
            Arc::new(Done),
        )
        .with_sink(sink);
        (store, runner, seen)
    }

    #[test]
    fn the_first_completion_beside_more_active_jobs_than_the_cap_is_announced_once() {
        let dir = tempfile::tempdir().unwrap();
        // The cap is applied from inside the sink, as an adopter does when it trims after a job ends.
        let (store, runner, seen) = rig(dir.path(), Some(PrunePolicy::new().keep_total(200)));
        let ids: Vec<String> = (0..201)
            .map(|i| store.submit(&new_job(&format!("j{i}"))).unwrap().0.job_id)
            .collect();

        let RunOutcome::Finished(job) = runner.run(&ids[0]).unwrap() else {
            panic!("expected Finished");
        };
        assert_eq!(job.status, COMPLETE);

        let seen = seen.lock().unwrap();
        assert_eq!(seen.complete_events, 1, "announced exactly once");
        assert_eq!(
            seen.row_in_sink.as_deref(),
            Some(COMPLETE),
            "the row is readable by whoever receives the event"
        );
        assert!(seen.pruned_in_sink.is_empty(), "{:?}", seen.pruned_in_sink);
        // The row is still there afterwards, and the 200 active rows beside it were never touched.
        assert_eq!(store.get(&ids[0]).unwrap().status, COMPLETE);
        assert_eq!(store.non_terminal_ids().unwrap().len(), 200);
    }

    #[test]
    fn a_terminal_row_is_not_pruned_before_its_event_has_gone_out() {
        let dir = tempfile::tempdir().unwrap();
        // The most aggressive bound there is: every terminal row goes.
        let (store, runner, seen) = rig(dir.path(), Some(PrunePolicy::new().keep_latest(0)));
        let id = store.submit(&new_job("only")).unwrap().0.job_id;

        let RunOutcome::Finished(job) = runner.run(&id).unwrap() else {
            panic!("expected Finished");
        };
        assert_eq!(job.status, COMPLETE);
        {
            let seen = seen.lock().unwrap();
            assert_eq!(seen.complete_events, 1);
            assert_eq!(seen.row_in_sink.as_deref(), Some(COMPLETE));
            assert!(
                seen.pruned_in_sink.is_empty(),
                "a prune from inside the sink skipped the row being announced"
            );
        }
        assert_eq!(store.get(&id).unwrap().status, COMPLETE);

        // Once the run has ended the row is an ordinary finished row.
        let report = store.prune(&PrunePolicy::new().keep_latest(0)).unwrap();
        assert_eq!(report.jobs, vec![id.clone()]);
        assert_eq!(store.get(&id).unwrap_err().code, "job_not_found");
    }

    #[test]
    fn a_submit_that_prunes_leaves_active_rows_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open(dir.path().join("jobs.db")).unwrap();
        for i in 0..201 {
            store.submit(&new_job(&format!("j{i}"))).unwrap();
        }
        let s = store
            .submit_with(
                &new_job("one more"),
                &Default::default(),
                &SubmitOptions::new().prune(PrunePolicy::new().keep_total(200)),
            )
            .unwrap();
        assert!(s.pruned.jobs.is_empty());
        assert_eq!(store.non_terminal_ids().unwrap().len(), 202);
    }

    struct Own;
    impl JobHandler for Own {
        fn run(&self, job: &Job, ctl: &JobControl) -> JobResult<Value> {
            ctl.progress("submitted", None, None);
            if job.kind == "fail" {
                return Err(crate::JobError::new("nope", "failed"));
            }
            ctl.progress("downloading", Some(0.9), None);
            Ok(json!({"ok": true}))
        }
    }

    fn stages(store: &JobStore, id: &str) -> Vec<String> {
        store
            .events_after(id, 0)
            .unwrap()
            .into_iter()
            .map(|e| e.stage)
            .collect()
    }

    #[test]
    fn runner_implicit_events_can_be_turned_off() {
        for (implicit, ok_stages, fail_stages) in [
            (
                true,
                vec!["started", "submitted", "downloading", "complete"],
                vec!["started", "submitted", "failed"],
            ),
            (false, vec!["submitted", "downloading"], vec!["submitted"]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(JobStore::open(dir.path().join("j.db")).unwrap());
            let runner = Runner::new(
                store.clone(),
                JobLocks::new(dir.path().join("locks")),
                Arc::new(Own),
            )
            .with_implicit_events(implicit);
            assert_eq!(runner.implicit_events(), implicit);
            let (a, _) = store.submit(&new_job("ok")).unwrap();
            let RunOutcome::Finished(j) = runner.run(&a.job_id).unwrap() else {
                panic!("not finished")
            };
            assert_eq!(j.status, COMPLETE);
            assert_eq!(stages(&store, &a.job_id), ok_stages);

            let (b, _) = store
                .submit(&NewJob {
                    kind: "fail".into(),
                    ..new_job("fail")
                })
                .unwrap();
            let RunOutcome::Finished(j) = runner.run(&b.job_id).unwrap() else {
                panic!("not finished")
            };
            assert_eq!(j.status, FAILED);
            assert_eq!(stages(&store, &b.job_id), fail_stages);
        }
    }
}
