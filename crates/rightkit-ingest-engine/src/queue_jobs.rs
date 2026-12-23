//! Queue storage on `rightkit-job-queue`: the in-memory job registry, the job store
//! behind it, the mapping between a store row and `JobInfo`, startup recovery,
//! and the state the worker threads share.
//!
//! The registry (`Shared::jobs`) is the authority for every job the process
//! knows about: what the user sees, cancel, remove, snapshots and the terminal
//! event all act on memory and never read the store. The store is write-behind
//! persistence plus the crate's scheduling (FIFO, the staged pool, recovery,
//! artifact verification, prune, and settle-later for terminal writes). A store
//! write that fails is held by the crate (a terminal write by settle-later, a
//! checkpoint, a delete or an admission by `set_ext_later`, `delete_later` and
//! `admit`) and retried; it never changes what the user sees. What stays in
//! `Pending` is only what the crate cannot hold: a terminal write it refused,
//! and the follow-up of the writes it does hold.
//!
//! One store row per job. The app job id is the row's `request_id` (the
//! store's own `job_id` is a uuid); the full `JobInfo` lives in the `info`
//! extension column. The store status only says queued, running or which
//! terminal state; the terminal `JobInfo` stage is derived from it on read, so
//! a row the runner failed on its own (a panic) still reads as `Error`.

use std::collections::HashSet;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

use rightkit_db::{DbOptions, DurabilityProfile, RecoveryPolicy, UnreadablePolicy};
use rightkit_ingest_protocol::{
    AuthStateSnapshot, EntitlementsSnapshot, ErrorKind, JobEvent, JobInfo, Kind, PreparedArtifact,
    Settings, Stage,
};
use rightkit_job_queue::pool::StagedPool;
use rightkit_job_queue::{
    Admitted, Artifact, DeferredKind, DeleteOptions, Ext, ExtColumn, Gate, HandlerOutcome, Job,
    JobError, JobLocks, JobRecord, JobResult, JobStore, ListFilter, NewJob, PrunePolicy,
    RunOutcome, Settlement, StoreConfig, SubmitOptions, Transition, CANCELLED, COMPLETE, FAILED,
    PATH_OUTSIDE_ROOT,
};
use serde_json::{json, Value};

use crate::event_sink::{emit, EmitOpts, EventSink};
use crate::extraction::ExtractionError;

const INFO: &str = "info";
const JOB_KIND: &str = "scrape";
/// Finished jobs kept (the store and the registry both bound terminal rows only);
/// active jobs are never pruned and do not count.
const MAX_JOBS: usize = 200;
/// Tries of one terminal write before it is left to `Pending::terminal` (about
/// 1.5 s of backoff in total).
const SETTLE_ATTEMPTS: u32 = 5;
const SETTLE_BACKOFF: Duration = Duration::from_millis(100);
/// How often the retry thread flushes the writes the store has not taken yet.
const RETRY_INTERVAL: Duration = Duration::from_secs(5);

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub(super) fn is_terminal_stage(stage: Stage) -> bool {
    matches!(stage, Stage::Done | Stage::Error | Stage::Cancelled)
}

/// `<dir>/jobs.sqlite` for the app's `queue.json`. A private per-run state file
/// (the headless CLI's) gets its own sibling store so runs never share jobs.
/// The app's data directory is absolute. A relative one (the engine supervisor
/// smoke test passes `.`) would put the store in the working directory, so it
/// goes in a `.cache` folder beneath it, which the repository already ignores.
pub(super) fn store_path(state_path: &Path) -> PathBuf {
    let dir = state_path.parent().unwrap_or_else(|| Path::new(""));
    let dir = if state_path.is_absolute() {
        dir.to_path_buf()
    } else {
        dir.join(".cache")
    };
    if state_path.file_name().is_some_and(|n| n == "queue.json") {
        dir.join("jobs.sqlite")
    } else {
        let stem = state_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "queue".to_string());
        dir.join(format!("{stem}.sqlite"))
    }
}

/// Open `jobs.sqlite`. A corrupt file is set aside by the crate (database and
/// `-wal`/`-shm`/`-journal` kept under `<db>.corrupt-<unix_millis>`) and a fresh
/// store opened; the flag is true then: the caller must not sweep scratch
/// directories from an empty store. A file that cannot be read (permission, I/O)
/// or whose storage is unavailable (busy, full disk, ...) fails the open with a
/// typed error and nothing is renamed; the queue starts unavailable.
///
/// `work_root` is the folder of per-request scratch directories
/// (`<output>/_work`, one `<request id>` directory per job): the store claims
/// them for the startup sweep and removes a job's directory with the job.
/// `None` when the output folder is not an absolute path (the store needs one).
pub(super) fn open_store(path: &Path, work_root: Option<PathBuf>) -> JobResult<(JobStore, bool)> {
    let mut options = DbOptions::new(path);
    options.durability = DurabilityProfile::Full;
    let policy = RecoveryPolicy {
        quarantine_corrupt: true,
        ..RecoveryPolicy::default()
    };
    let mut cfg = StoreConfig::new().column(ExtColumn::json(INFO));
    if let Some(root) = work_root {
        cfg = cfg.work_root(root);
    }
    let (store, recovery) =
        JobStore::open_recovering_unreadable(&options, cfg, policy, UnreadablePolicy::Fail)?;
    match recovery.quarantined {
        Some(moved) => {
            eprintln!(
                "{}",
                json!({"event": "diagnostic", "code": "queue_store_corrupt", "message": "jobs.sqlite was corrupt", "preserved_at": moved})
            );
            tracing::error!(
                target: "rightkit_ingest_engine::queue",
                stage = "store_quarantine",
                path = %path.display(),
                preserved_at = %moved.display(),
                "jobs.sqlite is corrupt; set aside and starting a fresh store"
            );
            Ok((store, true))
        }
        None => Ok((store, false)),
    }
}

fn new_job(job: &JobInfo) -> NewJob {
    NewJob {
        request_id: Some(job.id.clone()),
        kind: JOB_KIND.to_string(),
        request: Value::Null,
    }
}

fn ext_of(info: &JobInfo) -> Ext {
    let mut ext = Ext::new();
    ext.insert(
        INFO.to_string(),
        serde_json::to_value(info).unwrap_or(Value::Null),
    );
    ext
}

fn ended(mut info: JobInfo, stage: Stage) -> JobInfo {
    info.stage = stage;
    info.pct = if stage == Stage::Done { 100 } else { 0 };
    info.error = None;
    info.error_kind = (stage == Stage::Cancelled).then_some(ErrorKind::Cancelled);
    info.needs_auth = None;
    info
}

fn errored(
    mut info: JobInfo,
    error: String,
    kind: ErrorKind,
    needs_auth: Option<String>,
) -> JobInfo {
    info.stage = Stage::Error;
    info.pct = 0;
    info.error = Some(error);
    info.error_kind = Some(kind);
    info.needs_auth = needs_auth;
    info
}

/// WS-3 recovery rule: a Fetched job keeps its stage when a prepared artifact
/// is recorded (the dispatcher validates size and hash and resumes at compute);
/// anything else goes back to Queued and the fetch stage re-runs from scratch.
fn recovered(mut info: JobInfo) -> JobInfo {
    info.pct = 0;
    info.error = None;
    info.error_kind = None;
    info.needs_auth = None;
    if !(info.stage == Stage::Fetched && info.prepared.is_some()) {
        info.stage = Stage::Queued;
        info.prepared = None;
    }
    info
}

/// The store move that makes `info` (a terminal stage) the row's final state,
/// status and `JobInfo` together in one write.
fn terminal_transition(info: &JobInfo) -> Transition {
    let t = match info.stage {
        Stage::Done => Transition::to(COMPLETE).result(json!({})).error(None),
        Stage::Cancelled => Transition::to(CANCELLED).error(None),
        _ => Transition::to(FAILED).error(Some(
            JobError::new("job_failed", info.error.clone().unwrap_or_default()).to_json(),
        )),
    };
    t.set(INFO, serde_json::to_value(info).unwrap_or(Value::Null))
}

/// `info` moved to the terminal state the store `job` is in; unchanged while the
/// job is active. A failure the runner wrote on its own carries its message.
fn apply_status(info: JobInfo, job: &Job) -> JobInfo {
    match job.status.as_str() {
        COMPLETE => ended(info, Stage::Done),
        CANCELLED => ended(info, Stage::Cancelled),
        FAILED if info.stage != Stage::Error => {
            let message = job
                .error
                .as_ref()
                .and_then(|e| e["message"].as_str())
                .unwrap_or_default()
                .to_string();
            errored(info, message, ErrorKind::Other, None)
        }
        _ => info,
    }
}

fn job_info(rec: &JobRecord) -> Option<JobInfo> {
    let info: JobInfo = serde_json::from_value(rec.ext.get(INFO)?.clone()).ok()?;
    // A terminal `info` is the recorded outcome and wins over the store status:
    // it is written into a row that is already terminal (see `write_terminal`).
    if is_terminal_stage(info.stage) {
        return Some(info);
    }
    Some(apply_status(info, &rec.job))
}

// ---------------------------------------------------------------------------
// Startup: recovery.
// ---------------------------------------------------------------------------

/// The app's sentence for a queue store that cannot be used.
fn store_unavailable(error: &str) -> String {
    crate::text()
        .queue
        .store_unavailable
        .replace("{error}", error)
}

/// Store errors that cannot succeed on retry: the store rejects the row's own
/// data (`bad_input`: an unknown or mistyped extension value; `config`: a
/// declaration the store refuses). Everything else (`db` busy, locked, full or
/// constraint, `io`) may be transient and is never treated as a bad row.
fn is_row_rejection(e: &JobError) -> bool {
    matches!(e.code.as_str(), "bad_input" | "config")
}

/// Give the terminal writes the crate journalled before the last exit (replayed
/// once at open) the bounded retry, and return the jobs whose settlement is
/// still pending. The start does not fail for them: they are held.
pub(super) fn replay_settlements(store: &JobStore) -> HashSet<String> {
    let flushed = with_retry(|| {
        let report = store.flush_pending_settlements();
        for (id, e) in &report.dropped {
            tracing::error!(
                target: "rightkit_ingest_engine::queue",
                stage = "settle_dropped",
                job_id = %id,
                error = %e,
                "a journalled terminal write can never apply and was dropped"
            );
        }
        if report.pending == 0 {
            Ok(())
        } else {
            Err(JobError::new(
                "db",
                "journalled terminal writes are still pending",
            ))
        }
    });
    if flushed.is_err() {
        tracing::error!(
            target: "rightkit_ingest_engine::queue",
            stage = "settle_replay",
            "journalled terminal writes are still pending; those jobs are held until they land"
        );
    }
    store
        .pending_settlements()
        .into_iter()
        .map(|u| u.job_id)
        .collect()
}

/// Put every non-terminal row back to a state the pool can resume from, and
/// finish the move of a row whose import stopped between insert and terminal.
///
/// Each job is claimed through its per-job lock first and the lock is held
/// across the write: a row whose lock is taken belongs to a live runner in
/// another process, and rewriting it would reset a running job and let this
/// process run it a second time. Such a row is left alone.
pub(super) fn recover_rows(
    store: &JobStore,
    held: &HashSet<String>,
    locks: &JobLocks,
) -> Result<(), String> {
    let ids = store
        .non_terminal_ids()
        .map_err(|e| store_unavailable(&format!("recovery could not list jobs: {e}")))?;
    for id in ids {
        // A job whose finished outcome is journalled and not stored yet keeps its
        // row as it is: the settlement writes the real `info` when it lands.
        if held.contains(&id) {
            continue;
        }
        let _claim = match locks.try_lock(&id) {
            Ok(Some(claim)) => claim,
            Ok(None) => continue,
            Err(e) => {
                return Err(store_unavailable(&format!(
                    "recovery could not claim job {id}: {e}"
                )))
            }
        };
        // Fail closed: a job whose recorded state cannot be read is never run.
        let rec = match store.record(&id) {
            Ok(rec) => rec,
            Err(e) if e.code == "job_not_found" => continue,
            Err(e) => {
                return Err(store_unavailable(&format!(
                    "recovery could not read job {id}: {e}"
                )))
            }
        };
        let Some(info) = job_info(&rec) else {
            return Err(store_unavailable(&format!(
                "job {id} has an unreadable record"
            )));
        };
        // A finished job must never run again because this write failed.
        let written = if is_terminal_stage(info.stage) {
            store
                .transition(&id, &terminal_transition(&info))
                .map(|_| ())
        } else {
            store.set_ext(&id, &ext_of(&recovered(info))).map(|_| ())
        };
        written
            .map_err(|e| store_unavailable(&format!("recovery could not update job {id}: {e}")))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The registry and the state the worker threads share.
// ---------------------------------------------------------------------------

/// Bounded retry of a store write: `SETTLE_ATTEMPTS` tries with doubling
/// backoff. `job_not_found` and `pool_stopped` are returned at once.
pub(super) fn with_retry<T>(mut op: impl FnMut() -> JobResult<T>) -> JobResult<T> {
    let mut backoff = SETTLE_BACKOFF;
    let mut attempt = 1;
    loop {
        match op() {
            Err(e)
                if e.code != "job_not_found"
                    && e.code != "pool_stopped"
                    && attempt < SETTLE_ATTEMPTS =>
            {
                std::thread::park_timeout(backoff);
                backoff *= 2;
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// What the queue still follows after the crate took a write it could not store
/// at once, and the one write the crate refuses to hold.
///
/// The crate holds (memory only, except the journalled terminal writes) a
/// terminal write storage refused (settle-later), and a checkpoint, a delete or
/// an admission (`set_ext_later`, `delete_later`, `admit`). It has no timer: the
/// retry thread flushes while any is held. A terminal write the crate refuses to
/// hold (more than `MAX_PENDING_SETTLEMENTS`, or a non-storage error) is kept
/// here as `terminal`. All of these are lost if the process dies (the job then
/// runs again, or the row stays, at the next start).
struct Pending {
    /// Store ids of finished jobs whose terminal write the crate would not hold.
    /// The content is read from the registry when the write is tried, so every
    /// retry writes the newest state.
    terminal: HashSet<String>,
    /// Store ids of submissions `admit` holds because storage was unavailable:
    /// registered and visible, not in the pool until the row lands.
    provisional: HashSet<String>,
    /// Terminal writes the crate was handed (`Settlement::Deferred`) so far, and
    /// how many of them a flush has confirmed stored. While the two differ the
    /// retry thread flushes.
    deferrals: u64,
    settled_upto: u64,
    /// Store ids of `Entry::held` jobs.
    held: HashSet<String>,
    /// Store ids of removed jobs whose delete failed for a reason other than
    /// storage (a held job, say), so the crate did not keep it. Retried.
    deletes: HashSet<String>,
    /// The retry thread is running.
    retrier: bool,
}

impl Pending {
    /// Nothing is followed here. The crate's own held writes are checked
    /// separately (`Shared::owing`).
    fn is_empty(&self) -> bool {
        self.terminal.is_empty()
            && self.provisional.is_empty()
            && self.held.is_empty()
            && self.deletes.is_empty()
            && self.deferrals == self.settled_upto
    }
}

/// One job the process knows about: the authority for what the user sees and
/// for cancel and remove. All non-terminal jobs, and the terminal ones kept
/// under the `MAX_JOBS` cap.
struct Entry {
    info: JobInfo,
    /// The store row id (the provisional id while `admit` holds the job);
    /// `None` for a rejection the store could not record.
    uuid: Option<String>,
    /// The job's own cancel flag for its whole life, shared by both stages and
    /// by the child processes. Cancel and remove set it (and the store's own).
    cancel: Arc<AtomicBool>,
    /// The one terminal notification went out (or was never owed).
    announced: bool,
    /// The pool may still run or finish the job, so the entry stays until
    /// `on_outcome`.
    in_pool: bool,
    /// The crate holds a finished outcome for this job that this process did not
    /// make (a journalled settlement not yet stored): the job is not admitted,
    /// not cancellable, and shows its last known state until the settlement lands
    /// and its stored `info` is adopted (`release_held`).
    held: bool,
}

impl Entry {
    fn new(info: JobInfo, uuid: Option<String>, in_pool: bool) -> Self {
        let announced = is_terminal_stage(info.stage);
        Self {
            info,
            uuid,
            cancel: Arc::new(AtomicBool::new(false)),
            announced,
            in_pool,
            held: false,
        }
    }
}

fn has_uuid(entry: &Entry, uuid: &str) -> bool {
    entry.uuid.as_deref() == Some(uuid)
}

fn entry_by_uuid<'a>(jobs: &'a mut [Entry], uuid: &str) -> Option<&'a mut Entry> {
    jobs.iter_mut().find(|e| has_uuid(e, uuid))
}

/// How `Shared::submit` stored a job.
pub(super) enum Admission {
    /// The row is stored (store id): the pool may run it.
    Stored(String),
    /// Storage was unavailable: the crate holds the job (store id) and the retry
    /// thread hands it to the pool once the row lands.
    Held,
}

/// What a worker thread needs to run one job.
pub(super) struct Run {
    pub(super) info: JobInfo,
    pub(super) cancel: Arc<AtomicBool>,
}

/// The queue's shared state.
///
/// Locks, in one fixed order: `removed` (the emit gate) -> `write_lock` ->
/// `jobs` -> `pending`. No store call is made while `removed`, `jobs` or
/// `pending` is held (except `JobStore::pending_deferred`, which reads memory);
/// `write_lock` is held only around one store write (its content read from
/// `jobs` inside it) and never together with `removed`. Event emission happens
/// under `removed` only.
pub(super) struct Shared {
    pub(super) store: Arc<JobStore>,
    pub(super) sink: Arc<dyn EventSink>,
    pub(super) settings: Arc<Mutex<Settings>>,
    pub(super) auth: Arc<Mutex<AuthStateSnapshot>>,
    pub(super) entitlements: Arc<Mutex<EntitlementsSnapshot>>,
    /// Asks running work to stop at its next boundary with a retryable
    /// handoff error. Raised when the engine is going down (`Queue::begin_shutdown`):
    /// a tool failure after that is the shutdown, not the job's, and the job
    /// stays recoverable.
    pub(super) gate: Arc<Gate>,
    me: Weak<Shared>,
    /// The registry, newest first. Cancel, remove, snapshots, progress and the
    /// terminal outcome act on it and never read the store.
    jobs: Mutex<Vec<Entry>>,
    /// Removed jobs (by store id) whose run has not ended yet. Held while an
    /// event is emitted and while a removal is recorded, so after `remove_job`
    /// returns no event for that job leaves the engine.
    removed: Mutex<HashSet<String>>,
    /// Serializes store writes so reading a job's state and writing it is one
    /// step: an older checkpoint can never land after a newer outcome.
    write_lock: Mutex<()>,
    /// What is followed after the crate held a write, plus the terminal writes
    /// it refused. Retried by the retry thread every `RETRY_INTERVAL` while any
    /// exist, and at shutdown.
    pending: Mutex<Pending>,
    pending_cv: Condvar,
    /// The staged pool. Never dropped: dropping a `StagedPool` joins its
    /// threads, and the queue has always left running work to end with the
    /// process. `Shared::stop_pool` is the one place that takes it out and shuts
    /// it down. `None` until the queue has started it, and after it was stopped.
    pool: Mutex<Option<ManuallyDrop<StagedPool>>>,
}

impl Shared {
    /// Load the registry from the recovered store: every non-terminal row and
    /// the terminal rows within the cap. Fails closed when the rows cannot be
    /// listed or an active one cannot be read.
    pub(super) fn open(
        store: Arc<JobStore>,
        held: HashSet<String>,
        sink: Arc<dyn EventSink>,
        settings: Arc<Mutex<Settings>>,
        auth: Arc<Mutex<AuthStateSnapshot>>,
        entitlements: Arc<Mutex<EntitlementsSnapshot>>,
    ) -> Result<Arc<Self>, String> {
        let rows = list_rows(&store)?;
        let mut entries = Vec::with_capacity(rows.len());
        for rec in rows {
            match job_info(&rec) {
                Some(info) => {
                    let is_held = held.contains(&rec.job.job_id) && !is_terminal_stage(info.stage);
                    let active = !is_terminal_stage(info.stage) && !is_held;
                    let mut entry = Entry::new(info, Some(rec.job.job_id), active);
                    entry.held = is_held;
                    entries.push(entry);
                }
                // A finished row that cannot be read is not shown. The store still
                // claims its work directory by request id.
                None if rec.job.is_terminal() => {}
                None => {
                    return Err(store_unavailable(&format!(
                        "job {} has an unreadable record",
                        rec.job.job_id
                    )))
                }
            }
        }
        let shared = Arc::new_cyclic(|me| Shared {
            store,
            sink,
            settings,
            auth,
            entitlements,
            gate: Gate::new(),
            me: me.clone(),
            jobs: Mutex::new(entries),
            removed: Mutex::new(HashSet::new()),
            write_lock: Mutex::new(()),
            pending: Mutex::new(Pending {
                terminal: HashSet::new(),
                provisional: HashSet::new(),
                deferrals: 0,
                settled_upto: 0,
                held: held.clone(),
                deletes: HashSet::new(),
                retrier: false,
            }),
            pending_cv: Condvar::new(),
            pool: Mutex::new(None),
        });
        shared.trim();
        shared.ensure_retrier();
        Ok(shared)
    }

    // ----------------------------------------------------------- reads ----

    /// Newest first, as the queue file listed them.
    pub(super) fn snapshot(&self) -> Vec<JobInfo> {
        lock(&self.jobs).iter().map(|e| e.info.clone()).collect()
    }

    fn info(&self, uuid: &str) -> Option<JobInfo> {
        lock(&self.jobs)
            .iter()
            .find(|e| has_uuid(e, uuid))
            .map(|e| e.info.clone())
    }

    /// Store ids of the non-terminal jobs, oldest first: what the pool queues
    /// after a start.
    pub(super) fn recoverable(&self) -> Vec<String> {
        lock(&self.jobs)
            .iter()
            .rev()
            .filter(|e| !is_terminal_stage(e.info.stage) && !e.held)
            .filter_map(|e| e.uuid.clone())
            .collect()
    }

    /// The job as a worker thread starts a stage: `None` when it was removed
    /// (or is unknown), so nothing runs and nothing is announced.
    ///
    /// `Err` with the retryable handoff error once the engine is going down: ending one job's
    /// tool frees its slot, and the next job must not start a tool that nobody ends. A cancelled
    /// job still runs to its Cancelled end.
    pub(super) fn start_run(&self, uuid: &str) -> JobResult<Option<Run>> {
        let run = lock(&self.jobs)
            .iter()
            .find(|e| has_uuid(e, uuid))
            .map(|e| Run {
                info: e.info.clone(),
                cancel: e.cancel.clone(),
            });
        match run {
            Some(run) if !run.cancel.load(Ordering::SeqCst) && self.gate.handoff_requested() => {
                Err(JobError::handoff())
            }
            run => Ok(run),
        }
    }

    /// The job's info and whether it was cancelled (flag or outcome in memory).
    fn run_snapshot(&self, uuid: &str) -> Option<(JobInfo, bool)> {
        lock(&self.jobs)
            .iter()
            .find(|e| has_uuid(e, uuid))
            .map(|e| {
                let cancelled = e.cancel.load(Ordering::SeqCst) || e.info.stage == Stage::Cancelled;
                (e.info.clone(), cancelled)
            })
    }

    /// Resume rule (WS-3): the recorded artifact must exist with the recorded
    /// size AND sha256, so a partial or mutated fetch refetches rather than
    /// feeding ASR corrupt input.
    pub(super) fn artifact_valid(&self, uuid: &str, prepared: &PreparedArtifact) -> bool {
        let artifact = Artifact {
            artifact_id: String::new(),
            job_id: uuid.to_string(),
            path: prepared.path.clone(),
            sha256: prepared.sha256.clone(),
            bytes: i64::try_from(prepared.bytes).unwrap_or(-1),
            mime: String::new(),
        };
        self.store.verify_artifact(&artifact).unwrap_or(false)
    }

    // --------------------------------------------------------- emission ----

    /// Run `f` (a progress or kind event and/or registry update for the job)
    /// only while the job is not removed and has no outcome. The gate is held
    /// while `f` runs, and `remove_job` and `conclude` take it too, so once
    /// `remove_job` returns no event for the job leaves the engine. `f` must not
    /// call `emit_if_live` or `conclude`.
    pub(super) fn emit_if_live<F: FnOnce()>(&self, uuid: &str, f: F) -> bool {
        let gate = lock(&self.removed);
        if gate.contains(uuid) {
            return false;
        }
        let active = lock(&self.jobs)
            .iter()
            .any(|e| has_uuid(e, uuid) && !is_terminal_stage(e.info.stage));
        if !active {
            return false;
        }
        f();
        true
    }

    fn emit_terminal(&self, info: &JobInfo) {
        match info.stage {
            Stage::Done => emit(
                &*self.sink,
                &info.id,
                Stage::Done,
                100,
                None,
                EmitOpts::default(),
            ),
            Stage::Cancelled => emit(
                &*self.sink,
                &info.id,
                Stage::Cancelled,
                0,
                None,
                EmitOpts {
                    error_kind: Some(ErrorKind::Cancelled),
                    ..Default::default()
                },
            ),
            Stage::Error => emit(
                &*self.sink,
                &info.id,
                Stage::Error,
                0,
                None,
                EmitOpts {
                    error: info.error.clone(),
                    error_kind: info.error_kind,
                    needs_auth: info.needs_auth.clone(),
                },
            ),
            _ => {}
        }
    }

    /// Make `proposed` the job's outcome in memory (the first terminal outcome
    /// wins) and send the terminal notification exactly once, unless the job was
    /// removed (`None`). Memory first, then the event; the caller persists after.
    /// `announce: false` records the outcome without a notification.
    fn conclude(&self, uuid: &str, proposed: JobInfo, announce: bool) -> Option<JobInfo> {
        let (outcome, first) = {
            let gate = lock(&self.removed);
            if gate.contains(uuid) {
                return None;
            }
            let (outcome, first) = {
                let mut jobs = lock(&self.jobs);
                let entry = entry_by_uuid(jobs.as_mut_slice(), uuid)?;
                if !is_terminal_stage(entry.info.stage) {
                    entry.info = proposed;
                }
                let first = announce && !entry.announced;
                entry.announced = true;
                (entry.info.clone(), first)
            };
            if first {
                self.emit_terminal(&outcome);
            }
            (outcome, first)
        };
        // A cancelled or failed job releases the prepared scratch it still owns.
        // A retryable pause (`finish`'s `engine_shutdown`) returns before
        // `conclude`, so a job that resumes from its prepared artifact never
        // reaches here; only a terminal Error does, and it is never resumed.
        if first && matches!(outcome.stage, Stage::Cancelled | Stage::Error) {
            if let Some(prepared) = &outcome.prepared {
                delete_scratch(Path::new(&prepared.work_dir));
            }
        }
        Some(outcome)
    }

    // ---------------------------------------------------- registry edits ----

    /// Record `stage`/`pct` for an active job; true when the stage changed (a
    /// stage change is checkpointed, percent ticks stay in memory).
    fn set_progress(&self, uuid: &str, stage: Stage, pct: u8) -> bool {
        let mut jobs = lock(&self.jobs);
        let Some(entry) = entry_by_uuid(jobs.as_mut_slice(), uuid) else {
            return false;
        };
        if is_terminal_stage(entry.info.stage) {
            return false;
        }
        let changed = entry.info.stage != stage;
        entry.info.stage = stage;
        entry.info.pct = pct;
        entry.info.error = None;
        entry.info.error_kind = None;
        entry.info.needs_auth = None;
        changed
    }

    /// Durable checkpoint on STAGE TRANSITIONS only: percent ticks update the
    /// registry, so a restart sees where the job stopped without a write per
    /// tick.
    pub(super) fn apply_progress(&self, uuid: &str, stage: Stage, pct: u8) {
        if self.set_progress(uuid, stage, pct) {
            self.checkpoint(uuid);
        }
    }

    /// Drop the prepared record: a stale artifact sends the job back through
    /// the fetch stage instead of resuming. The next checkpoint writes it.
    pub(super) fn clear_prepared(&self, uuid: &str) {
        let mut jobs = lock(&self.jobs);
        if let Some(entry) = entry_by_uuid(jobs.as_mut_slice(), uuid) {
            if !is_terminal_stage(entry.info.stage) {
                entry.info.prepared = None;
            }
        }
    }

    pub(super) fn apply_kind(&self, uuid: &str, id: &str, kind: Kind) {
        let changed = {
            let mut jobs = lock(&self.jobs);
            match entry_by_uuid(jobs.as_mut_slice(), uuid) {
                Some(entry) if !is_terminal_stage(entry.info.stage) => {
                    entry.info.kind = kind;
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.emit_if_live(uuid, || self.sink.job_kind(id, kind));
            self.checkpoint(uuid);
        }
    }

    /// WS-3: mark a job Fetched and record its prepared artifact in memory, and
    /// checkpoint it to the store (the record a restart validates: exists, size,
    /// sha256). `true`: the job owns the artifact and the caller hands the
    /// work off from memory. A checkpoint that cannot be written does not stop
    /// that: the crate holds it and retries, and the store claims the job's work
    /// directory by request id meanwhile. `false`: the job was cancelled, finished or removed first, and
    /// the caller owns the artifact's directory. The acceptance is decided
    /// under the gate and the registry lock, so it and `remove_job` never both
    /// think they own it.
    pub(super) fn record_prepared(&self, uuid: &str, artifact: &PreparedArtifact) -> bool {
        {
            let gate = lock(&self.removed);
            if gate.contains(uuid) {
                return false;
            }
            let mut jobs = lock(&self.jobs);
            let Some(entry) = entry_by_uuid(jobs.as_mut_slice(), uuid) else {
                return false;
            };
            if is_terminal_stage(entry.info.stage) || entry.cancel.load(Ordering::SeqCst) {
                return false;
            }
            entry.info.stage = Stage::Fetched;
            entry.info.pct = 55;
            entry.info.prepared = Some(artifact.clone());
            entry.info.error = None;
            entry.info.error_kind = None;
            entry.info.needs_auth = None;
        }
        // Best effort (a storage failure is held by the crate; the rest is logged).
        let _ = self.write_ext(uuid);
        // Cancelled or removed while the checkpoint was written: whoever did
        // that released the directory the registry recorded.
        lock(&self.jobs)
            .iter()
            .any(|j| has_uuid(j, uuid) && !is_terminal_stage(j.info.stage))
    }

    // ------------------------------------------------------ the outcome ----

    /// Settle a job's end from the stage's own result and return what the
    /// runner should see. The outcome comes from the caller and the registry,
    /// never from a store read: cancelled only when the flag, the registry or the
    /// extraction says so. Memory, then the one event, then the store write, then
    /// prune.
    pub(super) fn finish(
        &self,
        uuid: &str,
        result: Result<(), ExtractionError>,
    ) -> JobResult<HandlerOutcome> {
        // Removed: nobody is told and nothing is written.
        let Some((info, flagged)) = self.run_snapshot(uuid) else {
            return Err(JobError::cancelled());
        };
        // The shell is gone and its tools were just killed: a tool failure here
        // is the shutdown, not the job's. Return before `conclude` and
        // `persist_outcome`, so nothing terminal is announced or written; the
        // runner pauses the job on the retryable handoff error (no attempt is
        // spent) and the next start resumes it.
        if !flagged
            && self.gate.handoff_requested()
            && result
                .as_ref()
                .is_err_and(|e| e.error_kind != ErrorKind::Cancelled)
        {
            return Err(JobError::handoff());
        }
        let cancelled = flagged
            || result
                .as_ref()
                .is_err_and(|e| e.error_kind == ErrorKind::Cancelled);
        let proposed = if cancelled {
            ended(info, Stage::Cancelled)
        } else {
            match result {
                Ok(()) => ended(info, Stage::Done),
                Err(err) => {
                    tracing::error!(
                        target: "rightkit_ingest_engine::queue_worker",
                        job_id = %uuid,
                        stage = "terminal",
                        error = %err.error,
                        "job FAILED"
                    );
                    errored(info, err.error, err.error_kind, err.needs_auth)
                }
            }
        };
        if self.conclude(uuid, proposed, true).is_none() {
            return Err(JobError::cancelled());
        }
        // `Settled`: the row is terminal, or the crate holds the write; the runner
        // writes nothing, so it never overwrites the outcome already announced.
        // `Pending`: the crate refused to hold it; the runner writes nothing, pauses
        // the run (the job is not re-run in this process, nor left admitted) and the
        // `Terminal` debt keeps retrying.
        if self.persist_outcome(uuid) {
            Ok(HandlerOutcome::Settled)
        } else {
            Ok(HandlerOutcome::Pending(
                "the job's final state could not be written yet".to_string(),
            ))
        }
    }

    /// End of one pool run: the job leaves the pool, a removal mark goes with
    /// it, and the shell hears how the job ended if it has not yet (a job
    /// cancelled before it ran). A job that is still recoverable (paused by a
    /// shutdown) produces no event.
    pub(super) fn on_outcome(&self, uuid: &str, result: JobResult<RunOutcome>) {
        let state = self.release_pool(uuid);
        lock(&self.removed).remove(uuid);
        let Some((terminal, info)) = state else {
            self.retry_pending();
            return;
        };
        if terminal {
            self.conclude(uuid, info, true);
            self.retry_pending();
            self.trim();
            return;
        }
        // The store already shows a finished outcome with its own `info` (a
        // journalled settlement the runner replayed): that `info` is the truth, and
        // the registry's non-terminal copy is stale. Adopt it, write nothing.
        if let Some(stored) = self.stored_outcome(uuid) {
            self.conclude(uuid, stored, true);
            self.retry_pending();
            self.trim();
            return;
        }
        // The handler ended the job itself in every normal case; what is left is
        // a run that never reached it, or that the runner ended on its own.
        let proposed = match result {
            // The crate holds a finished outcome this process did not make: its
            // `info` is in the journal, not in the registry. Hold the job until
            // it lands, then adopt the stored `info`.
            Ok(RunOutcome::Unsettled(_)) => {
                self.hold(uuid);
                None
            }
            Ok(RunOutcome::Finished(job)) => Some(apply_status(info, &job)),
            // A held write landed at the start of this run: the stored row, with
            // the `info` it restored, is the truth.
            Ok(RunOutcome::Restored(rec)) => Some(
                job_info(&rec)
                    .filter(|stored| is_terminal_stage(stored.stage))
                    .unwrap_or_else(|| apply_status(info, &rec.job)),
            ),
            Ok(RunOutcome::Paused(job)) if lane_lost(&job) => Some(errored(
                info,
                crate::text().queue.compute_not_running.to_string(),
                ErrorKind::Other,
                None,
            )),
            Ok(RunOutcome::Paused(_) | RunOutcome::LockedElsewhere(_)) => None,
            Err(e) if e.code == "job_not_found" => None,
            // The engine is going down: the handler asked for the job to stay
            // recoverable, and a storage error while the runner recorded that
            // must not turn it into a failure.
            Err(_) if self.gate.handoff_requested() => None,
            Err(e) => {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    job_id = %uuid,
                    error = %e,
                    "job run failed outside the handler; marking it failed"
                );
                Some(errored(info, e.message, ErrorKind::Other, None))
            }
        };
        if let Some(proposed) = proposed.filter(|p| is_terminal_stage(p.stage)) {
            if self.conclude(uuid, proposed, true).is_some() {
                self.persist_outcome(uuid);
            }
        }
        self.retry_pending();
    }

    /// The terminal `info` the store itself holds for the job, if any (not one
    /// derived from the row status).
    fn stored_outcome(&self, uuid: &str) -> Option<JobInfo> {
        let rec = self.store.record(uuid).ok()?;
        let info: JobInfo = serde_json::from_value(rec.ext.get(INFO)?.clone()).ok()?;
        is_terminal_stage(info.stage).then_some(info)
    }

    fn any_held(&self) -> bool {
        !lock(&self.pending).held.is_empty()
    }

    /// Hold the job: the crate has a finished outcome for it that is not stored yet.
    fn hold(&self, uuid: &str) {
        {
            let mut jobs = lock(&self.jobs);
            if let Some(entry) = entry_by_uuid(jobs.as_mut_slice(), uuid) {
                entry.held = true;
            }
        }
        lock(&self.pending).held.insert(uuid.to_string());
        self.ensure_retrier();
    }

    /// A held job whose settlement has landed: adopt the stored `info`, announce
    /// it once if it never was, and release the hold. True when released.
    fn release_held(&self, uuid: &str) -> bool {
        let rec = match self.store.record(uuid) {
            Ok(rec) => rec,
            Err(e) if e.code == "job_not_found" => {
                // The row is gone though its outcome was never adopted: say so,
                // once, instead of dropping the job silently.
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "release_held",
                    job_id = %uuid,
                    "a held job's row is gone before its result was adopted; reporting it as failed"
                );
                if let Some(info) = self.info(uuid) {
                    let lost = errored(
                        info,
                        crate::text().queue.result_lost.to_string(),
                        ErrorKind::Other,
                        None,
                    );
                    self.conclude(uuid, lost, true);
                }
                {
                    let mut jobs = lock(&self.jobs);
                    if let Some(entry) = entry_by_uuid(jobs.as_mut_slice(), uuid) {
                        entry.held = false;
                    }
                }
                lock(&self.pending).held.remove(uuid);
                return true;
            }
            Err(e) => {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "release_held",
                    job_id = %uuid,
                    error = %e,
                    "queue could not read a held job; still held"
                );
                return false;
            }
        };
        if !rec.job.is_terminal() {
            return false;
        }
        let info = job_info(&rec).or_else(|| self.info(uuid).map(|i| apply_status(i, &rec.job)));
        let Some(info) = info.filter(|i| is_terminal_stage(i.stage)) else {
            return false;
        };
        self.conclude(uuid, info, true);
        {
            let mut jobs = lock(&self.jobs);
            if let Some(entry) = entry_by_uuid(jobs.as_mut_slice(), uuid) {
                entry.held = false;
            }
        }
        lock(&self.pending).held.remove(uuid);
        true
    }

    /// The job leaves the pool; returns whether it has an outcome and its info.
    fn release_pool(&self, uuid: &str) -> Option<(bool, JobInfo)> {
        let mut jobs = lock(&self.jobs);
        entry_by_uuid(jobs.as_mut_slice(), uuid).map(|e| {
            e.in_pool = false;
            (is_terminal_stage(e.info.stage), e.info.clone())
        })
    }

    /// Mark a still-active job failed (it stays as it is when already final).
    /// `announce: false` for a job that never reached the pool.
    pub(super) fn fail_row(&self, uuid: &str, message: &str, announce: bool) {
        let Some((terminal, info)) = self.release_pool(uuid) else {
            return;
        };
        if terminal {
            return;
        }
        let failed = errored(info, message.to_string(), ErrorKind::Other, None);
        if self.conclude(uuid, failed, announce).is_some() {
            self.persist_outcome(uuid);
        }
    }

    // ----------------------------------------------------- submit/cancel ----

    /// Store the job and enter it in the registry; returns the row's store id
    /// and whether the pool may run it now (`Admission::Held`: storage is
    /// unavailable, the crate holds the job and the retry thread hands it to the
    /// pool once the row lands). Pruning runs in the same transaction: the total
    /// stays at `MAX_JOBS` and active rows are never dropped.
    pub(super) fn submit(&self, job: &JobInfo) -> Result<Admission, String> {
        // Debts are never drained here: a user's submit must not wait on them.
        self.nudge();
        // The row and the registry entry are created together under `write_lock`.
        let _write = lock(&self.write_lock);
        // No store pruning while a held job's outcome is still to be adopted: the
        // crate prunes by creation time and could delete its settled row first.
        let options = if self.any_held() {
            SubmitOptions::new()
        } else {
            SubmitOptions::new().prune(PrunePolicy::new().keep_total(MAX_JOBS))
        };
        match self.store.admit(&new_job(job), &ext_of(job), &options) {
            Ok(Admitted::Stored(sub)) if sub.deduplicated => Err(crate::text()
                .queue
                .already_in_queue
                .replace("{job}", &job.id)),
            Ok(Admitted::Stored(sub)) => {
                let uuid = sub.record.job.job_id;
                self.insert(Entry::new(job.clone(), Some(uuid.clone()), true));
                Ok(Admission::Stored(uuid))
            }
            Ok(Admitted::Held(held)) => {
                let uuid = held.job_id;
                // A repeated request id of a held job answers with that job again.
                if lock(&self.jobs).iter().any(|e| has_uuid(e, &uuid)) {
                    return Err(crate::text()
                        .queue
                        .already_in_queue
                        .replace("{job}", &job.id));
                }
                lock(&self.pending).provisional.insert(uuid.clone());
                self.insert(Entry::new(job.clone(), Some(uuid.clone()), true));
                self.ensure_retrier();
                Ok(Admission::Held)
            }
            Ok(_) => Err("queue store error: unexpected admission result".to_string()),
            Err(e) => Err(format!("queue store error: {}", e.message)),
        }
    }

    /// Record a submission refused before it could run: a failed job carrying
    /// the message, never handed to a handler. It is visible even if the store
    /// could not record it (then for this session only: the crate has no held
    /// write for a rejection, and an unrecorded one is not worth a retry). A job
    /// with this request id that the registry already knows (in any state) is
    /// left untouched and nothing is recorded: a rejection never replaces an
    /// entry.
    pub(super) fn reject(&self, job: &JobInfo, message: &str) {
        {
            let _write = lock(&self.write_lock);
            if lock(&self.jobs).iter().any(|e| e.info.id == job.id) {
                return;
            }
            let rejected = errored(job.clone(), message.to_string(), ErrorKind::Other, None);
            let uuid = match self.store.submit_rejected(
                &new_job(job),
                &ext_of(&rejected),
                &JobError::new("rejected", message),
            ) {
                Ok(rec) => Some(rec.job.job_id),
                Err(e) => {
                    tracing::error!(
                        target: "rightkit_ingest_engine::queue",
                        job_id = %job.id,
                        error = %e,
                        "queue persist: rejected submission could not be recorded; shown for this session only"
                    );
                    None
                }
            };
            self.insert(Entry::new(rejected, uuid, false));
        }
        self.trim();
    }

    fn insert(&self, entry: Entry) {
        {
            let mut jobs = lock(&self.jobs);
            jobs.retain(|e| e.info.id != entry.info.id);
            jobs.insert(0, entry);
        }
        self.trim_memory();
    }

    /// Cancel the job with this id, in memory only: the cancel flags are set and
    /// the Cancelled outcome recorded at once, so the child processes stop and
    /// progress events go quiet; the terminal event follows from the job's own
    /// stage (or from the end of its pool run). A job that already finished is
    /// left exactly as it is. The store write follows and is held by the crate
    /// if it fails.
    pub(super) fn cancel_job(&self, id: &str) {
        let (uuid, cancelled, pooled) = {
            // The emit gate, as in `remove_job` and `conclude`: no progress event
            // passes its active check, then goes out after this returns.
            let _gate = lock(&self.removed);
            let mut jobs = lock(&self.jobs);
            let Some(entry) = jobs.iter_mut().find(|e| e.info.id == id) else {
                return;
            };
            // A held job already has an outcome the crate is storing: a cancel
            // must not turn it into a different one.
            if is_terminal_stage(entry.info.stage) || entry.held {
                return;
            }
            entry.cancel.store(true, Ordering::SeqCst);
            entry.info = ended(entry.info.clone(), Stage::Cancelled);
            (entry.uuid.clone(), entry.info.clone(), entry.in_pool)
        };
        if let Some(uuid) = uuid {
            self.store
                .cancel_token(&uuid)
                .flag()
                .store(true, Ordering::SeqCst);
            // A job `admit` still holds never reached the pool: no run will end it.
            // Claiming it here keeps the retry thread from handing it to the pool.
            let provisional = lock(&self.pending).provisional.remove(&uuid);
            if provisional {
                self.release_pool(&uuid);
                let withdrawn = self.store.cancel_provisional(&uuid);
                self.conclude(&uuid, cancelled, true);
                if withdrawn {
                    // Never stored, and never will be: the outcome lives in memory.
                    if let Some(entry) = entry_by_uuid(lock(&self.jobs).as_mut_slice(), &uuid) {
                        entry.uuid = None;
                    }
                    self.trim_memory();
                } else {
                    // The row landed meanwhile and the pool never saw it.
                    self.persist_outcome(&uuid);
                }
                return;
            }
            // No pool run will end this job, so its one notification goes now.
            if !pooled {
                self.conclude(&uuid, cancelled, true);
            }
            self.persist_outcome(&uuid);
        }
    }

    /// Delete the job and its scratch. The removal is recorded in memory first
    /// (the work stops and no event for the job leaves the engine from that
    /// moment), then the row is deleted; the store removes the job's work
    /// directory with it, and holds the delete if storage refuses it.
    pub(super) fn remove_job(&self, id: &str) {
        let held_admission = lock(&self.jobs)
            .iter()
            .find(|e| e.info.id == id)
            .and_then(|e| e.uuid.clone())
            .filter(|u| lock(&self.pending).provisional.contains(u));
        let (uuid, pooled, work_dir) = {
            let mut removed = lock(&self.removed);
            let mut jobs = lock(&self.jobs);
            let Some(pos) = jobs.iter().position(|e| e.info.id == id) else {
                return;
            };
            let entry = jobs.remove(pos);
            entry.cancel.store(true, Ordering::SeqCst);
            if let (true, Some(uuid)) = (entry.in_pool, &entry.uuid) {
                // A held admission has no pool run whose end would clear the mark.
                if held_admission.as_deref() != Some(uuid.as_str()) {
                    removed.insert(uuid.clone());
                }
            }
            let work_dir = entry
                .info
                .prepared
                .as_ref()
                .map(|p| PathBuf::from(&p.work_dir));
            (entry.uuid, entry.in_pool, work_dir)
        };
        // A rejection the store never recorded has nothing else to remove.
        let Some(uuid) = uuid else {
            return;
        };
        if pooled {
            self.store
                .cancel_token(&uuid)
                .flag()
                .store(true, Ordering::SeqCst);
        }
        // A job `admit` still holds has no row: withdraw it so it never lands.
        if lock(&self.pending).provisional.remove(&uuid) {
            self.store.cancel_provisional(&uuid);
        }
        // The store removes `<work root>/<request id>` with the row. A prepared
        // directory outside that root (the output folder changed since the queue
        // started) is not the store's to know: remove it here.
        if let Some(dir) = work_dir.filter(|dir| !self.in_work_root(dir)) {
            delete_scratch(&dir);
        }
        self.delete_row(&uuid);
    }

    /// Whether `dir` is inside a work root the store was opened with.
    fn in_work_root(&self, dir: &Path) -> bool {
        self.store
            .config()
            .work_roots()
            .iter()
            .any(|root| dir.starts_with(root))
    }

    /// Delete the row (and the work directory with it). A delete storage refuses
    /// is held by the crate; one it refuses for another reason is kept in
    /// `Pending::deletes` and retried, so a removed job never comes back for a
    /// failure that was only transient.
    fn delete_row(&self, uuid: &str) {
        let _write = lock(&self.write_lock);
        match self.try_delete(uuid) {
            Ok(()) => {
                lock(&self.pending).deletes.remove(uuid);
                self.nudge();
            }
            Err(e) => {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "persist_delete",
                    job_id = %uuid,
                    error = %e,
                    "queue persist: delete failed; retried later"
                );
                lock(&self.pending).deletes.insert(uuid.to_string());
                self.ensure_retrier();
            }
        }
    }

    /// One try at the delete. `Ok` when the row is gone or the crate holds the
    /// delete (the retry thread then flushes it).
    fn try_delete(&self, uuid: &str) -> JobResult<()> {
        match self.store.delete_later(uuid, &DeleteOptions::default()) {
            Ok(_) => Ok(()),
            Err(e) if e.code == "job_not_found" => Ok(()),
            // A recorded path outside every root: drop the row, leave the files.
            Err(e) if e.code == PATH_OUTSIDE_ROOT => self
                .store
                .delete_with(uuid, &DeleteOptions { keep_files: true })
                .map(|_| ()),
            Err(e) => Err(e),
        }
    }

    // ------------------------------------------------------ persistence ----

    /// Durable checkpoint of the job's current info; the crate holds it if storage
    /// refuses.
    fn checkpoint(&self, uuid: &str) {
        let _ = self.write_ext(uuid);
    }

    /// Write the job's current registry info into the row's extension column,
    /// read inside `write_lock` so an older checkpoint never lands after a newer
    /// one.
    fn write_ext(&self, uuid: &str) -> JobResult<()> {
        let _write = lock(&self.write_lock);
        match self.info(uuid) {
            Some(info) => self.put_ext(uuid, &info),
            None => Ok(()),
        }
    }

    /// `set_ext_later`: written now, or held by the crate (merged with a later held
    /// write of the same job) and flushed by the retry thread. The caller holds
    /// `write_lock`.
    fn put_ext(&self, uuid: &str, info: &JobInfo) -> JobResult<()> {
        match self.store.set_ext_later(uuid, None, &ext_of(info)) {
            Ok(Settlement::Written(_)) => {
                self.nudge();
                Ok(())
            }
            Ok(Settlement::Deferred) => {
                self.ensure_retrier();
                Ok(())
            }
            Err(e) if e.code == "job_not_found" => Ok(()),
            Err(e) => {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "persist_write",
                    job_id = %uuid,
                    error = %e,
                    "queue persist: checkpoint failed; the next one retries"
                );
                Err(e)
            }
        }
    }

    /// Write the job's terminal state (bounded retry), then prune. A write the
    /// crate will not hold stays in `Pending::terminal` and is retried; true when
    /// the store has it or the crate holds it.
    fn persist_outcome(&self, uuid: &str) -> bool {
        let settled = match with_retry(|| self.attempt_terminal(uuid)) {
            Ok(()) => {
                lock(&self.pending).terminal.remove(uuid);
                self.nudge();
                true
            }
            Err(e) => {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "persist_write",
                    job_id = %uuid,
                    error = %e,
                    "queue persist: terminal write failed; kept in memory and retried"
                );
                lock(&self.pending).terminal.insert(uuid.to_string());
                self.ensure_retrier();
                false
            }
        };
        if settled {
            self.trim();
        } else {
            self.trim_memory();
        }
        settled
    }

    /// One try at the terminal write of `uuid`, its content read from the registry.
    /// A row the store no longer has, or data the store will never take, ends the
    /// debt (retrying only repeats it).
    fn attempt_terminal(&self, uuid: &str) -> JobResult<()> {
        let _write = lock(&self.write_lock);
        let Some(info) = self.info(uuid).filter(|i| is_terminal_stage(i.stage)) else {
            return Ok(());
        };
        match self.write_terminal(uuid, &info) {
            Err(e) if is_row_rejection(&e) => {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "persist_rejected",
                    job_id = %uuid,
                    error = %e,
                    "queue persist: the store rejects this write; dropping it"
                );
                Ok(())
            }
            Err(e) if e.code == "job_not_found" => Ok(()),
            other => other,
        }
    }

    /// Make `info`, a terminal outcome, the row's final state. A row that is
    /// already terminal (the runner ended it on its own, or an earlier write
    /// landed) keeps its status but gets `info` written into its extension,
    /// which every read treats as authoritative.
    fn write_terminal(&self, uuid: &str, info: &JobInfo) -> JobResult<()> {
        // A checkpoint the crate still holds for this job would land after the
        // outcome and overwrite it with the older `info`: merge the outcome into
        // it first (a held write for a job is merged, newer values win).
        if self
            .store
            .pending_deferred()
            .iter()
            .any(|op| op.kind == DeferredKind::Ext && op.job_id == uuid)
        {
            self.put_ext(uuid, info)?;
        }
        let answer = self.store.settle_terminal(uuid, &terminal_transition(info));
        let settled = match answer {
            Ok(settled) => settled,
            // The row is already terminal with another status (a flush stored the
            // runner's outcome just before): never retried. Reads treat a terminal
            // `info` as the truth, so record this job's own.
            Err(e) if e.code == "illegal_transition" => return self.put_ext(uuid, info),
            Err(e) => return Err(e),
        };
        match settled {
            Settlement::Written(Some(_)) => Ok(()),
            Settlement::Written(None) => self.put_ext(uuid, info),
            // Storage refused it: the crate holds it with the job's claim, journals
            // it for the next start and retries it; the retry thread drives that.
            // The held transition may be someone else's (it keeps the first one it
            // was given, whatever its `info`): write this outcome's `info` into the
            // extension too, where every read treats it as authoritative and where
            // a restart finishes a row that still reads as active.
            Settlement::Deferred => {
                lock(&self.pending).deferrals += 1;
                self.put_ext(uuid, info)
            }
        }
    }

    /// Ask the crate to retry the terminal writes it holds. Returns whether any
    /// landed. Confirms them against `deferrals` only when none is left pending.
    fn flush_settlements(&self) -> bool {
        let mark = lock(&self.pending).deferrals;
        let report = self.store.flush_pending_settlements();
        for (id, e) in &report.dropped {
            tracing::error!(
                target: "rightkit_ingest_engine::queue",
                stage = "settle_dropped",
                job_id = %id,
                error = %e,
                "a held terminal write can never apply and was dropped"
            );
        }
        if report.pending == 0 {
            let mut pending = lock(&self.pending);
            pending.settled_upto = pending.settled_upto.max(mark);
        }
        report.settled > 0
    }

    /// Ask the crate to retry the checkpoints, deletes and admissions it holds.
    /// Returns whether any landed.
    fn flush_deferred(&self) -> bool {
        let report = self.store.flush_deferred();
        for (id, e) in &report.dropped {
            tracing::error!(
                target: "rightkit_ingest_engine::queue",
                stage = "deferred_dropped",
                job_id = %id,
                error = %e,
                "a held write can never apply and was dropped"
            );
        }
        report.applied > 0
    }

    /// A held admission whose row has landed joins the pool; one the crate gave
    /// up on fails visibly. True when it is settled either way.
    fn release_provisional(&self, uuid: &str) -> bool {
        if self
            .store
            .provisional_jobs()
            .iter()
            .any(|held| held.job_id == uuid)
        {
            return false;
        }
        // Claimed: a cancel or a remove that got there first owns the job.
        if !lock(&self.pending).provisional.remove(uuid) {
            return false;
        }
        match self.store.get(uuid) {
            Ok(_) => {
                if self.enqueue(uuid).is_err() {
                    self.fail_row(uuid, crate::text().queue.not_running, true);
                }
            }
            Err(e) if e.code == "job_not_found" => {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "admission_dropped",
                    job_id = %uuid,
                    "a held submission could not be stored; reporting it as failed"
                );
                self.fail_row(uuid, crate::text().queue.not_stored, true);
            }
            Err(_) => {
                // Storage trouble again: keep following it.
                lock(&self.pending).provisional.insert(uuid.to_string());
                return false;
            }
        }
        true
    }

    /// Queue `uuid` in the pool, with the bounded retry.
    pub(super) fn enqueue(&self, uuid: &str) -> JobResult<()> {
        with_retry(|| match lock(&self.pool).as_ref() {
            Some(pool) => pool.enqueue(uuid),
            None => Err(JobError::new("pool_stopped", "the queue is closed")),
        })
    }

    /// Hand the started pool to the registry (which owns it from here).
    pub(super) fn set_pool(&self, pool: StagedPool) {
        *lock(&self.pool) = Some(ManuallyDrop::new(pool));
    }

    /// Stop admission, join the pool threads (this waits for a `prepare` or
    /// `compute` call already running) and flush the terminal writes the store
    /// still holds. The queue runs nothing afterwards.
    pub(super) fn stop_pool(&self) {
        let pool = lock(&self.pool).take();
        if let Some(pool) = pool {
            ManuallyDrop::into_inner(pool).shutdown();
        }
    }

    /// One try at everything still followed.
    fn retry_pending(&self) {
        let (terminal, provisional, held, deletes, unsettled) = {
            let pending = lock(&self.pending);
            (
                pending.terminal.iter().cloned().collect::<Vec<_>>(),
                pending.provisional.iter().cloned().collect::<Vec<_>>(),
                pending.held.iter().cloned().collect::<Vec<_>>(),
                pending.deletes.iter().cloned().collect::<Vec<_>>(),
                pending.deferrals != pending.settled_upto,
            )
        };
        let deferred = !self.store.pending_deferred().is_empty();
        if terminal.is_empty()
            && provisional.is_empty()
            && held.is_empty()
            && deletes.is_empty()
            && !unsettled
            && !deferred
        {
            return;
        }
        let mut settled = deferred && self.flush_deferred();
        settled |= (unsettled || !held.is_empty()) && self.flush_settlements();
        for id in held {
            settled |= self.release_held(&id);
        }
        for id in provisional {
            settled |= self.release_provisional(&id);
        }
        for id in deletes {
            self.delete_row(&id);
        }
        for uuid in terminal {
            match self.attempt_terminal(&uuid) {
                Ok(()) => {
                    lock(&self.pending).terminal.remove(&uuid);
                    settled = true;
                }
                Err(e) => tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "persist_retry",
                    job_id = %uuid,
                    error = %e,
                    "queue persist: retry failed; still kept in memory"
                ),
            }
        }
        if settled {
            self.trim();
        }
    }

    /// Whether anything is still followed: the registry's own debts and the
    /// writes the crate holds. Called with `pending` held (the crate's list is a
    /// memory read), so the retry thread's decision to exit and a debt's
    /// `ensure_retrier` cannot miss each other.
    fn owing_locked(&self, pending: &Pending) -> bool {
        !pending.is_empty() || !self.store.pending_deferred().is_empty()
    }

    /// Wake the retry thread (starting it if needed) when writes are owed. Never
    /// does store I/O itself, so user-facing calls use it instead of draining.
    fn nudge(&self) {
        self.ensure_retrier();
    }

    /// Start the retry thread if writes are owed and it is not running.
    fn ensure_retrier(&self) {
        let Some(me) = self.me.upgrade() else {
            return;
        };
        {
            let mut pending = lock(&self.pending);
            if pending.retrier || !self.owing_locked(&pending) {
                return;
            }
            pending.retrier = true;
        }
        let spawned = std::thread::Builder::new()
            .name("ingest-queue-retry".into())
            .spawn(move || me.retry_loop());
        if let Err(e) = spawned {
            lock(&self.pending).retrier = false;
            tracing::error!(
                target: "rightkit_ingest_engine::queue",
                error = %e,
                "queue persist: retry thread could not start; writes retry on the next store write"
            );
        }
    }

    /// Runs while writes are owed, however long the `Queue` handle lives. It is
    /// a detached thread (its handle is dropped at spawn; nothing joins it), so
    /// it never keeps the process alive; it sleeps `RETRY_INTERVAL` between
    /// tries. The decision to exit and the release of `retrier` are one step
    /// under the `pending` lock, and a debt is added (here or in the crate)
    /// before `ensure_retrier` checks the flag under that same lock, so a debt
    /// never lacks a retrier.
    fn retry_loop(&self) {
        loop {
            {
                let pending = lock(&self.pending);
                let (mut pending, _) = self
                    .pending_cv
                    .wait_timeout(pending, RETRY_INTERVAL)
                    .unwrap_or_else(|e| e.into_inner());
                if !self.owing_locked(&pending) {
                    pending.retrier = false;
                    return;
                }
            }
            self.retry_pending();
            let mut pending = lock(&self.pending);
            if !self.owing_locked(&pending) {
                pending.retrier = false;
                return;
            }
        }
    }

    /// The queue handle is going away: give every write still owed the bounded
    /// retry once more. It never waits for running jobs; the retry thread
    /// outlives this call while any debt exists, and a later debt restarts it.
    pub(super) fn shutdown(&self) {
        let started = std::time::Instant::now();
        let (terminal, deletes): (Vec<String>, Vec<String>) = {
            let pending = lock(&self.pending);
            (
                pending.terminal.iter().cloned().collect(),
                pending.deletes.iter().cloned().collect(),
            )
        };
        for uuid in &deletes {
            if let Err(e) = with_retry(|| self.try_delete(uuid)) {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "shutdown_flush",
                    job_id = %uuid,
                    error = %e,
                    "a delete was still owed at shutdown; the job may reappear at the next start"
                );
            }
        }
        for uuid in &terminal {
            // A write that still fails here is lost with the process.
            if let Err(e) = with_retry(|| self.attempt_terminal(uuid)) {
                tracing::error!(
                    target: "rightkit_ingest_engine::queue",
                    stage = "shutdown_flush",
                    job_id = %uuid,
                    error = %e,
                    "a write was still owed at shutdown; the job may run again at the next start"
                );
            }
        }
        // One flush of what the crate holds: the terminal writes it journals for the
        // next open, and the checkpoints, deletes and admissions it keeps in memory.
        let before_store = started.elapsed();
        let report = self.store.shutdown_detailed();
        let owed = terminal.len() + deletes.len() + report.deferred.len();
        // Where a slow shutdown spends its time (the journey reads this line).
        tracing::info!(
            target: "rightkit_ingest_engine::queue",
            stage = "shutdown_flush",
            inserts_ms = before_store.as_millis() as u64,
            store_shutdown_ms = (started.elapsed() - before_store).as_millis() as u64,
            unsettled = report.unsettled.len(),
            owed = owed,
            "queue shutdown timings"
        );
        for job in &report.unsettled {
            tracing::error!(
                target: "rightkit_ingest_engine::queue",
                stage = "shutdown_flush",
                job_id = %job.job_id,
                durable = job.durable,
                "a finished job's final state is not stored yet; it is applied at the next start only if durable"
            );
        }
        for op in &report.deferred {
            tracing::error!(
                target: "rightkit_ingest_engine::queue",
                stage = "shutdown_flush",
                job_id = %op.job_id,
                kind = ?op.kind,
                "a held write was still not stored at shutdown; the job may run again, or its row stay, at the next start"
            );
        }
        // Let the retry thread see the debts settled and exit, releasing its
        // hold on the store.
        self.pending_cv.notify_all();
    }

    // ------------------------------------------------------------- prune ----

    /// Keep the registry and the table at `MAX_JOBS` finished jobs; active jobs
    /// never go. Called after a terminal event, never before it.
    fn trim(&self) {
        self.trim_memory();
        if self.any_held() {
            return;
        }
        if let Err(e) = self.store.prune(&PrunePolicy::new().keep_total(MAX_JOBS)) {
            tracing::error!(
                target: "rightkit_ingest_engine::queue",
                stage = "trim",
                error = %e,
                "queue could not prune finished jobs"
            );
        }
    }

    /// The registry half of `trim`, by the store's rule (`keep_total` bounds
    /// terminal rows only): at most `MAX_JOBS` finished jobs stay, newest first,
    /// and active jobs neither count nor go. A job whose event has not gone out,
    /// whose run is not over, or whose write is still owed is treated as active.
    fn trim_memory(&self) {
        // The crate's held writes (a checkpoint not stored yet keeps its job).
        let deferred: HashSet<String> = self
            .store
            .pending_deferred()
            .into_iter()
            .map(|op| op.job_id)
            .collect();
        let mut jobs = lock(&self.jobs);
        let pending = lock(&self.pending);
        let trimmable = |e: &Entry| {
            is_terminal_stage(e.info.stage)
                && e.announced
                && !e.in_pool
                && match &e.uuid {
                    Some(u) => !deferred.contains(u) && !pending.terminal.contains(u),
                    None => true,
                }
        };
        if jobs.iter().filter(|e| trimmable(e)).count() <= MAX_JOBS {
            return;
        }
        let mut room = MAX_JOBS;
        jobs.retain(|e| {
            if !trimmable(e) {
                return true;
            }
            if room == 0 {
                return false;
            }
            room -= 1;
            true
        });
    }
}

/// The pool lost its compute lane while the job waited for it.
fn lane_lost(job: &Job) -> bool {
    job.error
        .as_ref()
        .and_then(|e| e["code"].as_str())
        .is_some_and(|code| code == "pool_lane_lost")
}

/// Remove a prepared scratch directory this process still owns the row for: a job that
/// ended Cancelled or Error keeps its terminal row (the store deletes a work directory
/// only with the row), a fetch that finished after its job was cancelled has no row
/// record of it, and a directory under an output folder the store was not opened with
/// is not the store's. A removal that fails is retried by the next-start sweep.
pub(super) fn delete_scratch(dir: &Path) {
    if let Err(error) = crate::extraction::remove_dir_all_retrying(dir) {
        tracing::warn!(
            target: "rightkit_ingest_engine::queue",
            path = %dir.display(),
            error = %error,
            "scratch directory not removed; the next-start sweep retries it"
        );
    }
}

/// Every row, newest first, paged through with the store's keyset cursor. A read
/// error is returned: the queue does not start on a store it cannot list.
fn list_rows(store: &JobStore) -> Result<Vec<JobRecord>, String> {
    let filter = ListFilter {
        limit: Some(1000),
        ..ListFilter::default()
    };
    let mut rows = Vec::new();
    let mut after = None;
    loop {
        let page = store
            .list_page(&filter, after.as_ref())
            .map_err(|e| store_unavailable(&format!("could not list jobs: {e}")))?;
        rows.extend(page.records);
        match page.next {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    Ok(rows)
}

/// Event sink handed to the extraction stages for one job. It keeps the
/// registry's stage current and drops every event once the job is removed or
/// has an outcome.
pub(super) struct JobSink {
    shared: Arc<Shared>,
    uuid: String,
}

impl JobSink {
    pub(super) fn new(shared: &Arc<Shared>, uuid: &str) -> Self {
        Self {
            shared: shared.clone(),
            uuid: uuid.to_string(),
        }
    }
}

impl EventSink for JobSink {
    fn job_update(&self, ev: JobEvent) {
        let (stage, pct) = (ev.stage, ev.pct);
        let mut changed = false;
        self.shared.emit_if_live(&self.uuid, || {
            changed = self.shared.set_progress(&self.uuid, stage, pct);
            self.shared.sink.job_update(ev);
        });
        if changed {
            self.shared.checkpoint(&self.uuid);
        }
    }

    fn job_kind(&self, id: &str, kind: Kind) {
        self.shared
            .emit_if_live(&self.uuid, || self.shared.sink.job_kind(id, kind));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Triggers that fail every write to `jobs` with a `db` error while the gate row says so:
    /// storage that is briefly unavailable, as a busy or failing database would be.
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

    fn running_job(id: &str) -> JobInfo {
        JobInfo {
            id: id.to_string(),
            input: "https://example.com/a".to_string(),
            kind: Kind::Reel,
            stage: Stage::Transcribing,
            pct: 55,
            title: None,
            error: None,
            error_kind: None,
            needs_auth: None,
            media: None,
            attach_to: None,
            prepared: None,
        }
    }

    fn queued_job(id: &str) -> JobInfo {
        JobInfo {
            stage: Stage::Queued,
            pct: 0,
            ..running_job(id)
        }
    }

    /// One row for `job`, as a submit would leave it.
    fn seed(store: &JobStore, job: &JobInfo) -> String {
        store
            .submit_with(&new_job(job), &ext_of(job), &SubmitOptions::new())
            .expect("seed")
            .record
            .job
            .job_id
    }

    fn prepared_in(work: &Path) -> PreparedArtifact {
        PreparedArtifact {
            path: work.join("a.wav").to_string_lossy().into_owned(),
            bytes: 1,
            sha256: String::new(),
            work_dir: work.to_string_lossy().into_owned(),
            media_path: None,
            media_meta: None,
            media_action: None,
            title: None,
            duration_s: None,
        }
    }

    /// A store whose writes can be failed on demand.
    fn gated_store(dir: &Path) -> Arc<JobStore> {
        let cfg = StoreConfig::new()
            .column(ExtColumn::json(INFO))
            .app_schema(GATE_SCHEMA);
        Arc::new(JobStore::open_configured(dir.join("gated.db"), cfg).expect("store"))
    }

    fn gate(store: &JobStore, fail: bool) {
        store
            .write(|c| {
                c.execute("UPDATE gate SET fail=?1", [fail as i64])?;
                Ok(())
            })
            .expect("gate");
    }

    struct NullSink;
    impl EventSink for NullSink {
        fn job_update(&self, _ev: JobEvent) {}
        fn job_kind(&self, _id: &str, _kind: Kind) {}
    }

    fn shared_on(store: Arc<JobStore>) -> Arc<Shared> {
        Shared::open(
            store,
            HashSet::new(),
            Arc::new(NullSink),
            Arc::new(Mutex::new(Settings::default())),
            Arc::new(Mutex::new(AuthStateSnapshot::default())),
            Arc::new(Mutex::new(
                rightkit_ingest_protocol::entitlements_snapshot_for_tier(
                    rightkit_ingest_protocol::LicenseTier::Free,
                ),
            )),
        )
        .expect("shared")
    }

    // A second process must not reset a row whose runner holds the job lock.
    #[test]
    fn recovery_skips_a_job_claimed_by_a_live_runner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (store, _) = open_store(&dir.path().join("queue.db"), None).expect("store");
        let id = seed(&store, &running_job("claimed"));
        let ids = store.non_terminal_ids().expect("ids");
        assert_eq!(ids, vec![id.clone()]);
        let locks = JobLocks::new(dir.path().join("queue.locks"));
        let runner_claim = locks.try_lock(&id).expect("lock").expect("free");

        recover_rows(&store, &HashSet::new(), &locks).expect("recover");
        let info = job_info(&store.record(&id).expect("record")).expect("info");
        assert_eq!(info.stage, Stage::Transcribing, "live job was reset");
        assert_eq!(info.pct, 55);

        drop(runner_claim);
        recover_rows(&store, &HashSet::new(), &locks).expect("recover");
        let info = job_info(&store.record(&id).expect("record")).expect("info");
        assert_eq!(info.stage, Stage::Queued, "orphaned job is recovered");
    }

    // #244: a terminal Error releases the prepared scratch like Cancelled does,
    // so a failed guard removal cannot leave the dir claimed by an errored row.
    #[test]
    fn terminal_error_deletes_prepared_scratch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let work = dir.path().join("_work").join("req-1");
        std::fs::create_dir_all(&work).expect("work dir");
        std::fs::write(work.join("a.wav"), b"x").expect("wav");
        let mut job = running_job("errored");
        job.stage = Stage::Fetched;
        job.prepared = Some(prepared_in(&work));
        let (store, _) = open_store(&dir.path().join("queue.db"), None).expect("store");
        seed(&store, &job);
        let shared = shared_on(Arc::new(store));
        let uuid = shared.recoverable().pop().expect("uuid");
        let info = shared.info(&uuid).expect("info");
        let proposed = errored(info, "boom".into(), ErrorKind::Other, None);
        let outcome = shared.conclude(&uuid, proposed, true).expect("outcome");
        assert_eq!(outcome.stage, Stage::Error);
        assert!(!work.exists(), "errored job kept its prepared scratch");
    }

    // The store owns the work directory: deleting the job deletes `<work root>/<request id>`
    // with the row, whether or not a prepared artifact was ever recorded.
    #[test]
    fn removing_a_job_deletes_its_work_directory_with_the_row() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("_work");
        let work = root.join("req-1");
        std::fs::create_dir_all(&work).expect("work dir");
        std::fs::write(work.join("a.wav"), b"x").expect("wav");
        let (store, _) =
            open_store(&dir.path().join("queue.db"), Some(root.clone())).expect("store");
        let store = Arc::new(store);
        seed(&store, &queued_job("req-1"));
        let shared = shared_on(store.clone());
        shared.remove_job("req-1");
        assert!(!work.exists(), "the work directory outlived the job");
        assert!(
            store.get_by_request("req-1").is_err(),
            "the row outlived the job"
        );
        assert!(shared.snapshot().is_empty());
    }

    // The output folder can change while the queue runs; a prepared directory under the old
    // one is outside the store's work root and still goes with the job.
    #[test]
    fn removing_a_job_deletes_a_prepared_directory_outside_the_work_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let work = dir.path().join("elsewhere").join("_work").join("req-2");
        std::fs::create_dir_all(&work).expect("work dir");
        let mut job = queued_job("req-2");
        job.stage = Stage::Fetched;
        job.prepared = Some(prepared_in(&work));
        let (store, _) = open_store(&dir.path().join("queue.db"), Some(dir.path().join("_work")))
            .expect("store");
        seed(&store, &job);
        let shared = shared_on(Arc::new(store));
        shared.remove_job("req-2");
        assert!(
            !work.exists(),
            "a prepared directory outside the root was kept"
        );
    }

    // The startup sweep keeps what the store claims by request id (finished rows included)
    // and removes the rest of the work root.
    #[test]
    fn the_store_claims_work_directories_by_request_id() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("_work");
        let (store, _) =
            open_store(&dir.path().join("queue.db"), Some(root.clone())).expect("store");
        seed(&store, &queued_job("live"));
        let done = seed(&store, &queued_job("done"));
        store
            .transition(
                &done,
                &terminal_transition(&ended(queued_job("done"), Stage::Done)),
            )
            .expect("finish");
        let claimed = store
            .claimed_paths_with(rightkit_job_queue::ClaimScope::All)
            .expect("claims");
        assert!(claimed.contains(&root.join("live")));
        assert!(claimed.contains(&root.join("done")));
        assert!(!claimed.contains(&root.join("orphan")));
    }

    // Storage unavailable at submit: the crate holds the job, the registry shows it, and a
    // cancel withdraws it so it never lands.
    #[test]
    fn a_cancelled_held_submission_never_lands() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = gated_store(dir.path());
        let shared = shared_on(store.clone());
        gate(&store, true);
        let admission = shared.submit(&queued_job("held")).expect("submit");
        assert!(
            matches!(admission, Admission::Held),
            "the crate holds the job"
        );
        assert_eq!(shared.snapshot().len(), 1, "a held job is visible");
        assert_eq!(store.provisional_jobs().len(), 1);

        shared.cancel_job("held");
        assert_eq!(shared.snapshot()[0].stage, Stage::Cancelled);
        assert!(
            store.provisional_jobs().is_empty(),
            "the held job was withdrawn"
        );
        gate(&store, false);
        store.flush_deferred();
        assert!(
            store.get_by_request("held").is_err(),
            "a cancelled job landed"
        );
    }

    // A removed held submission is withdrawn too, so it cannot come back as a row.
    #[test]
    fn a_removed_held_submission_never_lands() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = gated_store(dir.path());
        let shared = shared_on(store.clone());
        gate(&store, true);
        shared.submit(&queued_job("held-rm")).expect("submit");
        shared.remove_job("held-rm");
        assert!(shared.snapshot().is_empty());
        gate(&store, false);
        store.flush_deferred();
        assert!(
            store.get_by_request("held-rm").is_err(),
            "a removed job landed"
        );
    }

    // Storage returns: the held submission is stored and handed to the pool. This test runs
    // no pool, so the hand-off fails visibly instead of leaving the job queued forever.
    #[test]
    fn a_held_submission_is_handed_to_the_pool_once_it_lands() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = gated_store(dir.path());
        let shared = shared_on(store.clone());
        gate(&store, true);
        shared.submit(&queued_job("held-ok")).expect("submit");
        assert!(
            store.get_by_request("held-ok").is_err(),
            "not stored while storage is down"
        );

        gate(&store, false);
        shared.retry_pending();
        assert!(
            store.get_by_request("held-ok").is_ok(),
            "the held job never landed"
        );
        assert!(lock(&shared.pending).provisional.is_empty());
        let job = shared.snapshot().pop().expect("job");
        assert_eq!(job.stage, Stage::Error, "no pool to hand it to");
        assert_eq!(job.error.as_deref(), Some("not_running"));
    }

    // A checkpoint and then the outcome while storage is down: the outcome is what lands, not
    // the older checkpoint the crate also holds.
    #[test]
    fn a_held_checkpoint_never_overwrites_the_outcome() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = gated_store(dir.path());
        let shared = shared_on(store.clone());
        let Admission::Stored(uuid) = shared.submit(&queued_job("late")).expect("submit") else {
            panic!("storage is up: the job is stored");
        };
        gate(&store, true);
        shared.apply_progress(&uuid, Stage::Transcribing, 50);
        let info = shared.info(&uuid).expect("info");
        shared
            .conclude(&uuid, ended(info, Stage::Done), true)
            .expect("outcome");
        shared.persist_outcome(&uuid);

        gate(&store, false);
        for _ in 0..3 {
            shared.retry_pending();
        }
        let rec = store.record(&uuid).expect("record");
        assert_eq!(rec.job.status, COMPLETE, "the outcome never landed");
        let stored = job_info(&rec).expect("info");
        assert_eq!(
            stored.stage,
            Stage::Done,
            "an older checkpoint overwrote the outcome"
        );
    }

    // A removal storage refuses is held and lands later; the job does not come back.
    #[test]
    fn a_removal_refused_by_storage_lands_later() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = gated_store(dir.path());
        seed(&store, &queued_job("gone"));
        let shared = shared_on(store.clone());
        gate(&store, true);
        shared.remove_job("gone");
        assert!(shared.snapshot().is_empty());
        assert!(
            store.get_by_request("gone").is_ok(),
            "storage was down: the row is still there"
        );
        gate(&store, false);
        shared.retry_pending();
        assert!(
            store.get_by_request("gone").is_err(),
            "the held delete never landed"
        );
    }

    // The engine is going down and its tools were just killed: a tool failure is the shutdown,
    // not the job's. Nothing terminal is recorded and the runner pauses the job (retryable
    // handoff, no attempt spent) for the next start.
    #[test]
    fn a_tool_failure_during_shutdown_keeps_the_job_recoverable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (store, _) = open_store(&dir.path().join("queue.db"), None).expect("store");
        let shared = shared_on(Arc::new(store));
        let Admission::Stored(uuid) = shared.submit(&queued_job("stop")).expect("submit") else {
            panic!("storage is up: the job is stored");
        };
        shared.gate.request_handoff();
        let failed = shared.finish(
            &uuid,
            Err(ExtractionError::other("tool killed".to_string())),
        );
        let Err(err) = failed else {
            panic!("a shutdown failure must not settle the job");
        };
        assert_eq!(err.code, rightkit_job_queue::HOST_HANDOFF);
        assert!(err.retryable);
        assert_eq!(
            shared.info(&uuid).expect("info").stage,
            Stage::Queued,
            "nothing terminal was recorded"
        );
    }

    // Ending a running job's tool frees its slot: the job waiting behind it must stay waiting,
    // or it starts a tool after the tools were ended.
    #[test]
    fn a_waiting_job_does_not_start_during_shutdown() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (store, _) = open_store(&dir.path().join("queue.db"), None).expect("store");
        let shared = shared_on(Arc::new(store));
        let stored = |id: &str| match shared.submit(&queued_job(id)).expect("submit") {
            Admission::Stored(uuid) => uuid,
            _ => panic!("storage is up: the job is stored"),
        };
        let (waiting, cancelled) = (stored("waiting"), stored("cancelled"));
        assert!(matches!(shared.start_run(&waiting), Ok(Some(_))));

        shared.cancel_job("cancelled");
        shared.gate.request_handoff();
        let Err(err) = shared.start_run(&waiting) else {
            panic!("a job started while the engine was going down");
        };
        assert_eq!(err.code, rightkit_job_queue::HOST_HANDOFF);
        assert!(err.retryable);
        assert_eq!(shared.info(&waiting).expect("info").stage, Stage::Queued);
        // A cancelled job is let through to its Cancelled end.
        assert!(shared.start_run(&cancelled).is_ok());
    }

    // A user cancel still ends Cancelled while the engine is shutting down.
    #[test]
    fn a_cancel_during_shutdown_is_still_a_cancel() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (store, _) = open_store(&dir.path().join("queue.db"), None).expect("store");
        let shared = shared_on(Arc::new(store));
        let Admission::Stored(uuid) = shared.submit(&queued_job("stop-cancel")).expect("submit")
        else {
            panic!("storage is up: the job is stored");
        };
        shared.cancel_job("stop-cancel");
        shared.gate.request_handoff();
        let settled = shared.finish(&uuid, Err(ExtractionError::cancelled()));
        assert!(settled.is_ok(), "a cancel settles even during shutdown");
        assert_eq!(shared.info(&uuid).expect("info").stage, Stage::Cancelled);
    }
}
