use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rightkit_db::rusqlite::{self, params, Connection, OptionalExtension, Row};
use rightkit_db::{
    column_exists, write_txn, DbError, DbOptions, DurabilityProfile, RecoveryAction,
    RecoveryPolicy, StorageProblem, UnreadableCause, UnreadablePolicy,
};
use serde_json::{json, Value};

use crate::config::{Ext, StatusModel, StoreConfig};
use crate::error::{JobError, JobResult};

pub const QUEUED: &str = "queued";
pub const RUNNING: &str = "running";
/// The standard held status of an outcome nobody can vouch for: the effect may have happened.
/// Declare it with `StatusModel::with_uncertain`; it is where a `Recovery::Uncertain` job parks.
pub const UNCERTAIN: &str = "uncertain";
pub const COMPLETE: &str = "complete";
pub const FAILED: &str = "failed";
pub const CANCELLED: &str = "cancelled";

/// Progress events kept per job (oldest are dropped).
pub const MAX_EVENTS: i64 = 200;

/// Crate-owned side table: one row per counted external submission attempt.
pub const SUBMISSIONS_TABLE: &str = "rk_job_submissions";

mod delete;
pub use delete::{DeleteOptions, DeleteReport, DELETING_TABLE, PATH_OUTSIDE_ROOT};
mod import;
pub use import::{ImportOptions, ImportRecord, Imported, MAX_IMPORT_BATCH};
mod page;
pub use page::{Cursor, ListPage};
mod deferred;
pub use deferred::{
    Admitted, DeferredFlush, DeferredKind, DeferredOp, DeleteLater, ProvisionalJob,
    MAX_DEFERRED_OPS,
};
mod outbox;
pub use outbox::{OutboxEntry, MAX_OUTBOX_READ, OUTBOX_CURSOR_TABLE, OUTBOX_TABLE, OWNER_TABLE};
mod table;
pub use table::{DeleteMode, Expect, JobTable};
mod query;
pub use query::{JobCursor, JobOrder, JobPage, JobQuery, DEFAULT_QUERY_LIMIT, MAX_QUERY_LIMIT};
mod settle;
pub(crate) use settle::{is_storage_error, projected, LifecycleEvent, Settle, SettleRequest};
pub use settle::{
    FlushReport, Settlement, SettlementShutdown, UnsettledJob, MAX_PENDING_SETTLEMENTS,
    MAX_PENDING_SETTLEMENT_BYTES,
};

/// Indexes of the job table `t`. The default table keeps the names every earlier version used.
fn core_index_sql(t: &str) -> String {
    let (status, created, both) = if t == crate::config::DEFAULT_JOBS_TABLE {
        (
            "jobs_status".to_string(),
            "rk_jobs_created".to_string(),
            "rk_jobs_status_created".to_string(),
        )
    } else {
        (
            format!("{t}_status"),
            format!("rk_{t}_created"),
            format!("rk_{t}_status_created"),
        )
    };
    format!(
        "CREATE INDEX IF NOT EXISTS {status} ON {t}(status);
CREATE INDEX IF NOT EXISTS {created} ON {t}(created_at);
CREATE INDEX IF NOT EXISTS {both} ON {t}(status, created_at);"
    )
}

const CORE_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS job_events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  job_id TEXT NOT NULL,
  at TEXT NOT NULL,
  status TEXT NOT NULL,
  stage TEXT NOT NULL,
  attempt INTEGER NOT NULL,
  progress REAL,
  message TEXT
);
CREATE INDEX IF NOT EXISTS job_events_job ON job_events(job_id, seq);
";

const SUBMISSIONS_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS rk_job_submissions (
  job_id TEXT NOT NULL,
  attempt INTEGER NOT NULL,
  idempotency_key TEXT NOT NULL,
  state TEXT NOT NULL,
  external_id TEXT,
  error_json TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (job_id, attempt)
);
";

/// Crate-owned side table: per-job recovery class and single-flight key. A job without a row is
/// `Recovery::Resume` with no key, which is every job written before this table existed.
pub const META_TABLE: &str = "rk_job_meta";

const META_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS rk_job_meta (
  job_id TEXT PRIMARY KEY,
  recovery TEXT NOT NULL DEFAULT 'resume',
  flight_key TEXT
);
CREATE INDEX IF NOT EXISTS rk_job_meta_flight ON rk_job_meta(flight_key) WHERE flight_key IS NOT NULL;
";

/// What may happen to a job after its runner is lost (crash, or a lock that is free again while
/// the job is still non-terminal). Chosen at submit and stored with the job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Recovery {
    /// Run the job again from `Runner::resume_recoverable` / `Runner::run` (the behaviour of
    /// every earlier version).
    #[default]
    Resume,
    /// Never hand the job to a handler a second time. Once an attempt has begun, a lost runner
    /// (or a retryable handler error) fails the job with the `interrupted` error; for effects
    /// that must not repeat: uninstall, cleanup apply, package upgrades. A job that never began
    /// an attempt still runs normally.
    Never,
    /// As [`Recovery::Never`] (never handed to a handler a second time once an attempt began),
    /// but a lost runner, or a retryable handler error, parks the job in the held
    /// [`UNCERTAIN`] status instead of failing it: the effect may or may not have happened, and
    /// an operator or an outside receipt check settles it with [`JobStore::resolve`]
    /// (`Adopt`: it did happen; `Abandon`: it did not and the job is given up; `Resubmit`: it did
    /// not, run it again, which also returns the job to `Recovery::Resume`). Needs
    /// `StatusModel::with_uncertain`; a submit with this class on a store without it is refused
    /// with `bad_input`.
    Uncertain,
}

impl Recovery {
    /// True when a started job of this class is never handed to a handler again.
    pub(crate) fn never_reruns(self) -> bool {
        matches!(self, Recovery::Never | Recovery::Uncertain)
    }
    fn as_str(self) -> &'static str {
        match self {
            Recovery::Resume => "resume",
            Recovery::Never => "never",
            Recovery::Uncertain => "uncertain",
        }
    }
    /// An unknown stored value (written by a newer version) reads as the safe class.
    fn parse(s: &str) -> Self {
        match s {
            "resume" => Recovery::Resume,
            "uncertain" => Recovery::Uncertain,
            _ => Recovery::Never,
        }
    }
}

/// Which jobs' files [`JobStore::claimed_paths_with`] and `Runner::sweep_unclaimed_with` treat
/// as owned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ClaimScope {
    /// The artifact paths of every job still in the store, terminal or not, and the per-job
    /// scratch directory `<scratch_root>/<job_id>` of each when [`StoreConfig::scratch_root`] is
    /// set. A finished job that keeps its media directory until it is deleted or pruned keeps
    /// that directory out of a sweep.
    All,
    /// The artifact paths of the non-terminal jobs (held ones included): what
    /// [`JobStore::claimed_paths`] and `Runner::sweep_unclaimed` have always claimed. The files
    /// of a finished job are unclaimed and a sweep may remove them.
    #[default]
    NonTerminal,
}

/// Terminal jobs to drop. At least one limit is required; a job matching either limit goes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrunePolicy {
    older_than: Option<Duration>,
    keep_latest: Option<usize>,
    keep_total: Option<usize>,
}

impl PrunePolicy {
    pub fn new() -> Self {
        Self::default()
    }
    /// Drop terminal jobs whose `updated_at` is older than `d`.
    pub fn older_than(mut self, d: Duration) -> Self {
        self.older_than = Some(d);
        self
    }
    /// Keep only the `n` newest terminal jobs (newest by `created_at`, as in `list`).
    pub fn keep_latest(mut self, n: usize) -> Self {
        self.keep_latest = Some(n);
        self
    }
    /// Bound the terminal rows to `n`: keep the `n` newest by `created_at` and drop the rest.
    /// Active (non-terminal) jobs neither count toward the bound nor are ever removed by it, so
    /// a table with more than `n` active jobs still keeps its newest `n` terminal rows. A
    /// terminal row whose runner has not yet finished announcing it is skipped (see
    /// [`JobStore::prune`]).
    ///
    /// Changed from the unpublished 0.2.9 text, which bounded the whole table to `n` and so
    /// dropped every terminal row once `n` jobs were active. The bound is now the same as
    /// [`PrunePolicy::keep_latest`]`(n)`; the name stays for apps that adopted it.
    pub fn keep_total(mut self, n: usize) -> Self {
        self.keep_total = Some(n);
        self
    }
}

/// How an operator or an outside check settles a held job (see [`JobStore::resolve`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Resolution {
    /// The outcome is known to be "not submitted": mark the submission failed, clear the
    /// external id and move the job to the given status so a new attempt can be counted.
    Resubmit,
    /// Give up: the job ends `failed` with this error.
    Abandon(JobError),
    /// The outside system did the work: the job ends `complete` with this result.
    Adopt(Value),
}

/// What a prune removed. Artifact files are never touched by `prune`: the crate indexes files the
/// handler wrote and does not own them, so the caller deletes `artifacts[..].path` if it wants
/// them gone. (`delete` removes them when the store has roots configured.)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PruneReport {
    /// Ids of the removed jobs.
    pub jobs: Vec<String>,
    /// Progress events removed.
    pub events: usize,
    /// Artifact rows removed, with the paths of their files.
    pub artifacts: Vec<Artifact>,
    /// Rows removed from the submissions side table.
    pub submissions: usize,
}

/// Options for [`JobStore::submit_with`].
#[derive(Debug, Clone, Default)]
pub struct SubmitOptions {
    pub recovery: Recovery,
    /// Latest-wins key: this submit replaces every non-terminal job submitted with the same key.
    pub single_flight: Option<String>,
    /// Prune terminal jobs in the submit transaction, before the new job is inserted.
    pub prune: Option<PrunePolicy>,
    /// The id the new job gets, instead of a generated one (a persisted, derived id such as one
    /// computed from a calendar entry's revision). A plain portable path component (the lock
    /// directory and the scratch layout use it as a file name), else `bad_input`. An id that is
    /// already stored is refused with `job_exists` and nothing is written; a repeated
    /// `request_id` still returns the existing job (`deduplicated`) first.
    pub job_id: Option<String>,
}

impl SubmitOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn recovery(mut self, r: Recovery) -> Self {
        self.recovery = r;
        self
    }
    /// Single-flight, latest-wins: see [`JobStore::submit_with`].
    pub fn single_flight(mut self, key: impl Into<String>) -> Self {
        self.single_flight = Some(key.into());
        self
    }
    pub fn prune(mut self, p: PrunePolicy) -> Self {
        self.prune = Some(p);
        self
    }
    /// Give the new job this id: see [`SubmitOptions::job_id`].
    pub fn job_id(mut self, id: impl Into<String>) -> Self {
        self.job_id = Some(id.into());
        self
    }
}

/// Result of [`JobStore::submit_with`].
#[derive(Debug, Clone)]
pub struct Submitted {
    pub record: JobRecord,
    /// The `request_id` already existed; nothing else happened.
    pub deduplicated: bool,
    /// Jobs the single-flight key replaced (now `cancelled` with error code `superseded`).
    pub superseded: Vec<String>,
    pub pruned: PruneReport,
}

/// In-memory cancel flag of one job: the fast path. `true` is certain; `false` only says no
/// cancel was seen in this process. The database status stays the source of truth (another
/// process cancels through it), so a handler that must notice a cross-process cancel also polls
/// [`crate::JobControl::is_cancelled`] or [`crate::JobControl::step_boundary`], which read the
/// database and set this flag when they find the job cancelled.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// One atomic load.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    /// The shared flag, for code that takes an `Arc<AtomicBool>` (e.g. a media cancellation).
    pub fn flag(&self) -> Arc<AtomicBool> {
        self.0.clone()
    }
    pub(crate) fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Counters of [`JobStore::progress_fenced`] since the store opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProgressStats {
    /// Progress events written (flushed ticks included).
    pub written: u64,
    /// Ticks replaced by a newer one before they were written.
    pub coalesced: u64,
    /// Events written with relaxed durability.
    pub relaxed_writes: u64,
}

#[derive(Debug)]
struct Pending {
    generation: i64,
    stage: String,
    progress: Option<f64>,
    message: Option<String>,
}

#[derive(Debug, Default)]
struct ProgState {
    last_write: Option<Instant>,
    pending: Option<Pending>,
}

/// Current UTC time as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_utc(secs)
}

/// Format Unix seconds as `YYYY-MM-DDTHH:MM:SSZ` (proleptic Gregorian, UTC).
fn format_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant): days since 1970-01-01 -> y/m/d.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

#[derive(Debug, Clone)]
pub struct Job {
    pub job_id: String,
    pub request_id: Option<String>,
    pub kind: String,
    pub request: Value,
    pub status: String,
    pub attempts: i64,
    pub error: Option<Value>,
    pub result: Option<Value>,
    pub acked_by: Option<String>,
    pub acked_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl Job {
    pub fn is_terminal(&self) -> bool {
        StatusModel::is_terminal(&self.status)
    }
    /// Wire record for status/list. Requests must not carry secrets.
    pub fn to_value(&self) -> Value {
        json!({
            "job_id": self.job_id, "request_id": self.request_id, "kind": self.kind,
            "request": self.request, "status": self.status, "attempts": self.attempts,
            "error": self.error, "acked_by": self.acked_by, "acked_at": self.acked_at,
            "created_at": self.created_at, "updated_at": self.updated_at,
        })
    }
}

/// A job plus its declared extension columns.
#[derive(Debug, Clone)]
pub struct JobRecord {
    pub job: Job,
    pub ext: Ext,
}

impl JobRecord {
    /// [`Job::to_value`] with every extension column as a top-level field.
    pub fn to_value(&self) -> Value {
        let mut v = self.job.to_value();
        for (k, x) in &self.ext {
            v[k] = x.clone();
        }
        v
    }
    pub fn ext_str(&self, name: &str) -> Option<&str> {
        self.ext.get(name).and_then(Value::as_str)
    }
    pub fn ext_f64(&self, name: &str) -> Option<f64> {
        self.ext.get(name).and_then(Value::as_f64)
    }
}

const COLS: &str = "job_id, request_id, kind, request_json, status, attempts, error_json, result_json, acked_by, acked_at, created_at, updated_at";
const NCORE: usize = 12;

fn parse(s: Option<String>) -> Option<Value> {
    s.and_then(|x| serde_json::from_str(&x).ok())
}

fn row(r: &Row) -> rusqlite::Result<Job> {
    Ok(Job {
        job_id: r.get(0)?,
        request_id: r.get(1)?,
        kind: r.get(2)?,
        request: parse(r.get(3)?).unwrap_or(Value::Null),
        status: r.get(4)?,
        attempts: r.get(5)?,
        error: parse(r.get(6)?),
        result: parse(r.get(7)?),
        acked_by: r.get(8)?,
        acked_at: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
    })
}

#[derive(Debug, Clone)]
pub struct NewJob {
    pub request_id: Option<String>,
    pub kind: String,
    pub request: Value,
}

/// Which jobs a listing returns, newest first. `limit` is the page size (default 50, clamped to
/// 1..=1000). To read past one page, pass the previous page's [`Cursor`] to
/// [`JobStore::list_page`]; the cursor is not a field here because apps build this struct as a
/// full literal.
#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    pub limit: Option<i64>,
    pub status: Option<String>,
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub seq: i64,
    pub job_id: String,
    pub at: String,
    pub status: String,
    pub stage: String,
    pub attempt: i64,
    pub progress: Option<f64>,
    pub message: Option<String>,
}

impl Event {
    pub fn to_value(&self) -> Value {
        let mut v = json!({
            "event": "job.progress", "seq": self.seq, "job_id": self.job_id,
            "status": self.status, "stage": self.stage, "attempt": self.attempt, "at": self.at,
        });
        if let Some(p) = self.progress {
            v["progress"] = json!(p);
        }
        if let Some(m) = &self.message {
            v["message"] = json!(m);
        }
        v
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub artifact_id: String,
    pub job_id: String,
    pub path: String,
    pub sha256: String,
    pub bytes: i64,
    pub mime: String,
}

impl Artifact {
    /// Default wire shape (`artifact_id`). See [`JobStore::artifact_value`]
    /// for the configured wire id.
    pub fn to_value(&self) -> Value {
        json!({"artifact_id": self.artifact_id, "job_id": self.job_id, "path": self.path,
               "sha256": self.sha256, "bytes": self.bytes, "mime": self.mime})
    }
}

/// A requested store change, validated against the [`StatusModel`] and run
/// with the [`crate::StoreHook`] in one write transaction.
#[derive(Debug, Clone, Default)]
pub struct Transition {
    /// New status (`None`: keep the current one).
    pub to: Option<String>,
    /// Count one attempt (fires `StoreHook::on_attempt`).
    pub count_attempt: bool,
    /// Extension columns to set.
    pub ext: Ext,
    /// `Some(None)` clears the stored error, `Some(Some(v))` sets it.
    pub error: Option<Option<Value>>,
    pub result: Option<Value>,
}

impl Transition {
    pub fn to(status: impl Into<String>) -> Self {
        Self {
            to: Some(status.into()),
            ..Self::default()
        }
    }
    pub fn keep() -> Self {
        Self::default()
    }
    pub fn count_attempt(mut self) -> Self {
        self.count_attempt = true;
        self
    }
    pub fn set(mut self, column: impl Into<String>, v: impl Into<Value>) -> Self {
        self.ext.insert(column.into(), v.into());
        self
    }
    pub fn error(mut self, e: Option<Value>) -> Self {
        self.error = Some(e);
        self
    }
    pub fn result(mut self, v: Value) -> Self {
        self.result = Some(v);
        self
    }
}

/// What a caller must do for the next external submission of a job (see
/// [`JobStore::begin_submission`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Submission {
    /// The external system already holds this job (stored external id):
    /// poll it; never submit again.
    Resume { external_id: String, attempt: i64 },
    /// Submit `attempt` with `idempotency_key`. `replay` is true when a
    /// previous process counted this attempt and died before recording the
    /// external id: the attempt, its key and its hook effects (e.g. spend
    /// reservation) are reused rather than repeated.
    Submit {
        attempt: i64,
        idempotency_key: String,
        replay: bool,
    },
    /// Every allowed attempt was used.
    Exhausted { attempts: i64 },
}

/// One row of the crate-owned submissions side table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmissionRecord {
    pub job_id: String,
    pub attempt: i64,
    pub idempotency_key: String,
    /// `pending`, `accepted`, or `failed`.
    pub state: String,
    pub external_id: Option<String>,
}

/// What opening did to an existing database (all additive).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Adoption {
    /// The `jobs` table existed before this open.
    pub existing_jobs_table: bool,
    /// Columns added, as `table.column`.
    pub added_columns: Vec<String>,
}

/// What [`JobStore::open_recovering_unreadable`] did to open the store.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenRecovery {
    /// Where the old database file went, when it was set aside.
    pub quarantined: Option<PathBuf>,
    /// Whether the database opened as it was, was corrupt, or could not be read.
    pub action: RecoveryAction,
}

/// SQLite job store. One database may be shared by several processes (GUI
/// sidecar plus CLI invocations): WAL plus a busy timeout via `rightkit-db`.
pub struct JobStore {
    conn: Mutex<Connection>,
    cfg: StoreConfig,
    table: JobTable,
    adoption: Adoption,
    /// The connection runs in WAL mode (relaxed progress durability is only safe there).
    wal: bool,
    base_sync: DurabilityProfile,
    prog: Mutex<HashMap<String, ProgState>>,
    cancels: Mutex<HashMap<String, CancelToken>>,
    st_written: AtomicU64,
    st_coalesced: AtomicU64,
    st_relaxed: AtomicU64,
    /// Terminal writes held for a later retry, and jobs being announced (see `store/settle.rs`).
    settle: settle::SettleState,
    /// Admissions, extension writes and deletes held while storage was unavailable (see
    /// `store/deferred.rs`).
    deferred: deferred::DeferredState,
}

impl JobStore {
    pub fn open(path: impl AsRef<Path>) -> JobResult<Self> {
        Self::open_configured(path, StoreConfig::default())
    }

    pub fn open_with(options: &DbOptions) -> JobResult<Self> {
        Self::open_with_config(options, StoreConfig::default())
    }

    /// [`JobStore::open`] with extension points (full durability, parent dir created).
    pub fn open_configured(path: impl AsRef<Path>, cfg: StoreConfig) -> JobResult<Self> {
        if let Some(dir) = path.as_ref().parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut options = DbOptions::new(path.as_ref());
        options.durability = DurabilityProfile::Full;
        Self::open_with_config(&options, cfg)
    }

    /// Open, creating or additively migrating the schema to `cfg`. An existing
    /// database (e.g. GenRight's) is adopted in place: missing columns are
    /// added, nothing is dropped, rewritten, or renamed.
    pub fn open_with_config(options: &DbOptions, cfg: StoreConfig) -> JobResult<Self> {
        cfg.validate()?;
        let conn = retry_busy_db(&options.path, || options.open_writer())?;
        Self::finish_open(options, cfg, conn)
    }

    /// [`JobStore::open_with_config`] that survives an unreadable database file: with a
    /// `policy` that allows it, the file is moved aside (see `DbOptions::open_writer_recovering`)
    /// and a fresh store is created at the same path. Returns the store and where the old file
    /// went (`None` when the database opened normally).
    pub fn open_recovering(
        options: &DbOptions,
        cfg: StoreConfig,
        policy: RecoveryPolicy,
    ) -> JobResult<(Self, Option<PathBuf>)> {
        cfg.validate()?;
        let outcome = retry_busy_db(&options.path, || options.open_writer_recovering(policy))?;
        let quarantined = outcome.quarantined;
        let store = Self::finish_open(options, cfg, outcome.conn)?;
        Ok((store, quarantined))
    }

    /// [`JobStore::open_recovering`] that also decides what to do with a database that cannot be
    /// *read* (permission denied, an I/O read error), as opposed to one that is corrupt.
    ///
    /// - Corrupt (not a database, failed integrity check): decided by `policy`, as in
    ///   `open_recovering`; reported as `RecoveryAction::QuarantinedCorrupt`.
    /// - Unreadable: decided by `unreadable`. The default `UnreadablePolicy::Fail` fails with
    ///   `db_unreadable` ([`crate::DB_UNREADABLE`], the message names the cause) and never touches
    ///   the file; `QuarantineAfter { attempts }` sets the file aside only after that many
    ///   consecutive failed opens, and only for a permission or read failure of this file. A
    ///   full disk, a read-only filesystem, a dropped share, a lock or a missing file never count
    ///   and never move anything.
    /// - A busy or locked database is retried for up to 30 seconds, as in every open.
    ///
    /// Returns the store and an [`OpenRecovery`]: `quarantined` is where the old file went, and
    /// the original bytes are kept under it. `rightkit_job_queue::db` re-exports the policy types.
    pub fn open_recovering_unreadable(
        options: &DbOptions,
        cfg: StoreConfig,
        policy: RecoveryPolicy,
        unreadable: UnreadablePolicy,
    ) -> JobResult<(Self, OpenRecovery)> {
        cfg.validate()?;
        let outcome = backoff(
            || options.open_writer_recovering_unreadable(policy, unreadable),
            |e| match e {
                DbError::Sqlite(s) => is_busy(s),
                DbError::Unreadable { cause, .. } => matches!(
                    cause,
                    UnreadableCause::StorageUnavailable(StorageProblem::LockedOrBusy)
                ),
                _ => false,
            },
        )
        .map_err(|e| JobError::from_open(e, &options.path))?;
        let recovery = OpenRecovery {
            quarantined: outcome.quarantined,
            action: outcome.action,
        };
        let store = Self::finish_open(options, cfg, outcome.conn)?;
        Ok((store, recovery))
    }

    fn finish_open(options: &DbOptions, cfg: StoreConfig, mut conn: Connection) -> JobResult<Self> {
        let adoption = retry_busy(|| init_schema(&conn, &cfg))??;
        for sql in &cfg.app_schema {
            retry_busy(|| conn.execute_batch(sql))?;
        }
        if let Some(v) = cfg.user_version {
            retry_busy(|| {
                let tx = write_txn(&mut conn).map_err(db_to_sqlite)?;
                tx.pragma_update(None, "user_version", v)?;
                tx.commit()
            })?;
        }
        let wal = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .map(|m| m.eq_ignore_ascii_case("wal"))
            .unwrap_or(false);
        let table = JobTable::from_validated(&cfg);
        let store = Self {
            conn: Mutex::new(conn),
            cfg,
            table,
            adoption,
            wal,
            base_sync: options.durability,
            prog: Mutex::new(HashMap::new()),
            cancels: Mutex::new(HashMap::new()),
            st_written: AtomicU64::new(0),
            st_coalesced: AtomicU64::new(0),
            st_relaxed: AtomicU64::new(0),
            settle: settle::SettleState::new(&options.path),
            deferred: deferred::DeferredState::default(),
        };
        // A terminal write an earlier run could not store (see `store/settle.rs`) lands now.
        // Fails the open when the journal directory exists and cannot be listed: see there.
        store.replay_journal()?;
        Ok(store)
    }

    pub fn config(&self) -> &StoreConfig {
        &self.cfg
    }
    pub fn adoption(&self) -> &Adoption {
        &self.adoption
    }

    fn c(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The job table's operations without this store's connection: pass them a connection or
    /// transaction of your own to commit job writes together with the app's (see [`JobTable`]).
    /// The same configuration, so the same table, columns, status model and hook.
    pub fn table(&self) -> &JobTable {
        &self.table
    }

    /// The job table name (see [`StoreConfig::jobs_table`]).
    fn jt(&self) -> &str {
        self.table.name()
    }

    fn record_row(&self, r: &Row) -> rusqlite::Result<JobRecord> {
        self.table.record_row(r)
    }

    fn load(&self, conn: &Connection, job_id: &str) -> JobResult<JobRecord> {
        self.table.load(conn, job_id)
    }

    /// Jobs whose due column (see [`StoreConfig::due_column`]) is `<= now`, oldest due first:
    /// [`JobTable::due`] on the store's connection. `now` is injected.
    pub fn due(&self, now: &Value, limit: usize) -> JobResult<Vec<JobRecord>> {
        self.table.due(&self.c(), now, limit)
    }

    /// Run `f` inside one write transaction on the store's connection (app-owned
    /// tables such as a spend ledger or settings). Commits on `Ok`, rolls back on `Err`.
    pub fn write<T>(&self, f: impl FnOnce(&Connection) -> JobResult<T>) -> JobResult<T> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    /// Read through the store's connection.
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> JobResult<T>) -> JobResult<T> {
        f(&self.c())
    }

    /// Insert a job in the initial status, or return the existing one for the
    /// same `request_id` (the mapping lives in the same transaction as the row).
    /// Returns `(job, deduplicated)`.
    pub fn submit(&self, n: &NewJob) -> JobResult<(Job, bool)> {
        self.submit_ext(n, &Ext::new()).map(|(r, d)| (r.job, d))
    }

    /// [`JobStore::submit`] with extension column values. `StoreHook::on_create`
    /// runs in the insert transaction; its error rolls the insert back.
    pub fn submit_ext(&self, n: &NewJob, ext: &Ext) -> JobResult<(JobRecord, bool)> {
        self.submit_with(n, ext, &SubmitOptions::default())
            .map(|s| (s.record, s.deduplicated))
    }

    /// [`JobStore::submit_ext`] with a recovery class, a single-flight key and/or a prune bound,
    /// all applied in the one submit transaction.
    ///
    /// - A repeated `request_id` returns the existing job (`deduplicated`) and does nothing else:
    ///   no prune, no supersede, and the stored class of the original stands.
    /// - `prune` runs before the insert (so it never sees the new job or the jobs this submit
    ///   supersedes) and reports what it removed in [`Submitted::pruned`].
    /// - `single_flight(key)`: every non-terminal job stored with the same key is cancelled in
    ///   this transaction, with error code `superseded` naming the new job, a `superseded` event,
    ///   and `StoreHook::on_transition`. A job that has not started will never reach a handler. A
    ///   running one is cancelled in the database at once and its in-process [`CancelToken`] is set
    ///   after the commit; its handler keeps running until it next checks, and whatever it
    ///   returns is discarded (the job is already terminal). Nothing waits for it to stop: take
    ///   the job's [`crate::JobLocks`] lock to know its runner has gone. The new job is returned
    ///   at once and may be run immediately.
    pub fn submit_with(&self, n: &NewJob, ext: &Ext, opts: &SubmitOptions) -> JobResult<Submitted> {
        self.submit_with_id(n, ext, opts, None)
    }

    /// [`JobStore::submit_with`] under a chosen job id (`None`: a new one). A held admission
    /// (see `store/deferred.rs`) lands under the id it was given when it was admitted.
    pub(crate) fn submit_with_id(
        &self,
        n: &NewJob,
        ext: &Ext,
        opts: &SubmitOptions,
        preset_id: Option<&str>,
    ) -> JobResult<Submitted> {
        let (names, vals) = self.table.encode_new_ext(ext)?;
        if opts.single_flight.as_deref() == Some("") {
            return Err(JobError::bad_input("single-flight key is empty"));
        }
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        if let Some(rid) = &n.request_id {
            let found = tx
                .query_row(
                    &format!(
                        "SELECT {} FROM {} WHERE request_id=?1",
                        self.table.select(),
                        self.jt()
                    ),
                    [rid],
                    |r| self.record_row(r),
                )
                .optional()?;
            if let Some(j) = found {
                return Ok(Submitted {
                    record: j,
                    deduplicated: true,
                    superseded: vec![],
                    pruned: PruneReport::default(),
                });
            }
        }
        let pruned = match &opts.prune {
            Some(p) => self.prune_in(&tx, p)?,
            None => PruneReport::default(),
        };
        let (rec, superseded) = self
            .table
            .insert_flow(&tx, n, opts, preset_id, &names, vals)?;
        tx.commit()?;
        drop(conn);
        for old_id in &superseded {
            self.settle(old_id, true);
        }
        for gone in &pruned.jobs {
            self.settle(gone, false);
        }
        self.after_write();
        Ok(Submitted {
            record: rec,
            deduplicated: false,
            superseded,
            pruned,
        })
    }

    /// Record a submission that was refused before it could run (for example an entitlement
    /// check the app made first) as a `failed` job carrying `error`, so it shows in the job list
    /// with its reason. The insert, `StoreHook::on_create`, the move to `failed`
    /// (`StoreHook::on_transition`) and a `rejected` event commit in one transaction: a crash
    /// never leaves a runnable job behind. A repeated `request_id` returns the existing job
    /// unchanged. Nothing is ever handed to a handler.
    pub fn submit_rejected(&self, n: &NewJob, ext: &Ext, error: &JobError) -> JobResult<JobRecord> {
        let (names, vals) = self.table.encode_new_ext(ext)?;
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        if let Some(rid) = &n.request_id {
            if let Some(j) = self.table.find_by_request(&tx, rid)? {
                return Ok(j);
            }
        }
        let (id, rec) = self.table.insert_new(&tx, n, &names, vals, None)?;
        let t =
            Transition::to(FAILED).error(Some(error.to_json_with(self.cfg.includes_retryable())));
        let after = self.exec(&tx, &rec, &t)?;
        add_event_on(
            &self.cfg,
            &tx,
            &id,
            None,
            "rejected",
            None,
            None,
            Some(&error.message),
        )?;
        tx.commit()?;
        drop(conn);
        self.settle(&id, false);
        self.after_write();
        Ok(after)
    }

    /// The recovery class stored with the job (`Resume` for any job without one).
    pub fn recovery(&self, job_id: &str) -> JobResult<Recovery> {
        Ok(self.run_class(job_id)?.0)
    }

    /// `(recovery class, attempt generation)`; generation 0 means no attempt ever began.
    pub(crate) fn run_class(&self, job_id: &str) -> JobResult<(Recovery, i64)> {
        self.c()
            .query_row(
                &format!(
                    "SELECT j.attempt_gen, m.recovery FROM {} j \
                     LEFT JOIN rk_job_meta m ON m.job_id=j.job_id WHERE j.job_id=?1",
                    self.jt()
                ),
                [job_id],
                |r| {
                    let gen: i64 = r.get(0)?;
                    let rec: Option<String> = r.get(1)?;
                    Ok((
                        rec.as_deref().map_or(Recovery::Resume, Recovery::parse),
                        gen,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| JobError::new("job_not_found", format!("no such job: {job_id}")))
    }

    /// Fail a started `Recovery::Never` job whose runner is gone: terminal `failed` with the
    /// `interrupted` error and an `interrupted` event, in one transaction with the hook.
    /// `Ok(None)` when the job is already terminal.
    pub(crate) fn interrupt(&self, job_id: &str) -> JobResult<Option<(Job, Event)>> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let before = self.load(&tx, job_id)?;
        if before.job.is_terminal() || self.cfg.statuses.is_held(&before.job.status) {
            return Ok(None);
        }
        let class: Option<String> = tx
            .query_row(
                "SELECT recovery FROM rk_job_meta WHERE job_id=?1",
                [job_id],
                |r| r.get(0),
            )
            .optional()?;
        let uncertain = class.as_deref().map(Recovery::parse) == Some(Recovery::Uncertain);
        let (err, to, stage) = if uncertain {
            (JobError::uncertain(job_id), UNCERTAIN, "uncertain")
        } else {
            (JobError::interrupted(job_id), FAILED, "interrupted")
        };
        let t = Transition::to(to).error(Some(err.to_json_with(self.cfg.includes_retryable())));
        let after = self.exec(&tx, &before, &t)?;
        let ev = add_event_on(
            &self.cfg,
            &tx,
            job_id,
            None,
            stage,
            None,
            None,
            Some(&err.message),
        )?;
        tx.commit()?;
        drop(conn);
        if !uncertain {
            self.settle(job_id, false);
        }
        Ok(Some((after.job, ev)))
    }

    /// Claim the next owner epoch (`StoreConfig::owner_epochs`) in one committed transaction and
    /// return it; see [`JobTable::claim_owner_epoch`]. Call it once when the process that owns
    /// the store starts, before any runner leases a job: every attempt of an older owner is
    /// fenced out with `stale_attempt`.
    pub fn claim_owner_epoch(&self) -> JobResult<i64> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let epoch = self.table.claim_owner_epoch(&tx)?;
        tx.commit()?;
        Ok(epoch)
    }

    /// The current owner epoch (0 before the first claim).
    pub fn owner_epoch(&self) -> JobResult<i64> {
        self.table.owner_epoch(&self.c())
    }

    /// Append an outbox event in its own transaction (`StoreConfig::outbox`). To commit it with
    /// other writes, use [`JobTable::outbox_append`] on your own transaction.
    pub fn outbox_append(
        &self,
        topic: &str,
        job_id: Option<&str>,
        payload: &Value,
    ) -> JobResult<i64> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let seq = self.table.outbox_append(&tx, topic, job_id, payload)?;
        tx.commit()?;
        Ok(seq)
    }

    /// Entries past `after`, oldest first; see [`JobTable::outbox_read`].
    pub fn outbox_read(&self, after: i64, limit: usize) -> JobResult<Vec<OutboxEntry>> {
        self.table.outbox_read(&self.c(), after, limit)
    }

    /// Entries `consumer` has not yet published; see [`JobTable::outbox_pending`].
    pub fn outbox_pending(&self, consumer: &str, limit: usize) -> JobResult<Vec<OutboxEntry>> {
        self.table.outbox_pending(&self.c(), consumer, limit)
    }

    /// Record `consumer` as published up to `seq`; see [`JobTable::outbox_advance`].
    pub fn outbox_advance(&self, consumer: &str, seq: i64) -> JobResult<i64> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let at = self.table.outbox_advance(&tx, consumer, seq)?;
        tx.commit()?;
        Ok(at)
    }

    /// Remove what every consumer has published; see [`JobTable::outbox_prune`].
    pub fn outbox_prune(&self) -> JobResult<usize> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let n = self.table.outbox_prune(&tx)?;
        tx.commit()?;
        Ok(n)
    }

    /// The in-memory cancel flag of `job_id` (created on first use). [`JobStore::cancel`], a
    /// single-flight supersede and [`crate::JobControl::is_cancelled`] set it; it is dropped from
    /// the registry when the job reaches a terminal state (clones stay valid).
    pub fn cancel_token(&self, job_id: &str) -> CancelToken {
        self.cancels
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(job_id.to_string())
            .or_default()
            .clone()
    }

    pub(crate) fn release_cancel_token(&self, job_id: &str) {
        self.cancels
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(job_id);
    }

    /// A job reached a terminal state (or was removed): set its cancel flag when it was
    /// cancelled, forget its in-memory bookkeeping.
    fn settle(&self, job_id: &str, cancelled: bool) {
        let flag = self
            .cancels
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(job_id);
        if let (true, Some(t)) = (cancelled, flag) {
            t.set();
        }
        self.prog
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(job_id);
    }

    // ------------------------------------------------------------- prune ----

    /// Remove terminal jobs matching `policy` (older than `older_than`, or beyond the
    /// `keep_latest` newest) with their events, artifact rows, submission rows and recovery
    /// metadata, in one transaction; the job row and its result go last. Non-terminal jobs are
    /// never touched. Artifact files are not deleted: see [`PruneReport`]. A policy with no limit
    /// is refused (`bad_input`) rather than meaning "everything".
    ///
    /// A terminal row is kept while the runner that wrote its terminal state is still announcing
    /// it (the lifecycle event and the sink call of `Runner::run`), so a prune made from a sink
    /// callback, another thread or a store hook cannot remove a row before its terminal
    /// notification has gone out. This guard lives in the process that runs the job; another
    /// process pruning the same file is not held back.
    pub fn prune(&self, policy: &PrunePolicy) -> JobResult<PruneReport> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let report = self.prune_in(&tx, policy)?;
        tx.commit()?;
        drop(conn);
        for id in &report.jobs {
            self.settle(id, false);
        }
        Ok(report)
    }

    /// Terminal rows only: an active job is never listed, counted or removed. A terminal row
    /// whose runner is still announcing it (a [`DeliveryPin`] is held) stays, but still counts
    /// toward `keep_latest` and `keep_total` so the newest rows keep their place.
    fn prune_in(&self, conn: &Connection, policy: &PrunePolicy) -> JobResult<PruneReport> {
        if policy.older_than.is_none()
            && policy.keep_latest.is_none()
            && policy.keep_total.is_none()
        {
            return Err(JobError::bad_input(
                "prune policy needs older_than, keep_latest and/or keep_total",
            ));
        }
        let announcing = self.delivering_ids();
        let cutoff = policy.older_than.map(|d| {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|n| n.as_secs() as i64)
                .unwrap_or(0);
            format_utc(secs.saturating_sub(d.as_secs().min(i64::MAX as u64) as i64))
        });
        let doomed: Vec<String> = {
            let mut st = conn.prepare(&format!(
                "SELECT job_id, updated_at FROM {} WHERE status IN ('complete','failed','cancelled') \
                 ORDER BY created_at DESC, rowid DESC",
                self.jt()
            ))?;
            let rows = st
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .enumerate()
                .filter(|(rank, (_, updated))| {
                    policy.keep_latest.is_some_and(|k| *rank >= k)
                        || policy.keep_total.is_some_and(|k| *rank >= k)
                        || cutoff.as_deref().is_some_and(|c| updated.as_str() < c)
                })
                .map(|(_, (id, _))| id)
                .filter(|id| !announcing.contains(id))
                .collect()
        };
        self.remove_jobs(conn, doomed)
    }

    /// Delete `doomed` jobs with their events, artifact rows, submission rows and recovery
    /// metadata on `conn`, reporting what went; the job rows go last.
    fn remove_jobs(&self, conn: &Connection, doomed: Vec<String>) -> JobResult<PruneReport> {
        let mut report = PruneReport::default();
        for id in &doomed {
            let mut st =
                conn.prepare(&self.art_sql("WHERE job_id=?1 ORDER BY created_at, rowid"))?;
            let rows = st
                .query_map([id], artifact_row)?
                .collect::<Result<Vec<_>, _>>()?;
            report.artifacts.extend(rows);
        }
        for id in &doomed {
            report.events += conn.execute("DELETE FROM job_events WHERE job_id=?1", [id])?;
            if self.cfg.external_id.is_some() {
                report.submissions +=
                    conn.execute("DELETE FROM rk_job_submissions WHERE job_id=?1", [id])?;
            }
            conn.execute(
                &format!("DELETE FROM {} WHERE job_id=?1", self.cfg.artifacts.table),
                [id],
            )?;
            conn.execute("DELETE FROM rk_job_meta WHERE job_id=?1", [id])?;
            if self.cfg.outbox {
                conn.execute("DELETE FROM rk_outbox WHERE job_id=?1", [id])?;
            }
            conn.execute("DELETE FROM rk_job_deleting WHERE job_id=?1", [id])?;
        }
        for id in &doomed {
            conn.execute(&format!("DELETE FROM {} WHERE job_id=?1", self.jt()), [id])?;
        }
        report.jobs = doomed;
        Ok(report)
    }

    /// Remove one job with its events, artifact rows, submission rows and recovery metadata. When
    /// the store has artifact or scratch roots configured ([`StoreConfig::artifact_root`],
    /// [`StoreConfig::scratch_root`]) the job's artifact files and `<scratch_root>/<job_id>` go
    /// too, inside those roots only; without roots, artifact files are left for the caller (see
    /// [`PruneReport`]). Use [`JobStore::delete_with`] to keep the files or to see what was
    /// removed. A non-terminal job is first moved to `cancelled` (`StoreHook::on_transition`
    /// fires) and its in-process [`CancelToken`] is set after the commit; a running handler is not
    /// waited for, and its later fenced writes fail with `job_not_found`. A held job is refused
    /// (`illegal_transition`): resolve it first. `job_not_found` when there is no such job.
    pub fn delete(&self, job_id: &str) -> JobResult<PruneReport> {
        self.delete_with(job_id, &DeleteOptions::default())
            .map(|r| r.prune)
    }

    /// Paths of the artifacts of every non-terminal job (held ones included), oldest first and
    /// without repeats: files that must not be swept as orphans. The same as
    /// [`JobStore::claimed_paths_with`]`(`[`ClaimScope::NonTerminal`]`)`: the files of a finished
    /// job are not claimed here. An app that keeps finished jobs' media until it deletes the job
    /// uses [`ClaimScope::All`].
    pub fn claimed_paths(&self) -> JobResult<Vec<PathBuf>> {
        self.claimed_paths_with(ClaimScope::NonTerminal)
    }

    /// Paths that must not be swept as orphans, oldest job first and without repeats.
    ///
    /// - [`ClaimScope::NonTerminal`]: the artifact paths of the non-terminal jobs (held ones
    ///   included), as [`JobStore::claimed_paths`].
    /// - [`ClaimScope::All`]: the artifact paths of every job row still in the store, whatever its
    ///   status, followed by `<scratch_root>/<job_id>` of every row when
    ///   [`StoreConfig::scratch_root`] is set. Rows already deleted or pruned claim nothing.
    ///
    /// With [`StoreConfig::work_root`] set, `<work_root>/<request_id>` of each job with a
    /// request id is claimed too: of the non-terminal jobs for `NonTerminal`, of every job
    /// still in the store for `All`.
    pub fn claimed_paths_with(&self, scope: ClaimScope) -> JobResult<Vec<PathBuf>> {
        let conn = self.c();
        let filter = match scope {
            ClaimScope::NonTerminal => format!("WHERE j.status IN {}", self.cfg.statuses.sql_set()),
            ClaimScope::All => String::new(),
        };
        let mut st = conn.prepare(&format!(
            "SELECT a.path FROM {} a JOIN {} j ON j.job_id=a.job_id {filter} \
             ORDER BY j.created_at, j.rowid, a.created_at, a.rowid",
            self.cfg.artifacts.table,
            self.jt(),
        ))?;
        let mut all = st
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(st);
        if scope == ClaimScope::All {
            if let Some(root) = self.cfg.scratch_root_path() {
                let mut st = conn.prepare(&format!(
                    "SELECT job_id FROM {} ORDER BY created_at, rowid",
                    self.jt()
                ))?;
                let ids = st
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                all.extend(
                    ids.into_iter()
                        .map(|id| root.join(id).to_string_lossy().into_owned()),
                );
            }
        }
        if !self.cfg.work_roots.is_empty() {
            let filter = match scope {
                ClaimScope::NonTerminal => {
                    format!("AND status IN {}", self.cfg.statuses.sql_set())
                }
                ClaimScope::All => String::new(),
            };
            let mut st = conn.prepare(&format!(
                "SELECT request_id FROM {jobs} WHERE request_id IS NOT NULL {filter}                  ORDER BY created_at, rowid",
                jobs = self.jt()
            ))?;
            let rids = st
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for rid in rids {
                if delete::single_component(&rid).is_none() {
                    continue;
                }
                for root in &self.cfg.work_roots {
                    all.push(root.join(&rid).to_string_lossy().into_owned());
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        Ok(all
            .into_iter()
            .filter(|p| seen.insert(p.clone()))
            .map(PathBuf::from)
            .collect())
    }

    pub fn get(&self, job_id: &str) -> JobResult<Job> {
        self.record(job_id).map(|r| r.job)
    }

    pub fn record(&self, job_id: &str) -> JobResult<JobRecord> {
        self.load(&self.c(), job_id)
    }

    pub fn ext(&self, job_id: &str) -> JobResult<Ext> {
        self.record(job_id).map(|r| r.ext)
    }

    pub fn get_by_request(&self, request_id: &str) -> JobResult<Job> {
        self.record_by_request(request_id).map(|r| r.job)
    }

    pub fn record_by_request(&self, request_id: &str) -> JobResult<JobRecord> {
        self.c()
            .query_row(
                &format!(
                    "SELECT {} FROM {} WHERE request_id=?1",
                    self.table.select(),
                    self.jt()
                ),
                [request_id],
                |r| self.record_row(r),
            )
            .optional()?
            .ok_or_else(|| {
                JobError::new(
                    "job_not_found",
                    format!("no job for request_id: {request_id}"),
                )
            })
    }

    /// Newest-first; returns up to `limit` (default 50, at most 1000) rows and whether more
    /// matched. [`JobStore::list_page`] reads past that cap.
    pub fn list(&self, f: &ListFilter) -> JobResult<(Vec<Job>, bool)> {
        let (r, t) = self.list_records(f)?;
        Ok((r.into_iter().map(|r| r.job).collect(), t))
    }

    /// [`JobStore::list`] with the extension columns: up to `limit` rows (default 50, at most
    /// 1000), newest first, and whether more matched. It is the first page of
    /// [`JobStore::list_page`]; to read past the cap, page with that.
    pub fn list_records(&self, f: &ListFilter) -> JobResult<(Vec<JobRecord>, bool)> {
        let page = self.list_page(f, None)?;
        Ok((page.records, page.next.is_some()))
    }

    /// Ids of non-terminal jobs, oldest first. Passive: changes nothing.
    pub fn non_terminal_ids(&self) -> JobResult<Vec<String>> {
        let conn = self.c();
        let mut st = conn.prepare(&format!(
            "SELECT job_id FROM {} WHERE status IN {} ORDER BY created_at, rowid",
            self.jt(),
            self.cfg.statuses.sql_set()
        ))?;
        let ids = st
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ids)
    }

    /// Apply `t` to `before` on `conn` (inside the caller's transaction) and
    /// fire hooks. `before` must be non-terminal.
    fn exec(&self, conn: &Connection, before: &JobRecord, t: &Transition) -> JobResult<JobRecord> {
        self.table.exec(conn, before, t)
    }

    /// Validate and apply a transition in one write transaction with the
    /// hook. `Ok(None)` when the job is already terminal (nothing changes);
    /// `Err(illegal_transition)` for a move the status model forbids; a hook
    /// error rolls everything back.
    pub fn transition(&self, job_id: &str, t: &Transition) -> JobResult<Option<JobRecord>> {
        self.transition_in(job_id, None, t)
    }

    /// [`JobStore::transition`] for the attempt holding `generation`: rejected
    /// with `stale_attempt` (nothing written) once a newer generation exists.
    pub fn transition_fenced(
        &self,
        job_id: &str,
        generation: i64,
        t: &Transition,
    ) -> JobResult<Option<JobRecord>> {
        self.transition_in(job_id, Some(generation), t)
    }

    fn transition_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        t: &Transition,
    ) -> JobResult<Option<JobRecord>> {
        let done = self.transition_event_in(job_id, fence, t, None)?;
        if done.is_some() {
            self.after_write();
        }
        Ok(done.map(|(after, _)| after))
    }

    /// Current attempt generation of `job_id` (0 for a job never run). Bumped by
    /// every run start (see [`JobStore::begin_run`]); survives restarts.
    pub fn generation(&self, job_id: &str) -> JobResult<i64> {
        self.c()
            .query_row(
                &format!("SELECT attempt_gen FROM {} WHERE job_id=?1", self.jt()),
                [job_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| JobError::new("job_not_found", format!("no such job: {job_id}")))
    }

    /// Supersede the attempt holding `generation` without starting a run: the
    /// generation advances, so every write still carrying the old one is
    /// rejected. Returns the new generation, which the fencing owner uses for
    /// its own writes. `stale_attempt` if `generation` is no longer current.
    pub fn fence(&self, job_id: &str, generation: i64) -> JobResult<i64> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        check_fence(self.jt(), &tx, job_id, Some(generation))?;
        tx.execute(
            &format!(
                "UPDATE {} SET attempt_gen=attempt_gen+1, updated_at=?2{} WHERE job_id=?1",
                self.jt(),
                self.table.rev_bump()
            ),
            params![job_id, self.cfg.now()],
        )?;
        let next = generation + 1;
        tx.commit()?;
        Ok(next)
    }

    /// Set extension columns without changing status.
    pub fn set_ext(&self, job_id: &str, ext: &Ext) -> JobResult<JobRecord> {
        self.set_ext_in(job_id, None, ext)
    }

    /// [`JobStore::set_ext`] for the attempt holding `generation` (fenced).
    pub fn set_ext_fenced(&self, job_id: &str, generation: i64, ext: &Ext) -> JobResult<JobRecord> {
        self.set_ext_in(job_id, Some(generation), ext)
    }

    fn set_ext_in(&self, job_id: &str, fence: Option<i64>, ext: &Ext) -> JobResult<JobRecord> {
        let t = Transition {
            ext: ext.clone(),
            ..Transition::default()
        };
        match self.transition_in(job_id, fence, &t)? {
            Some(r) => Ok(r),
            // Terminal jobs still accept extension data (e.g. a final cost).
            None => self.write(|conn| {
                check_fence(self.jt(), conn, job_id, fence)?;
                let before = self.load(conn, job_id)?;
                self.exec(conn, &before, &t)
            }),
        }
    }

    /// Mark a non-terminal job running and count the attempt. `Ok(None)` when
    /// the job is already terminal (e.g. cancelled meanwhile).
    pub fn begin_attempt(&self, job_id: &str) -> JobResult<Option<Job>> {
        Ok(self.begin_run(job_id, true)?.map(|r| r.job))
    }

    /// Start a run: move to the model's run status (if any) and optionally
    /// count an attempt, in one transaction with the hook.
    pub fn begin_run(&self, job_id: &str, count_attempt: bool) -> JobResult<Option<JobRecord>> {
        Ok(self
            .begin_run_fenced(job_id, count_attempt)?
            .map(|(r, _)| r))
    }

    /// [`JobStore::begin_run`] that also returns the new attempt generation. The
    /// run start advances the generation in the same transaction, so every
    /// earlier attempt's writes are fenced from this point on.
    pub fn begin_run_fenced(
        &self,
        job_id: &str,
        count_attempt: bool,
    ) -> JobResult<Option<(JobRecord, i64)>> {
        let t = Transition {
            to: self.cfg.statuses.run_status_name().map(Into::into),
            count_attempt,
            ..Transition::default()
        };
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let before = self.load(&tx, job_id)?;
        if before.job.is_terminal() {
            return Ok(None);
        }
        self.refuse_held(&before)?;
        self.exec(&tx, &before, &t)?;
        tx.execute(
            &format!(
                "UPDATE {} SET attempt_gen=attempt_gen+1{} WHERE job_id=?1",
                self.jt(),
                self.table.rev_bump()
            ),
            [job_id],
        )?;
        let generation: i64 = tx.query_row(
            &format!("SELECT attempt_gen FROM {} WHERE job_id=?1", self.jt()),
            [job_id],
            |r| r.get(0),
        )?;
        // Reload so the record carries the revision after the generation bump too.
        let after = self.load(&tx, job_id)?;
        tx.commit()?;
        drop(conn);
        // A new attempt starts a fresh progress interval; older pending ticks are stale.
        self.prog
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(job_id);
        self.after_write();
        Ok(Some((after, generation)))
    }

    /// Give back the attempt a paused-by-handoff run consumed (a handoff is
    /// not the job's fault, so it must not count toward `max_attempts`).
    pub fn refund_attempt(&self, job_id: &str) -> JobResult<()> {
        self.refund_attempt_in(job_id, None)
    }

    /// [`JobStore::refund_attempt`] for the attempt holding `generation` (fenced).
    pub fn refund_attempt_fenced(&self, job_id: &str, generation: i64) -> JobResult<()> {
        self.refund_attempt_in(job_id, Some(generation))
    }

    fn refund_attempt_in(&self, job_id: &str, fence: Option<i64>) -> JobResult<()> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        check_fence(self.jt(), &tx, job_id, fence)?;
        tx.execute(
            &format!(
                "UPDATE {} SET attempts=MAX(attempts-1,0), updated_at=?2{} WHERE job_id=?1",
                self.jt(),
                self.table.rev_bump()
            ),
            params![job_id, self.cfg.now()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Record a non-fatal error without changing status (paused, recoverable).
    pub fn record_error(&self, job_id: &str, error: &JobError) -> JobResult<()> {
        self.record_error_in(job_id, None, error, false)?;
        Ok(())
    }

    /// [`JobStore::record_error`] for the attempt holding `generation` (fenced).
    pub fn record_error_fenced(
        &self,
        job_id: &str,
        generation: i64,
        error: &JobError,
    ) -> JobResult<()> {
        self.record_error_in(job_id, Some(generation), error, false)?;
        Ok(())
    }

    /// The error of a run about to pause: like [`JobStore::record_error_fenced`], but a job that
    /// is already terminal (cancelled meanwhile) is left as it is, decided in the same
    /// transaction as the write. `false` when nothing was written for that reason.
    pub(crate) fn record_pause_error(
        &self,
        job_id: &str,
        generation: i64,
        error: &JobError,
    ) -> JobResult<bool> {
        self.record_error_in(job_id, Some(generation), error, true)
    }

    fn record_error_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        error: &JobError,
        unless_terminal: bool,
    ) -> JobResult<bool> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        check_fence(self.jt(), &tx, job_id, fence)?;
        if unless_terminal && self.load(&tx, job_id)?.job.is_terminal() {
            return Ok(false);
        }
        self.flush_pending_in(&tx, job_id)?;
        tx.execute(
            &format!(
                "UPDATE {} SET error_json=?2, updated_at=?3{} WHERE job_id=?1",
                self.jt(),
                self.table.rev_bump()
            ),
            params![
                job_id,
                error
                    .to_json_with(self.cfg.includes_retryable())
                    .to_string(),
                self.cfg.now()
            ],
        )?;
        tx.commit()?;
        drop(conn);
        self.after_write();
        Ok(true)
    }

    pub fn fail(&self, job_id: &str, error: &JobError) -> JobResult<bool> {
        self.fail_in(job_id, None, error)
    }

    /// [`JobStore::fail`] for the attempt holding `generation` (fenced).
    pub fn fail_fenced(&self, job_id: &str, generation: i64, error: &JobError) -> JobResult<bool> {
        self.fail_in(job_id, Some(generation), error)
    }

    fn fail_in(&self, job_id: &str, fence: Option<i64>, error: &JobError) -> JobResult<bool> {
        Ok(self
            .transition_in(
                job_id,
                fence,
                &Transition::to(FAILED)
                    .error(Some(error.to_json_with(self.cfg.includes_retryable()))),
            )?
            .is_some())
    }

    /// Complete with a result. False if the job went terminal (cancelled) first.
    pub fn complete(&self, job_id: &str, result: &Value) -> JobResult<bool> {
        self.complete_in(job_id, None, result)
    }

    /// [`JobStore::complete`] for the attempt holding `generation` (fenced).
    pub fn complete_fenced(
        &self,
        job_id: &str,
        generation: i64,
        result: &Value,
    ) -> JobResult<bool> {
        self.complete_in(job_id, Some(generation), result)
    }

    fn complete_in(&self, job_id: &str, fence: Option<i64>, result: &Value) -> JobResult<bool> {
        Ok(self
            .transition_in(
                job_id,
                fence,
                &Transition::to(COMPLETE).result(result.clone()).error(None),
            )?
            .is_some())
    }

    /// Cancel a job. A terminal job and a held job (see [`StatusModel::hold`]) are returned
    /// unchanged: a held job waits for [`JobStore::resolve`].
    pub fn cancel(&self, job_id: &str) -> JobResult<Job> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let before = self.load(&tx, job_id)?;
        if before.job.is_terminal() || self.cfg.statuses.is_held(&before.job.status) {
            return Ok(before.job);
        }
        self.flush_pending_in(&tx, job_id)?;
        let after = self.exec(&tx, &before, &Transition::to(CANCELLED))?;
        tx.commit()?;
        drop(conn);
        self.settle(job_id, true);
        self.after_write();
        Ok(after.job)
    }

    pub fn is_cancelled(&self, job_id: &str) -> JobResult<bool> {
        Ok(self.get(job_id)?.status == CANCELLED)
    }

    // ------------------------------------------------ external submissions ----

    fn external_col(&self) -> JobResult<&str> {
        self.table.external_col()
    }

    /// Decide, in one write transaction, how to drive the job's external
    /// submission so a crash or restart never double-submits:
    ///
    /// - stored external id: [`Submission::Resume`] (poll; never resubmit);
    /// - the current attempt was counted but never accepted or failed (the
    ///   process died mid-submit): [`Submission::Submit`] with `replay: true`
    ///   and the SAME idempotency key, no new attempt, no hook;
    /// - attempts used up: [`Submission::Exhausted`];
    /// - otherwise count a new attempt (`StoreHook::on_attempt`, e.g. a spend
    ///   reservation, in the same transaction) and record it `pending`.
    ///
    /// `Ok(None)` when the job is terminal.
    pub fn begin_submission(
        &self,
        job_id: &str,
        max_attempts: i64,
    ) -> JobResult<Option<Submission>> {
        self.begin_submission_in(job_id, None, max_attempts)
    }

    /// [`JobStore::begin_submission`] for the attempt holding `generation` (fenced).
    pub fn begin_submission_fenced(
        &self,
        job_id: &str,
        generation: i64,
        max_attempts: i64,
    ) -> JobResult<Option<Submission>> {
        self.begin_submission_in(job_id, Some(generation), max_attempts)
    }

    fn begin_submission_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        max_attempts: i64,
    ) -> JobResult<Option<Submission>> {
        self.table.external_col()?;
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let out =
            self.table
                .begin_submission(&tx, job_id, Expect::fence_only(fence), max_attempts)?;
        tx.commit()?;
        Ok(out)
    }

    /// The external system accepted the current attempt: store its id (and
    /// optionally move, e.g. `submitted -> running`) in one transaction.
    pub fn accept_submission(
        &self,
        job_id: &str,
        external_id: &str,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.accept_submission_in(job_id, None, external_id, to)
    }

    /// [`JobStore::accept_submission`] for the attempt holding `generation` (fenced).
    pub fn accept_submission_fenced(
        &self,
        job_id: &str,
        generation: i64,
        external_id: &str,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.accept_submission_in(job_id, Some(generation), external_id, to)
    }

    fn accept_submission_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        external_id: &str,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.table.external_col()?;
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let out = self.table.accept_submission(
            &tx,
            job_id,
            Expect::fence_only(fence),
            external_id,
            to,
        )?;
        tx.commit()?;
        Ok(out)
    }

    /// The current attempt is confirmed failed (or was rejected): forget the
    /// external id so the next [`JobStore::begin_submission`] counts a new
    /// attempt, record the error, and optionally move (e.g. `running -> submitted`).
    pub fn fail_submission(
        &self,
        job_id: &str,
        error: &JobError,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.fail_submission_in(job_id, None, error, to)
    }

    /// [`JobStore::fail_submission`] for the attempt holding `generation` (fenced).
    pub fn fail_submission_fenced(
        &self,
        job_id: &str,
        generation: i64,
        error: &JobError,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.fail_submission_in(job_id, Some(generation), error, to)
    }

    fn fail_submission_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        error: &JobError,
        to: Option<&str>,
    ) -> JobResult<Option<JobRecord>> {
        self.table.external_col()?;
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let out = self
            .table
            .fail_submission(&tx, job_id, Expect::fence_only(fence), error, to)?;
        tx.commit()?;
        Ok(out)
    }

    fn refuse_held(&self, rec: &JobRecord) -> JobResult<()> {
        self.table.refuse_held(rec)
    }

    /// The outcome of the current submission attempt is unknown (the request may or may not
    /// have reached the outside system): record `error` and park the job in the held status
    /// `to` (declared with [`StatusModel::hold`]), in one transaction with
    /// `StoreHook::on_transition` and a `held` event. The submission row stays `pending` (with
    /// the error stored on it), so the attempt and anything the hook reserved for it stay
    /// counted. The status model's `allow` table is not consulted: any non-held, non-terminal
    /// job may be held. From here only [`JobStore::resolve`] moves the job. `Ok(None)` when the
    /// job is terminal; `illegal_transition` when it is already held.
    pub fn hold_submission(
        &self,
        job_id: &str,
        error: &JobError,
        to: &str,
    ) -> JobResult<Option<JobRecord>> {
        self.hold_submission_in(job_id, None, error, to)
    }

    /// [`JobStore::hold_submission`] for the attempt holding `generation` (fenced).
    pub fn hold_submission_fenced(
        &self,
        job_id: &str,
        generation: i64,
        error: &JobError,
        to: &str,
    ) -> JobResult<Option<JobRecord>> {
        self.hold_submission_in(job_id, Some(generation), error, to)
    }

    fn hold_submission_in(
        &self,
        job_id: &str,
        fence: Option<i64>,
        error: &JobError,
        to: &str,
    ) -> JobResult<Option<JobRecord>> {
        self.table.external_col()?;
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let out = self.table.hold_submission_on(
            &tx,
            job_id,
            &Expect::fence_only(fence),
            error,
            to,
            &|c, id| self.flush_pending_in(c, id),
        )?;
        if out.is_some() {
            tx.commit()?;
        }
        Ok(out)
    }

    /// Settle a held job, in one transaction with `StoreHook::on_transition` and
    /// `StoreHook::on_resolve` (so an app ledger keeps or releases its reservation atomically)
    /// and a `resolved` event. `illegal_transition` unless the job is in a held status.
    ///
    /// - [`Resolution::Resubmit`]: the current submission row becomes `failed`, the external id
    ///   is cleared and the job moves to `to`, which is required (`bad_input` without it) and
    ///   must be a known, non-terminal, non-held status; the next
    ///   [`JobStore::begin_submission`] counts one new attempt.
    /// - [`Resolution::Abandon`]: the job ends `failed` with that error; the submission row
    ///   becomes `failed`.
    /// - [`Resolution::Adopt`]: the job ends `complete` with that result and no error; the
    ///   submission row becomes `accepted`.
    ///
    /// `to` is ignored by the last two. A hook error rolls everything back and the job stays held.
    pub fn resolve(&self, job_id: &str, r: &Resolution, to: Option<&str>) -> JobResult<JobRecord> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        let after = self
            .table
            .resolve_on(&tx, job_id, &Expect::default(), r, to, &|c, id| {
                self.flush_pending_in(c, id)
            })?;
        tx.commit()?;
        drop(conn);
        if after.job.is_terminal() {
            self.settle(job_id, false);
        }
        Ok(after)
    }

    /// Submission attempts recorded for a job, oldest first.
    pub fn submissions(&self, job_id: &str) -> JobResult<Vec<SubmissionRecord>> {
        self.external_col()?;
        let conn = self.c();
        let mut st = conn.prepare(
            "SELECT job_id, attempt, idempotency_key, state, external_id FROM rk_job_submissions WHERE job_id=?1 ORDER BY attempt",
        )?;
        let v = st
            .query_map([job_id], |r| {
                Ok(SubmissionRecord {
                    job_id: r.get(0)?,
                    attempt: r.get(1)?,
                    idempotency_key: r.get(2)?,
                    state: r.get(3)?,
                    external_id: r.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// A consumer confirms it has taken a completed job's result. The first consumer wins: a
    /// later or concurrent call changes nothing, and the returned `acked_by` names the winner.
    pub fn ack(&self, job_id: &str, consumer: &str) -> JobResult<Job> {
        let j = self.get(job_id)?;
        if j.status != COMPLETE {
            return Err(JobError::new(
                "not_complete",
                format!(
                    "job {job_id} is {}, only complete jobs can be acknowledged",
                    j.status
                ),
            ));
        }
        if j.acked_by.is_none() {
            self.c().execute(
                &format!(
                    "UPDATE {} SET acked_by=?2, acked_at=?3, updated_at=?3{} \
                     WHERE job_id=?1 AND acked_by IS NULL",
                    self.jt(),
                    self.table.rev_bump()
                ),
                params![job_id, consumer, self.cfg.now()],
            )?;
        }
        self.get(job_id)
    }

    /// Append a progress event (oldest beyond [`MAX_EVENTS`] are dropped).
    /// Status and attempt are read from the job row.
    pub fn add_event(
        &self,
        job_id: &str,
        stage: &str,
        progress: Option<f64>,
        message: Option<&str>,
    ) -> JobResult<Event> {
        self.add_event_with(job_id, None, stage, None, progress, message)
    }

    /// [`JobStore::add_event`] for the attempt holding `generation` (fenced):
    /// a stale attempt's progress never reaches the event stream.
    pub fn add_event_fenced(
        &self,
        job_id: &str,
        generation: i64,
        stage: &str,
        progress: Option<f64>,
        message: Option<&str>,
    ) -> JobResult<Event> {
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        check_fence(self.jt(), &tx, job_id, Some(generation))?;
        self.flush_pending_in(&tx, job_id)?;
        let ev = add_event_on(&self.cfg, &tx, job_id, None, stage, None, progress, message)?;
        tx.commit()?;
        drop(conn);
        self.after_write();
        Ok(ev)
    }

    /// A handler progress tick, written under the store's [`crate::ProgressPolicy`]:
    ///
    /// - default policy: identical to [`JobStore::add_event_fenced`], always `Ok(Some(_))`;
    /// - `relaxed_durability`: the event commits with `synchronous=NORMAL` (WAL only); the
    ///   connection is back to its configured durability before this returns;
    /// - `coalesce(interval)`: a tick that carries a `progress` fraction is written at most once
    ///   per interval per job; a tick inside the interval replaces the pending one and returns
    ///   `Ok(None)`. The latest pending tick is written by the next tick after the interval, by
    ///   any state change or lifecycle event of the job (in that commit), by
    ///   [`JobStore::events_after`] once it is due, or by [`JobStore::flush_progress`]. A crash
    ///   loses at most the pending tick. Ticks without a fraction are never coalesced. A pending
    ///   tick of a superseded attempt is dropped, never written.
    pub fn progress_fenced(
        &self,
        job_id: &str,
        generation: i64,
        stage: &str,
        progress: Option<f64>,
        message: Option<&str>,
    ) -> JobResult<Option<Event>> {
        let pol = self.cfg.progress;
        let coalescing = pol.coalesce.zip(progress).map(|(i, _)| i);
        if let Some(interval) = coalescing {
            let mut map = self.prog.lock().unwrap_or_else(|p| p.into_inner());
            let st = map.entry(job_id.to_string()).or_default();
            if st.last_write.is_some_and(|t| t.elapsed() < interval) {
                st.pending = Some(Pending {
                    generation,
                    stage: stage.into(),
                    progress,
                    message: message.map(Into::into),
                });
                drop(map);
                self.st_coalesced.fetch_add(1, Ordering::Relaxed);
                return Ok(None);
            }
            st.pending = None;
        }
        let relax = pol.relaxed_durability && self.wal && self.base_sync == DurabilityProfile::Full;
        let mut conn = self.c();
        if relax {
            conn.pragma_update(None, "synchronous", "NORMAL")?;
        }
        let out = (|| -> JobResult<Event> {
            let tx = write_txn(&mut conn)?;
            check_fence(self.jt(), &tx, job_id, Some(generation))?;
            self.flush_pending_in(&tx, job_id)?;
            let ev = add_event_on(&self.cfg, &tx, job_id, None, stage, None, progress, message)?;
            tx.commit()?;
            Ok(ev)
        })();
        if relax {
            let restored = conn.pragma_update(None, "synchronous", "FULL");
            if out.is_ok() {
                restored?;
            }
        }
        drop(conn);
        let ev = out?;
        self.st_written.fetch_add(1, Ordering::Relaxed);
        if relax {
            self.st_relaxed.fetch_add(1, Ordering::Relaxed);
        }
        if coalescing.is_some() {
            self.prog
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entry(job_id.to_string())
                .or_default()
                .last_write = Some(Instant::now());
        }
        Ok(Some(ev))
    }

    /// Write the pending coalesced progress tick of `job_id`, if any (and still current).
    pub fn flush_progress(&self, job_id: &str) -> JobResult<()> {
        if self.cfg.progress.coalesce.is_none() {
            return Ok(());
        }
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        self.flush_pending_in(&tx, job_id)?;
        tx.commit()?;
        Ok(())
    }

    /// Flush the pending tick of `job_id` once its interval has elapsed.
    fn flush_if_due(&self, job_id: &str) {
        let Some(interval) = self.cfg.progress.coalesce else {
            return;
        };
        let due = self
            .prog
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(job_id)
            .is_some_and(|s| {
                s.pending.is_some() && s.last_write.is_none_or(|t| t.elapsed() >= interval)
            });
        if due {
            let _ = self.flush_progress(job_id);
        }
    }

    /// Write `job_id`'s pending coalesced tick on `conn` (inside the caller's transaction),
    /// unless its attempt has been superseded.
    fn flush_pending_in(&self, conn: &Connection, job_id: &str) -> JobResult<()> {
        if self.cfg.progress.coalesce.is_none() {
            return Ok(());
        }
        let pending = self
            .prog
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(job_id)
            .and_then(|s| s.pending.take());
        let Some(p) = pending else {
            return Ok(());
        };
        let current: Option<i64> = conn
            .query_row(
                &format!("SELECT attempt_gen FROM {} WHERE job_id=?1", self.jt()),
                [job_id],
                |r| r.get(0),
            )
            .optional()?;
        if current != Some(p.generation) {
            return Ok(());
        }
        add_event_on(
            &self.cfg,
            conn,
            job_id,
            None,
            &p.stage,
            None,
            p.progress,
            p.message.as_deref(),
        )?;
        self.st_written.fetch_add(1, Ordering::Relaxed);
        if let Some(s) = self
            .prog
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(job_id)
        {
            s.last_write = Some(Instant::now());
        }
        Ok(())
    }

    /// Counters of the progress path since this store opened.
    pub fn progress_stats(&self) -> ProgressStats {
        ProgressStats {
            written: self.st_written.load(Ordering::Relaxed),
            coalesced: self.st_coalesced.load(Ordering::Relaxed),
            relaxed_writes: self.st_relaxed.load(Ordering::Relaxed),
        }
    }

    /// Like [`JobStore::add_event`], recording an explicit `status` and/or
    /// `attempt` on the event instead of the job row's (`None` keeps the row
    /// value). An explicit status must be in the configured vocabulary
    /// (`bad_input` otherwise).
    pub fn add_event_with(
        &self,
        job_id: &str,
        status: Option<&str>,
        stage: &str,
        attempt: Option<i64>,
        progress: Option<f64>,
        message: Option<&str>,
    ) -> JobResult<Event> {
        if let Some(s) = status {
            if !self.cfg.statuses.is_known(s) {
                return Err(JobError::bad_input(format!("unknown event status: {s}")));
            }
        }
        let conn = self.c();
        self.flush_pending_in(&conn, job_id)?;
        add_event_on(
            &self.cfg, &conn, job_id, status, stage, attempt, progress, message,
        )
    }

    /// Events with `seq > after`, in order. Poll with the last seen `seq` to stream.
    pub fn events_after(&self, job_id: &str, after: i64) -> JobResult<Vec<Event>> {
        self.flush_if_due(job_id);
        let conn = self.c();
        let mut st = conn.prepare(
            "SELECT seq, at, status, stage, attempt, progress, message FROM job_events WHERE job_id=?1 AND seq>?2 ORDER BY seq",
        )?;
        let ev = st
            .query_map(params![job_id, after], |r| {
                Ok(Event {
                    seq: r.get(0)?,
                    job_id: job_id.to_string(),
                    at: r.get(1)?,
                    status: r.get(2)?,
                    stage: r.get(3)?,
                    attempt: r.get(4)?,
                    progress: r.get(5)?,
                    message: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ev)
    }

    // ---------------------------------------------------------- artifacts ----

    fn art_sql(&self, tail: &str) -> String {
        let a = &self.cfg.artifacts;
        format!(
            "SELECT {}, job_id, path, sha256, bytes, mime FROM {} {tail}",
            a.id_column, a.table
        )
    }

    /// Artifact wire record using the configured id field (default `artifact_id`).
    pub fn artifact_value(&self, a: &Artifact) -> Value {
        let mut v = a.to_value();
        let wire = &self.cfg.artifacts.wire_id;
        if wire != "artifact_id" {
            if let Some(o) = v.as_object_mut() {
                if let Some(id) = o.remove("artifact_id") {
                    o.insert(wire.clone(), id);
                }
            }
        }
        v
    }

    /// Hash `path` (streaming sha256) and index it as a result artifact of `job_id`.
    pub fn add_artifact(&self, job_id: &str, path: &Path, mime: &str) -> JobResult<Artifact> {
        self.add_artifact_with_id(job_id, &uuid::Uuid::new_v4().to_string(), path, mime)
    }

    /// [`JobStore::add_artifact`] for the attempt holding `generation` (fenced).
    /// The generation is checked again when the row is written.
    pub fn add_artifact_fenced(
        &self,
        job_id: &str,
        generation: i64,
        path: &Path,
        mime: &str,
    ) -> JobResult<Artifact> {
        let (sha256, bytes) = hash_file(path)?;
        let a = Artifact {
            artifact_id: uuid::Uuid::new_v4().to_string(),
            job_id: job_id.into(),
            path: path.to_string_lossy().into_owned(),
            sha256,
            bytes: bytes as i64,
            mime: mime.into(),
        };
        let mut conn = self.c();
        let tx = write_txn(&mut conn)?;
        check_fence(self.jt(), &tx, job_id, Some(generation))?;
        self.insert_artifact(&tx, &a)?;
        tx.commit()?;
        Ok(a)
    }

    /// Like [`JobStore::add_artifact`] with an app-chosen (e.g. content-derived)
    /// id. Idempotent: the same id replaces its row.
    pub fn add_artifact_with_id(
        &self,
        job_id: &str,
        artifact_id: &str,
        path: &Path,
        mime: &str,
    ) -> JobResult<Artifact> {
        let (sha256, bytes) = hash_file(path)?;
        let a = Artifact {
            artifact_id: artifact_id.into(),
            job_id: job_id.into(),
            path: path.to_string_lossy().into_owned(),
            sha256,
            bytes: bytes as i64,
            mime: mime.into(),
        };
        self.record_artifact(&a)?;
        Ok(a)
    }

    /// Index an already-hashed artifact (idempotent by id).
    pub fn record_artifact(&self, a: &Artifact) -> JobResult<()> {
        self.get(&a.job_id)?;
        self.insert_artifact(&self.c(), a)
    }

    fn insert_artifact(&self, conn: &Connection, a: &Artifact) -> JobResult<()> {
        let n = &self.cfg.artifacts;
        conn.execute(
            &format!(
                "INSERT OR REPLACE INTO {} ({}, job_id, path, sha256, bytes, mime, created_at) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                n.table, n.id_column
            ),
            params![a.artifact_id, a.job_id, a.path, a.sha256, a.bytes, a.mime, self.cfg.now()],
        )?;
        Ok(())
    }

    pub fn artifacts(&self, job_id: &str) -> JobResult<Vec<Artifact>> {
        let conn = self.c();
        let mut st = conn.prepare(&self.art_sql("WHERE job_id=?1 ORDER BY created_at, rowid"))?;
        let a = st
            .query_map([job_id], artifact_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(a)
    }

    pub fn get_artifact(&self, artifact_id: &str) -> JobResult<Artifact> {
        let id_col = self.cfg.artifacts.id_column.clone();
        self.c()
            .query_row(
                &self.art_sql(&format!("WHERE {id_col}=?1")),
                [artifact_id],
                artifact_row,
            )
            .optional()?
            .ok_or_else(|| {
                JobError::new(
                    "artifact_not_found",
                    format!("no such artifact: {artifact_id}"),
                )
            })
    }

    /// True when the file on disk still has the recorded size and sha256.
    pub fn verify_artifact(&self, a: &Artifact) -> JobResult<bool> {
        match hash_file(Path::new(&a.path)) {
            Ok((sha, bytes)) => Ok(sha == a.sha256 && bytes as i64 == a.bytes),
            Err(e) if e.code == "io" => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// Reject a write from a superseded attempt. `None` is an unfenced store call.
fn check_fence(table: &str, conn: &Connection, job_id: &str, fence: Option<i64>) -> JobResult<()> {
    let Some(expected) = fence else {
        return Ok(());
    };
    let current: i64 = conn
        .query_row(
            &format!("SELECT attempt_gen FROM {table} WHERE job_id=?1"),
            [job_id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| JobError::new("job_not_found", format!("no such job: {job_id}")))?;
    if current == expected {
        Ok(())
    } else {
        Err(JobError::stale_attempt(job_id))
    }
}

/// Append one event on `conn` (a connection or a transaction).
// The columns of one event row are passed individually by every caller; a struct would only
// restate them at each call site.
#[allow(clippy::too_many_arguments)]
fn add_event_on(
    cfg: &StoreConfig,
    conn: &Connection,
    job_id: &str,
    status: Option<&str>,
    stage: &str,
    attempt: Option<i64>,
    progress: Option<f64>,
    message: Option<&str>,
) -> JobResult<Event> {
    let table = cfg.jobs_table.as_str();
    let (row_status, row_attempt): (String, i64) = conn
        .query_row(
            &format!("SELECT status, attempts FROM {table} WHERE job_id=?1"),
            [job_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| JobError::new("job_not_found", format!("no such job: {job_id}")))?;
    let status = status.map(String::from).unwrap_or(row_status);
    let attempt = attempt.unwrap_or(row_attempt);
    let at = cfg.now();
    conn.execute(
        "INSERT INTO job_events (job_id, at, status, stage, attempt, progress, message) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![job_id, at, status, stage, attempt, progress, message],
    )?;
    let seq = conn.last_insert_rowid();
    conn.execute(
        "DELETE FROM job_events WHERE job_id=?1 AND seq <= COALESCE((SELECT seq FROM job_events WHERE job_id=?1 ORDER BY seq DESC LIMIT 1 OFFSET ?2), 0)",
        params![job_id, MAX_EVENTS],
    )?;
    Ok(Event {
        seq,
        job_id: job_id.into(),
        at,
        status,
        stage: stage.into(),
        attempt,
        progress,
        message: message.map(Into::into),
    })
}

/// Create or additively adopt the schema. Never drops or rewrites data.
/// SQLite errors are the outer result (so busy is retried); schema refusals the inner.
fn init_schema(conn: &Connection, cfg: &StoreConfig) -> rusqlite::Result<JobResult<Adoption>> {
    let jt = cfg.jobs_table.as_str();
    let existed: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
            [jt],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    let mut adoption = Adoption {
        existing_jobs_table: existed,
        added_columns: vec![],
    };
    // Refuse before touching anything: a required column the app did not
    // declare would make every insert fail.
    let mut st = conn.prepare("SELECT name, \"notnull\", dflt_value FROM pragma_table_info(?1)")?;
    let cols = st
        .query_map([jt], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(st);
    let undeclared: Vec<String> = cols
        .into_iter()
        .filter(|(name, notnull, dflt)| {
            *notnull == 1
                && dflt.is_none()
                && !crate::config::CORE_JOB_COLUMNS.contains(&name.as_str())
                && cfg.column_named(name).is_none()
        })
        .map(|(n, _, _)| n)
        .collect();
    if !undeclared.is_empty() {
        return Ok(Err(JobError::new(
            "schema",
            format!(
                "{jt} has NOT NULL columns without defaults that are not declared: {} (declare them with StoreConfig::column)",
                undeclared.join(", ")
            ),
        )));
    }
    let mut ddl = format!(
        "CREATE TABLE IF NOT EXISTS {jt} (
  job_id TEXT PRIMARY KEY,
  request_id TEXT UNIQUE,
  kind TEXT NOT NULL,
  request_json TEXT NOT NULL,
  status TEXT NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0,
  error_json TEXT,
  result_json TEXT,
  acked_by TEXT,
  acked_at TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  attempt_gen INTEGER NOT NULL DEFAULT 0"
    );
    for c in &cfg.columns {
        ddl.push_str(",\n  ");
        ddl.push_str(&c.ddl().unwrap_or_default());
    }
    ddl.push_str("\n);");
    conn.execute_batch(&ddl)?;
    conn.execute_batch(&core_index_sql(jt))?;
    conn.execute_batch(CORE_SCHEMA)?;
    let a = &cfg.artifacts;
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {t} (
  {id} TEXT PRIMARY KEY,
  job_id TEXT NOT NULL,
  path TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  bytes INTEGER NOT NULL,
  mime TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS {t}_job ON {t}(job_id);",
        t = a.table,
        id = a.id_column
    ))?;
    conn.execute_batch(META_SCHEMA)?;
    conn.execute_batch(delete::DELETING_SCHEMA)?;
    if cfg.external_id.is_some() {
        conn.execute_batch(SUBMISSIONS_SCHEMA)?;
    }
    if cfg.owner_epochs {
        conn.execute_batch(outbox::OWNER_SCHEMA)?;
    }
    if cfg.outbox {
        conn.execute_batch(outbox::OUTBOX_SCHEMA)?;
    }
    // Columns later schemas (or the other app's schema) may lack.
    let mut wanted: Vec<(String, String, String)> = vec![
        (jt.into(), "acked_by".into(), "TEXT".into()),
        (jt.into(), "acked_at".into(), "TEXT".into()),
        ("job_events".into(), "progress".into(), "REAL".into()),
        (
            jt.into(),
            "attempt_gen".into(),
            "INTEGER NOT NULL DEFAULT 0".into(),
        ),
    ];
    for c in &cfg.columns {
        if c.required() && !has_col(conn, jt, &c.name)? {
            return Ok(Err(JobError::new(
                "schema",
                format!(
                    "existing {jt} table lacks NOT NULL column {} and it has no default to add it with",
                    c.name
                ),
            )));
        }
        let d = c.ddl().unwrap_or_default();
        let decl = d[c.name.len()..].trim().to_string();
        wanted.push((jt.into(), c.name.clone(), decl));
    }
    for (table, col, decl) in wanted {
        if has_col(conn, &table, &col)? {
            continue;
        }
        match conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl};")) {
            Ok(()) => adoption.added_columns.push(format!("{table}.{col}")),
            // Another process added it first.
            Err(e) if is_busy(&e) => return Err(e),
            Err(_) if has_col(conn, &table, &col)? => {}
            Err(e) => return Err(e),
        }
    }
    // Extra UNIQUE constraints go last: they may name columns added just above.
    for cols in &cfg.unique {
        conn.execute_batch(&format!(
            "CREATE UNIQUE INDEX IF NOT EXISTS {jt}_uq_{name} ON {jt}({list});",
            name = cols.join("_"),
            list = cols.join(", ")
        ))?;
    }
    Ok(Ok(adoption))
}

fn has_col(conn: &Connection, table: &str, col: &str) -> rusqlite::Result<bool> {
    column_exists(conn, table, col).map_err(db_to_sqlite)
}

fn artifact_row(r: &Row) -> rusqlite::Result<Artifact> {
    Ok(Artifact {
        artifact_id: r.get(0)?,
        job_id: r.get(1)?,
        path: r.get(2)?,
        sha256: r.get(3)?,
        bytes: r.get(4)?,
        mime: r.get(5)?,
    })
}

fn hash_file(path: &Path) -> JobResult<(String, u64)> {
    Ok(rightkit_fs::digest::sha256_file_with_len(path)?)
}

fn db_to_sqlite(e: rightkit_db::DbError) -> rusqlite::Error {
    match e {
        rightkit_db::DbError::Sqlite(e) => e,
        other => rusqlite::Error::InvalidParameterName(other.to_string()),
    }
}

fn is_busy(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _)
        if matches!(f.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked))
}

fn backoff<T, E>(mut f: impl FnMut() -> Result<T, E>, busy: impl Fn(&E) -> bool) -> Result<T, E> {
    let started = std::time::Instant::now();
    let mut pause = std::time::Duration::from_millis(5);
    loop {
        match f() {
            Err(e) if busy(&e) && started.elapsed() < std::time::Duration::from_secs(30) => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(std::time::Duration::from_millis(100));
            }
            other => return other,
        }
    }
}

fn retry_busy<T>(f: impl FnMut() -> rusqlite::Result<T>) -> JobResult<T> {
    backoff(f, is_busy).map_err(Into::into)
}

/// Retry a busy open for up to 30 seconds. A failure is classified against the database file
/// `path` (see [`JobError::open_failure`]).
fn retry_busy_db<T>(path: &Path, f: impl FnMut() -> rightkit_db::Result<T>) -> JobResult<T> {
    backoff(
        f,
        |e| matches!(e, rightkit_db::DbError::Sqlite(s) if is_busy(s)),
    )
    .map_err(|e| JobError::from_open(e, path))
}

#[cfg(test)]
mod now_format_tests {
    use super::format_utc;

    #[test]
    fn formats_known_instants() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(format_utc(1_709_210_096), "2024-02-29T12:34:56Z");
        assert_eq!(format_utc(-1), "1969-12-31T23:59:59Z");
        assert_eq!(format_utc(4_102_444_799), "2099-12-31T23:59:59Z");
    }
}

#[cfg(all(test, feature = "store"))]
mod delete_reject_tests {
    // `JobStore::delete`, `JobStore::submit_rejected`, `JobStore::open_recovering` and
    // `JobStore::claimed_paths`.

    use std::sync::{Arc, Mutex};

    use crate::rusqlite::Connection;
    use crate::{
        ExtColumn, JobError, JobRecord, JobResult, JobStore, NewJob, StoreConfig, StoreHook,
        CANCELLED, FAILED,
    };
    use rightkit_db::{DbOptions, RecoveryPolicy};
    use serde_json::json;

    fn new_job(tag: &str) -> NewJob {
        NewJob {
            request_id: None,
            kind: "scan".into(),
            request: json!({"tag": tag}),
        }
    }

    #[derive(Default)]
    struct Seen {
        created: Mutex<Vec<String>>,
        moves: Mutex<Vec<(String, String)>>,
    }

    impl StoreHook for Seen {
        fn on_create(&self, _c: &Connection, job: &JobRecord) -> JobResult<()> {
            self.created.lock().unwrap().push(job.job.job_id.clone());
            Ok(())
        }
        fn on_transition(&self, _c: &Connection, b: &JobRecord, a: &JobRecord) -> JobResult<()> {
            self.moves
                .lock()
                .unwrap()
                .push((b.job.status.clone(), a.job.status.clone()));
            Ok(())
        }
    }

    fn count(store: &JobStore, table: &str) -> i64 {
        store
            .read(|c| Ok(c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?))
            .unwrap()
    }

    #[test]
    fn delete_running_cancels_then_removes() {
        let dir = tempfile::tempdir().unwrap();
        let seen = Arc::new(Seen::default());
        let cfg = StoreConfig::new().hook(seen.clone());
        let store = JobStore::open_configured(dir.path().join("j.db"), cfg).unwrap();
        let id = store.submit(&new_job("a")).unwrap().0.job_id;
        let file = dir.path().join("a.bin");
        std::fs::write(&file, "a").unwrap();
        store.add_artifact(&id, &file, "text/plain").unwrap();
        store.add_event(&id, "work", Some(0.5), None).unwrap();
        let (_, generation) = store.begin_run_fenced(&id, true).unwrap().unwrap();
        let token = store.cancel_token(&id);
        assert!(!token.is_cancelled());

        let report = store.delete(&id).unwrap();
        assert_eq!(report.jobs, vec![id.clone()]);
        assert_eq!(report.events, 1);
        assert_eq!(report.artifacts.len(), 1);
        assert!(file.exists(), "the caller owns artifact files");

        assert_eq!(store.get(&id).unwrap_err().code, "job_not_found");
        assert!(token.is_cancelled(), "the handler's token is set");
        let late = store
            .add_event_fenced(&id, generation, "late", None, None)
            .unwrap_err();
        assert_eq!(late.code, "job_not_found");
        assert_eq!(count(&store, "job_events"), 0);
        assert_eq!(count(&store, "artifacts"), 0);

        let moves = seen.moves.lock().unwrap().clone();
        assert!(
            moves.contains(&("running".to_string(), CANCELLED.to_string())),
            "the hook saw the cancel before the rows went: {moves:?}"
        );
    }

    #[test]
    fn delete_a_terminal_job_and_a_missing_job() {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open(dir.path().join("j.db")).unwrap();
        let id = store.submit(&new_job("a")).unwrap().0.job_id;
        store.complete(&id, &json!({})).unwrap();
        let keep = store.submit(&new_job("keep")).unwrap().0.job_id;
        let token = store.cancel_token(&id);
        let report = store.delete(&id).unwrap();
        assert_eq!(report.jobs, vec![id.clone()]);
        assert!(
            !token.is_cancelled(),
            "a finished job is not cancelled by deleting it"
        );
        assert!(store.get(&keep).is_ok());
        assert_eq!(store.delete(&id).unwrap_err().code, "job_not_found");
    }

    #[test]
    fn rejected_submit_leaves_failed_row() {
        let dir = tempfile::tempdir().unwrap();
        let seen = Arc::new(Seen::default());
        let cfg = StoreConfig::new()
            .column(ExtColumn::text("provider"))
            .hook(seen.clone());
        let store = JobStore::open_configured(dir.path().join("j.db"), cfg).unwrap();
        let mut ext = crate::Ext::new();
        ext.insert("provider".into(), json!("acme"));
        let mut n = new_job("r");
        n.request_id = Some("req-1".into());
        let err = JobError::new("not_entitled", "plan does not include this");

        let rec = store.submit_rejected(&n, &ext, &err).unwrap();
        assert_eq!(rec.job.status, FAILED);
        assert_eq!(rec.job.error.as_ref().unwrap()["code"], "not_entitled");
        assert_eq!(
            rec.job.error.as_ref().unwrap()["message"],
            "plan does not include this"
        );
        assert_eq!(rec.ext_str("provider"), Some("acme"));
        assert_eq!(store.get(&rec.job.job_id).unwrap().status, FAILED);
        assert!(
            store.non_terminal_ids().unwrap().is_empty(),
            "a rejected job is never runnable"
        );
        assert_eq!(rec.job.attempts, 0);

        let events = store.events_after(&rec.job.job_id, 0).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].stage, "rejected");
        assert_eq!(events[0].status, FAILED);
        assert_eq!(
            events[0].message.as_deref(),
            Some("plan does not include this")
        );

        assert_eq!(seen.created.lock().unwrap().len(), 1);
        assert_eq!(
            seen.moves.lock().unwrap().clone(),
            vec![("queued".to_string(), FAILED.to_string())]
        );

        // The same request id returns the same row; nothing new is written.
        let again = store.submit_rejected(&n, &ext, &err).unwrap();
        assert_eq!(again.job.job_id, rec.job.job_id);
        assert_eq!(count(&store, "jobs"), 1);
    }

    #[test]
    fn rejected_submit_with_a_missing_required_column_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = StoreConfig::new().column(ExtColumn::text("provider").not_null());
        let store = JobStore::open_configured(dir.path().join("j.db"), cfg).unwrap();
        let e = store
            .submit_rejected(&new_job("r"), &Default::default(), &JobError::new("x", "y"))
            .unwrap_err();
        assert_eq!(e.code, "bad_input");
        assert_eq!(count(&store, "jobs"), 0);
    }

    #[test]
    fn unreadable_db_is_quarantined() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("j.db");
        let garbage: Vec<u8> = (0..8192u32).map(|i| (i % 251) as u8 ^ 0x5a).collect();
        std::fs::write(&path, &garbage).unwrap();
        let options = DbOptions::new(&path);
        let policy = RecoveryPolicy {
            quarantine_corrupt: true,
            ..RecoveryPolicy::default()
        };

        let (store, moved) =
            JobStore::open_recovering(&options, StoreConfig::new(), policy).unwrap();
        let moved = moved.expect("the unreadable file was moved aside");
        assert!(moved
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains(".corrupt-"));
        assert_eq!(
            std::fs::read(&moved).unwrap(),
            garbage,
            "original bytes kept"
        );
        let id = store.submit(&new_job("fresh")).unwrap().0.job_id;
        assert!(store.get(&id).is_ok());
        drop(store);

        // A healthy database opens in place and reports nothing moved.
        let (store, moved) =
            JobStore::open_recovering(&options, StoreConfig::new(), policy).unwrap();
        assert!(moved.is_none());
        assert!(store.get(&id).is_ok());
    }

    #[test]
    fn unreadable_db_is_refused_without_the_policy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("j.db");
        std::fs::write(&path, vec![0x37u8; 8192]).unwrap();
        let options = DbOptions::new(&path);
        assert!(
            JobStore::open_recovering(&options, StoreConfig::new(), RecoveryPolicy::default())
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), vec![0x37u8; 8192]);
    }

    #[test]
    fn claimed_paths_are_the_artifacts_of_non_terminal_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open(dir.path().join("j.db")).unwrap();
        let live = store.submit(&new_job("live")).unwrap().0.job_id;
        let done = store.submit(&new_job("done")).unwrap().0.job_id;
        let a = dir.path().join("live-a.bin");
        let b = dir.path().join("live-b.bin");
        let c = dir.path().join("done.bin");
        for p in [&a, &b, &c] {
            std::fs::write(p, "x").unwrap();
        }
        store.add_artifact(&live, &a, "text/plain").unwrap();
        store.add_artifact(&live, &b, "text/plain").unwrap();
        store.add_artifact(&live, &a, "text/plain").unwrap();
        store.add_artifact(&done, &c, "text/plain").unwrap();
        store.complete(&done, &json!({})).unwrap();

        let claimed = store.claimed_paths().unwrap();
        assert_eq!(claimed, vec![a, b], "no repeats, none from a terminal job");
    }
}

#[cfg(all(test, feature = "store"))]
mod held_tests {
    // Held statuses: a job parked after an unknown submission outcome leaves only through
    // `JobStore::resolve`.

    use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::rusqlite::Connection;
    use crate::{
        Ext, ExtColumn, JobError, JobRecord, JobResult, JobStore, NewJob, Resolution, StatusModel,
        StoreConfig, StoreHook, Submission, SubmitOptions, COMPLETE, FAILED,
    };
    use serde_json::json;

    const UNKNOWN: &str = "outcome_unknown";

    fn new_job(tag: &str) -> NewJob {
        NewJob {
            request_id: None,
            kind: "gen".into(),
            request: json!({"tag": tag}),
        }
    }

    #[derive(Default)]
    struct Ledger {
        attempts: AtomicI64,
        moves: Mutex<Vec<(String, String)>>,
        resolves: Mutex<Vec<(String, i64)>>,
        fail_resolve: AtomicBool,
    }

    impl StoreHook for Ledger {
        fn on_attempt(&self, _c: &Connection, _j: &JobRecord, _n: i64) -> JobResult<()> {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn on_transition(&self, _c: &Connection, b: &JobRecord, a: &JobRecord) -> JobResult<()> {
            self.moves
                .lock()
                .unwrap()
                .push((b.job.status.clone(), a.job.status.clone()));
            Ok(())
        }
        fn on_resolve(
            &self,
            _c: &Connection,
            job: &JobRecord,
            attempt: i64,
            _r: &Resolution,
        ) -> JobResult<()> {
            if self.fail_resolve.load(Ordering::SeqCst) {
                return Err(JobError::new("ledger", "release failed"));
            }
            self.resolves
                .lock()
                .unwrap()
                .push((job.job.status.clone(), attempt));
            Ok(())
        }
    }

    fn open(dir: &std::path::Path) -> (JobStore, Arc<Ledger>) {
        let ledger = Arc::new(Ledger::default());
        let model = StatusModel::new("queued", ["queued", "running", UNKNOWN])
            .allow("queued", "running")
            .run_status(Some("running"))
            .hold(UNKNOWN);
        let cfg = StoreConfig::new()
            .column(ExtColumn::text("provider_job_id"))
            .external_id("provider_job_id")
            .statuses(model)
            .hook(ledger.clone());
        (
            JobStore::open_configured(dir.join("j.db"), cfg).unwrap(),
            ledger,
        )
    }

    /// Run a job to the point where its submission outcome is unknown and hold it.
    fn held_job(store: &JobStore, tag: &str, opts: &SubmitOptions) -> (String, i64) {
        let id = store
            .submit_with(&new_job(tag), &Ext::new(), opts)
            .unwrap()
            .record
            .job
            .job_id;
        let (_, generation) = store.begin_run_fenced(&id, false).unwrap().unwrap();
        let sub = store.begin_submission_fenced(&id, generation, 3).unwrap();
        assert!(matches!(
            sub,
            Some(Submission::Submit {
                attempt: 1,
                replay: false,
                ..
            })
        ));
        let held = store
            .hold_submission_fenced(
                &id,
                generation,
                &JobError::new("outcome_unknown", "timed out after send"),
                UNKNOWN,
            )
            .unwrap()
            .unwrap();
        assert_eq!(held.job.status, UNKNOWN);
        assert_eq!(held.job.error.as_ref().unwrap()["code"], "outcome_unknown");
        (id, generation)
    }

    #[test]
    fn held_survives_cancel_and_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = open(dir.path());
        let (id, generation) = held_job(&store, "a", &SubmitOptions::new().single_flight("k"));
        let token = store.cancel_token(&id);

        // cancel skips it
        assert_eq!(store.cancel(&id).unwrap().status, UNKNOWN);
        assert!(!token.is_cancelled());
        // delete refuses it
        assert_eq!(store.delete(&id).unwrap_err().code, "illegal_transition");
        assert!(store.get(&id).is_ok());
        // a newer single-flight submit leaves it alone
        let newer = store
            .submit_with(
                &new_job("b"),
                &Ext::new(),
                &SubmitOptions::new().single_flight("k"),
            )
            .unwrap();
        assert!(newer.superseded.is_empty());
        assert_eq!(store.get(&id).unwrap().status, UNKNOWN);
        // no other write moves it
        assert_eq!(
            store.fail(&id, &JobError::new("x", "y")).unwrap_err().code,
            "illegal_transition"
        );
        assert_eq!(
            store.complete(&id, &json!({})).unwrap_err().code,
            "illegal_transition"
        );
        // a recovering runner cannot count a new attempt or start a run on it
        assert_eq!(
            store.begin_submission(&id, 3).unwrap_err().code,
            "illegal_transition"
        );
        assert_eq!(
            store.begin_run(&id, true).unwrap_err().code,
            "illegal_transition"
        );
        assert_eq!(store.get(&id).unwrap().attempts, 1);
        // it is still a stale-attempt fence holder and is not terminal
        assert_eq!(store.generation(&id).unwrap(), generation);
        assert!(!store.get(&id).unwrap().is_terminal());
        // holding twice, or into a status that is not held, is refused
        assert_eq!(
            store
                .hold_submission(&id, &JobError::new("x", "y"), UNKNOWN)
                .unwrap_err()
                .code,
            "illegal_transition"
        );
        assert_eq!(
            store
                .hold_submission(
                    &newer.record.job.job_id,
                    &JobError::new("x", "y"),
                    "running"
                )
                .unwrap_err()
                .code,
            "bad_input"
        );
    }

    #[test]
    fn resolve_resubmit_counts_one_new_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let (store, ledger) = open(dir.path());
        let (id, _) = held_job(&store, "a", &SubmitOptions::new());
        assert_eq!(ledger.attempts.load(Ordering::SeqCst), 1);

        let after = store
            .resolve(&id, &Resolution::Resubmit, Some("queued"))
            .unwrap();
        assert_eq!(after.job.status, "queued");
        assert_eq!(after.ext_str("provider_job_id"), None);
        let subs = store.submissions(&id).unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].state, "failed");
        assert_eq!(
            ledger.resolves.lock().unwrap().clone(),
            vec![("queued".to_string(), 1)]
        );
        assert!(ledger
            .moves
            .lock()
            .unwrap()
            .contains(&(UNKNOWN.to_string(), "queued".to_string())));

        // The job runs again and counts exactly one new attempt, with a new key.
        let (_, generation) = store.begin_run_fenced(&id, false).unwrap().unwrap();
        let sub = store.begin_submission_fenced(&id, generation, 3).unwrap();
        match sub {
            Some(Submission::Submit {
                attempt,
                idempotency_key,
                replay,
            }) => {
                assert_eq!(attempt, 2);
                assert!(!replay);
                assert_eq!(idempotency_key, format!("{id}:2"));
            }
            other => panic!("expected a fresh submit, got {other:?}"),
        }
        assert_eq!(ledger.attempts.load(Ordering::SeqCst), 2);
        assert_eq!(store.get(&id).unwrap().attempts, 2);

        // Resubmit needs a usable target.
        let (id2, _) = held_job(&store, "b", &SubmitOptions::new());
        for to in [None, Some(UNKNOWN), Some("nope"), Some(FAILED)] {
            assert_eq!(
                store
                    .resolve(&id2, &Resolution::Resubmit, to)
                    .unwrap_err()
                    .code,
                "bad_input"
            );
        }
        assert_eq!(store.get(&id2).unwrap().status, UNKNOWN);
    }

    #[test]
    fn resolve_hook_error_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let (store, ledger) = open(dir.path());
        let (id, _) = held_job(&store, "a", &SubmitOptions::new());
        let events_before = store.events_after(&id, 0).unwrap().len();
        let moves_before = ledger.moves.lock().unwrap().len();

        ledger.fail_resolve.store(true, Ordering::SeqCst);
        let e = store
            .resolve(
                &id,
                &Resolution::Abandon(JobError::new("gave_up", "no")),
                None,
            )
            .unwrap_err();
        assert_eq!(e.code, "ledger");
        let job = store.get(&id).unwrap();
        assert_eq!(job.status, UNKNOWN, "still held");
        assert_eq!(job.error.as_ref().unwrap()["code"], "outcome_unknown");
        assert_eq!(store.submissions(&id).unwrap()[0].state, "pending");
        assert_eq!(store.events_after(&id, 0).unwrap().len(), events_before);
        assert!(ledger.resolves.lock().unwrap().is_empty());
        assert!(
            ledger.moves.lock().unwrap().len() >= moves_before,
            "the hook ran, its effects are the app's to roll back with the transaction"
        );

        // With the hook healthy, Abandon ends failed and Adopt ends complete.
        ledger.fail_resolve.store(false, Ordering::SeqCst);
        let gone = store
            .resolve(
                &id,
                &Resolution::Abandon(JobError::new("gave_up", "no")),
                None,
            )
            .unwrap();
        assert_eq!(gone.job.status, FAILED);
        assert_eq!(gone.job.error.as_ref().unwrap()["code"], "gave_up");
        assert_eq!(store.submissions(&id).unwrap()[0].state, "failed");

        let (id2, _) = held_job(&store, "b", &SubmitOptions::new());
        let adopted = store
            .resolve(&id2, &Resolution::Adopt(json!({"url": "u"})), None)
            .unwrap();
        assert_eq!(adopted.job.status, COMPLETE);
        assert_eq!(adopted.job.result, Some(json!({"url": "u"})));
        assert!(adopted.job.error.is_none());
        assert_eq!(store.submissions(&id2).unwrap()[0].state, "accepted");
        assert_eq!(ledger.resolves.lock().unwrap().len(), 2);
    }

    #[test]
    fn resolve_not_held_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (store, ledger) = open(dir.path());
        let queued = store.submit(&new_job("q")).unwrap().0.job_id;
        let done = store.submit(&new_job("d")).unwrap().0.job_id;
        store.complete(&done, &json!({})).unwrap();

        for id in [&queued, &done] {
            let e = store
                .resolve(id, &Resolution::Adopt(json!({})), None)
                .unwrap_err();
            assert_eq!(e.code, "illegal_transition");
        }
        assert_eq!(
            store
                .resolve("missing", &Resolution::Adopt(json!({})), None)
                .unwrap_err()
                .code,
            "job_not_found"
        );
        assert_eq!(store.get(&queued).unwrap().status, "queued");
        assert!(ledger.resolves.lock().unwrap().is_empty());
    }

    #[test]
    fn a_held_status_must_be_non_terminal_and_not_the_initial_one() {
        let dir = tempfile::tempdir().unwrap();
        for model in [
            StatusModel::new("queued", ["queued"]).hold("elsewhere"),
            StatusModel::new("queued", ["queued"]).hold("queued"),
        ] {
            let cfg = StoreConfig::new().statuses(model);
            let e = JobStore::open_configured(dir.path().join("j.db"), cfg).err();
            assert_eq!(e.expect("refused").code, "config");
        }
        let m = StatusModel::new("queued", ["queued", UNKNOWN]).hold(UNKNOWN);
        assert!(m.is_held(UNKNOWN) && !m.is_held("queued"));
    }
}

#[cfg(all(test, feature = "contract"))]
mod genright_tests {
    // GenRight adoption: extension columns over GenRight's real on-disk schema,
    // its `submitted`/`running` vocabulary, provider-id crash safety, the per-attempt
    // spend reservation hook, the `assets(asset_id)` table, and GenRight's own wire.

    use std::collections::HashMap;
    use std::io::{BufReader, Cursor};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::rusqlite::{params, Connection, OptionalExtension};
    use crate::*;
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};

    /// Verbatim copy of `genright/crates/genright-gen/src/store.rs` SCHEMA (pre-swap).
    const GENRIGHT_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS jobs (
  job_id TEXT PRIMARY KEY,
  request_id TEXT UNIQUE,
  kind TEXT NOT NULL,
  provider TEXT NOT NULL,
  model TEXT NOT NULL,
  request_json TEXT NOT NULL,
  status TEXT NOT NULL,
  provider_job_id TEXT,
  attempts INTEGER NOT NULL DEFAULT 0,
  est_usd REAL NOT NULL DEFAULT 0,
  actual_usd REAL,
  error_json TEXT,
  result_json TEXT,
  acked_by TEXT,
  acked_at TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS jobs_status ON jobs(status);
CREATE TABLE IF NOT EXISTS ledger (
  day TEXT NOT NULL,
  job_id TEXT NOT NULL,
  attempt INTEGER NOT NULL,
  reserved_usd REAL NOT NULL,
  actual_usd REAL,
  at TEXT NOT NULL,
  PRIMARY KEY (job_id, attempt)
);
CREATE INDEX IF NOT EXISTS ledger_day ON ledger(day);
CREATE TABLE IF NOT EXISTS job_events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  job_id TEXT NOT NULL,
  at TEXT NOT NULL,
  status TEXT NOT NULL,
  stage TEXT NOT NULL,
  attempt INTEGER NOT NULL,
  message TEXT
);
CREATE INDEX IF NOT EXISTS job_events_job ON job_events(job_id, seq);
CREATE TABLE IF NOT EXISTS assets (
  asset_id TEXT PRIMARY KEY,
  job_id TEXT NOT NULL,
  path TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  bytes INTEGER NOT NULL,
  mime TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS assets_job ON assets(job_id);
CREATE TABLE IF NOT EXISTS settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
";

    /// The app-owned part GenRight keeps (ledger + settings), declared as app schema.
    const APP_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS ledger (
  day TEXT NOT NULL, job_id TEXT NOT NULL, attempt INTEGER NOT NULL,
  reserved_usd REAL NOT NULL, actual_usd REAL, at TEXT NOT NULL,
  PRIMARY KEY (job_id, attempt));
CREATE INDEX IF NOT EXISTS ledger_day ON ledger(day);
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

    fn today() -> String {
        time::OffsetDateTime::now_utc().date().to_string()
    }

    /// GenRight's `ledger::reserve`, as a hook: atomic with the attempt count.
    struct SpendHook;
    impl StoreHook for SpendHook {
        fn on_attempt(&self, conn: &Connection, job: &JobRecord, attempt: i64) -> JobResult<()> {
            let cap: f64 = conn
                .query_row(
                    "SELECT value FROM settings WHERE key='spend_cap_usd'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .and_then(|v| v.parse().ok())
                .unwrap_or(5.0);
            let day = today();
            let (r, a): (f64, f64) = conn.query_row(
                "SELECT COALESCE(SUM(CASE WHEN actual_usd IS NULL THEN reserved_usd ELSE 0 END),0),
                    COALESCE(SUM(actual_usd),0) FROM ledger WHERE day=?1",
                [&day],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let est = job.ext_f64("est_usd").unwrap_or(0.0);
            if r + a + est > cap + 1e-9 {
                return Err(JobError::new(
                    "spend_cap",
                    format!("daily cap ${cap:.2} would be exceeded"),
                ));
            }
            conn.execute(
            "INSERT INTO ledger(day, job_id, attempt, reserved_usd, at) VALUES (?1,?2,?3,?4,?5)",
            params![day, job.job.job_id, attempt, est, "t"],
        )?;
            Ok(())
        }
        fn on_create(&self, _conn: &Connection, job: &JobRecord) -> JobResult<()> {
            if job.ext_str("provider") == Some("forbidden") {
                return Err(JobError::bad_input("provider not allowed"));
            }
            Ok(())
        }
    }

    fn genright_config() -> StoreConfig {
        StoreConfig::new()
            .column(ExtColumn::text("provider").not_null())
            .column(ExtColumn::text("model").not_null())
            .column(ExtColumn::text("provider_job_id"))
            .column(ExtColumn::real("est_usd").not_null().default(0))
            .column(ExtColumn::real("actual_usd"))
            .statuses(
                StatusModel::new("submitted", ["submitted", "running"])
                    .allow("submitted", "running")
                    .allow("running", "submitted"),
            )
            .artifacts(ArtifactNames::new("assets", "asset_id", "asset_id"))
            .external_id("provider_job_id")
            .app_schema(APP_SCHEMA)
            .user_version(None)
            .hook(Arc::new(SpendHook))
    }

    fn sha(path: &Path) -> String {
        Sha256::digest(std::fs::read(path).unwrap())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// A GenRight database as the pre-swap engine leaves it.
    fn genright_fixture(dir: &Path) -> PathBuf {
        let db = dir.join("genright.db");
        let asset = dir.join("a-1.png");
        std::fs::write(&asset, b"png-bytes").unwrap();
        let c = Connection::open(&db).unwrap();
        c.execute_batch(GENRIGHT_SCHEMA).unwrap();
        let desc = json!({"job_id":"j-done","assets":[{"asset_id":"a-1","path":asset.to_string_lossy(),"sha256":sha(&asset),"bytes":9,"mime":"image/png"}]});
        let ins = "INSERT INTO jobs (job_id, request_id, kind, provider, model, request_json, status, provider_job_id, attempts, est_usd, actual_usd, error_json, result_json, acked_by, acked_at, created_at, updated_at) VALUES (?1,?2,'image','fal','flux',?3,?4,?5,?6,?7,?8,NULL,?9,NULL,NULL,?10,?10)";
        c.execute(
            ins,
            params![
                "j-done",
                "rid-done",
                "{\"prompt\":\"a\"}",
                "complete",
                "p-0",
                1,
                0.5,
                0.5,
                desc.to_string(),
                "2026-01-01T00:00:01Z"
            ],
        )
        .unwrap();
        c.execute(
            ins,
            params![
                "j-poll",
                None::<String>,
                "{\"prompt\":\"b\"}",
                "running",
                "p-9",
                1,
                0.25,
                None::<f64>,
                None::<String>,
                "2026-01-01T00:00:02Z"
            ],
        )
        .unwrap();
        c.execute(
            ins,
            params![
                "j-new",
                "rid-new",
                "{\"prompt\":\"c\"}",
                "submitted",
                None::<String>,
                0,
                1.0,
                None::<f64>,
                None::<String>,
                "2026-01-01T00:00:03Z"
            ],
        )
        .unwrap();
        let day = today();
        c.execute(
            "INSERT INTO ledger VALUES (?1,'j-done',1,0.5,0.5,'t')",
            [&day],
        )
        .unwrap();
        c.execute(
            "INSERT INTO ledger VALUES (?1,'j-poll',1,0.25,NULL,'t')",
            [&day],
        )
        .unwrap();
        for stage in ["submitted", "complete"] {
            c.execute("INSERT INTO job_events (job_id, at, status, stage, attempt, message) VALUES ('j-done','t',?1,?1,1,'m')", [stage]).unwrap();
        }
        c.execute(
            "INSERT INTO assets VALUES ('a-1','j-done',?1,?2,9,'image/png','t')",
            params![asset.to_string_lossy(), sha(&asset)],
        )
        .unwrap();
        c.execute("INSERT INTO settings VALUES ('spend_cap_usd','2.0')", [])
            .unwrap();
        db
    }

    fn dump(db: &Path, sql: &str) -> Vec<Vec<String>> {
        let c = Connection::open(db).unwrap();
        let mut st = c.prepare(sql).unwrap();
        let n = st.column_count();
        st.query_map([], |r| {
            (0..n)
                .map(|i| {
                    r.get::<_, crate::rusqlite::types::Value>(i)
                        .map(|v| format!("{v:?}"))
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
    }

    const ORIGINAL_JOB_COLS: &str = "SELECT job_id, request_id, kind, provider, model, request_json, status, provider_job_id, attempts, est_usd, actual_usd, error_json, result_json, acked_by, acked_at, created_at, updated_at FROM jobs ORDER BY job_id";

    fn has_table(db: &Path, t: &str) -> bool {
        Connection::open(db)
            .unwrap()
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
                [t],
                |_| Ok(()),
            )
            .optional()
            .unwrap()
            .is_some()
    }

    fn ledger_rows(store: &JobStore, job_id: &str) -> i64 {
        store
            .read(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM ledger WHERE job_id=?1",
                    [job_id],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
    }

    fn gen_job(rid: Option<&str>) -> NewJob {
        NewJob {
            request_id: rid.map(Into::into),
            kind: "image".into(),
            request: json!({"prompt": "x"}),
        }
    }

    fn gen_ext(est: f64) -> Ext {
        json!({"provider": "fal", "model": "flux", "est_usd": est})
            .as_object()
            .unwrap()
            .clone()
    }

    #[test]
    fn adopts_an_existing_genright_database_without_data_loss() {
        let dir = tempfile::tempdir().unwrap();
        let db = genright_fixture(dir.path());
        let jobs_before = dump(&db, ORIGINAL_JOB_COLS);
        let ledger_before = dump(&db, "SELECT * FROM ledger ORDER BY job_id, attempt");
        let settings_before = dump(&db, "SELECT * FROM settings");
        let assets_before = dump(&db, "SELECT * FROM assets");
        let events_before = dump(
            &db,
            "SELECT seq, job_id, at, status, stage, attempt, message FROM job_events ORDER BY seq",
        );

        // 0.1's failure mode is now explicit and touches nothing.
        let e = JobStore::open(&db)
            .err()
            .expect("default config must refuse GenRight's schema");
        assert_eq!(e.code, "schema");
        assert!(
            e.message.contains("provider") && e.message.contains("model"),
            "{}",
            e.message
        );
        assert!(!has_table(&db, "artifacts"));

        let store = JobStore::open_configured(&db, genright_config()).unwrap();
        assert!(store.adoption().existing_jobs_table);
        assert_eq!(
            store.adoption().added_columns,
            vec![
                "job_events.progress".to_string(),
                "jobs.attempt_gen".to_string()
            ]
        );
        assert!(
            !has_table(&db, "artifacts"),
            "uses assets, creates no default artifact table"
        );

        assert_eq!(
            dump(&db, ORIGINAL_JOB_COLS),
            jobs_before,
            "jobs rows unchanged"
        );
        assert_eq!(
            dump(&db, "SELECT * FROM ledger ORDER BY job_id, attempt"),
            ledger_before
        );
        assert_eq!(dump(&db, "SELECT * FROM settings"), settings_before);
        assert_eq!(dump(&db, "SELECT * FROM assets"), assets_before);
        assert_eq!(
        dump(
            &db,
            "SELECT seq, job_id, at, status, stage, attempt, message FROM job_events ORDER BY seq"
        ),
        events_before
    );

        // Existing rows map onto records with GenRight's wire fields.
        let done = store.record("j-done").unwrap();
        let v = done.to_value();
        assert_eq!(
            (
                v["provider"].as_str(),
                v["model"].as_str(),
                v["provider_job_id"].as_str()
            ),
            (Some("fal"), Some("flux"), Some("p-0"))
        );
        assert_eq!(
            (v["est_usd"].as_f64(), v["actual_usd"].as_f64()),
            (Some(0.5), Some(0.5))
        );
        assert_eq!(v["status"], "complete");
        assert_eq!(
            done.job.result.as_ref().unwrap()["assets"][0]["asset_id"],
            "a-1"
        );
        assert_eq!(
            store.record_by_request("rid-new").unwrap().ext["est_usd"],
            json!(1.0)
        );
        assert_eq!(store.non_terminal_ids().unwrap(), vec!["j-poll", "j-new"]);
        let evs = store.events_after("j-done", 0).unwrap();
        assert_eq!(evs.len(), 2);
        assert!(evs.iter().all(|e| e.progress.is_none()));
        let a = store.get_artifact("a-1").unwrap();
        assert!(store.verify_artifact(&a).unwrap());
        assert_eq!(store.artifact_value(&a)["asset_id"], "a-1");
        assert!(store.artifact_value(&a).get("artifact_id").is_none());

        // Legacy in-flight jobs: one with a provider id resumes, one without submits.
        assert_eq!(
            store.begin_submission("j-poll", 3).unwrap(),
            Some(Submission::Resume {
                external_id: "p-9".into(),
                attempt: 1
            })
        );
        assert!(matches!(
            store.begin_submission("j-new", 3).unwrap(),
            Some(Submission::Submit {
                attempt: 1,
                replay: false,
                ..
            })
        ));
        assert_eq!(ledger_rows(&store, "j-new"), 1);

        // New jobs work against the adopted schema; NOT NULL ext is enforced up front.
        assert_eq!(store.submit(&gen_job(None)).unwrap_err().code, "bad_input");
        let (r, dedup) = store
            .submit_ext(&gen_job(Some("rid-x")), &gen_ext(0.1))
            .unwrap();
        assert!(!dedup && r.job.status == "submitted" && r.ext["provider"] == "fal");
        assert!(
            store
                .submit_ext(&gen_job(Some("rid-x")), &gen_ext(0.1))
                .unwrap()
                .1
        );
        drop(store);
        // Reopen is idempotent: nothing more to add.
        let again = JobStore::open_configured(&db, genright_config()).unwrap();
        assert!(again.adoption().added_columns.is_empty());
        assert_eq!(again.list(&ListFilter::default()).unwrap().0.len(), 4);
    }

    #[test]
    fn status_transitions_are_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open_configured(dir.path().join("j.db"), genright_config()).unwrap();
        let (r, _) = store.submit_ext(&gen_job(None), &gen_ext(0.0)).unwrap();
        let id = r.job.job_id;
        assert_eq!(r.job.status, "submitted");
        let e = store
            .transition(&id, &Transition::to("queued"))
            .unwrap_err();
        assert_eq!(e.code, "illegal_transition", "undeclared status");
        let up = store
            .transition(&id, &Transition::to("running"))
            .unwrap()
            .unwrap();
        assert_eq!(up.job.status, "running");
        let back = store
            .transition(&id, &Transition::to("submitted"))
            .unwrap()
            .unwrap();
        assert_eq!(back.job.status, "submitted");
        assert!(store.complete(&id, &json!({"ok": true})).unwrap());
        assert!(store
            .transition(&id, &Transition::to("running"))
            .unwrap()
            .is_none());
        assert_eq!(
            store.get(&id).unwrap().status,
            "complete",
            "terminal never moves"
        );

        // Default vocabulary: running may not go back to queued.
        let plain = JobStore::open(dir.path().join("p.db")).unwrap();
        let (j, _) = plain.submit(&gen_job(None)).unwrap();
        assert_eq!(j.status, QUEUED);
        plain.begin_attempt(&j.job_id).unwrap();
        assert_eq!(
            plain
                .transition(&j.job_id, &Transition::to(QUEUED))
                .unwrap_err()
                .code,
            "illegal_transition"
        );

        // A model that names an undeclared status is refused at open.
        let bad = StoreConfig::new().statuses(StatusModel::new("pending", ["queued"]));
        assert_eq!(
            JobStore::open_configured(dir.path().join("b.db"), bad)
                .err()
                .unwrap()
                .code,
            "config"
        );
    }

    #[test]
    fn spend_hook_rolls_back_with_the_attempt_and_the_insert() {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open_configured(dir.path().join("j.db"), genright_config()).unwrap();
        store
            .write(|c| Ok(c.execute("INSERT INTO settings VALUES ('spend_cap_usd','1.0')", [])?))
            .unwrap();
        let (a, _) = store.submit_ext(&gen_job(None), &gen_ext(0.75)).unwrap();
        let (b, _) = store.submit_ext(&gen_job(None), &gen_ext(0.5)).unwrap();
        assert!(matches!(
            store.begin_submission(&a.job.job_id, 3).unwrap(),
            Some(Submission::Submit { attempt: 1, .. })
        ));
        // 0.75 + 0.5 > 1.0: the reservation fails, so the attempt is not counted either.
        let e = store.begin_submission(&b.job.job_id, 3).unwrap_err();
        assert_eq!(e.code, "spend_cap");
        let b_now = store.record(&b.job.job_id).unwrap();
        assert_eq!(
            b_now.job.attempts, 0,
            "attempt rolled back with the reservation"
        );
        assert_eq!(ledger_rows(&store, &b.job.job_id), 0);
        assert!(store.submissions(&b.job.job_id).unwrap().is_empty());
        assert_eq!(b_now.job.status, "submitted");

        // A failing create hook rolls back the job row itself.
        let mut ext = gen_ext(0.0);
        ext.insert("provider".into(), json!("forbidden"));
        assert_eq!(
            store
                .submit_ext(&gen_job(Some("nope")), &ext)
                .unwrap_err()
                .code,
            "bad_input"
        );
        assert_eq!(
            store.get_by_request("nope").unwrap_err().code,
            "job_not_found"
        );

        // Through the Runner (per-run attempts): a refused attempt fails the job, unspent.
        struct Never;
        impl JobHandler for Never {
            fn run(&self, _: &Job, _: &JobControl) -> JobResult<Value> {
                panic!("must not run when the hook refuses the attempt")
            }
        }
        let store = Arc::new(store);
        let runner = Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            Arc::new(Never),
        );
        match runner.run(&b.job.job_id).unwrap() {
            RunOutcome::Finished(j) => {
                assert_eq!(j.status, FAILED);
                assert_eq!(j.error.unwrap()["code"], "spend_cap");
                assert_eq!(j.attempts, 0);
            }
            o => panic!("{o:?}"),
        }
        assert_eq!(ledger_rows(&store, &b.job.job_id), 0);
    }

    /// Provider double: idempotent on the submission key, scripted poll results.
    #[derive(Default)]
    struct FakeProvider {
        by_key: Mutex<HashMap<String, String>>,
        polls: Mutex<HashMap<String, Vec<&'static str>>>,
        script: Mutex<Vec<Vec<&'static str>>>,
        submits: AtomicUsize,
    }
    impl FakeProvider {
        fn scripted(script: Vec<Vec<&'static str>>) -> Arc<Self> {
            Arc::new(Self {
                script: Mutex::new(script),
                ..Self::default()
            })
        }
        /// Charges once per distinct key; a replayed key returns the same id.
        fn submit(&self, key: &str) -> String {
            let mut m = self.by_key.lock().unwrap();
            if let Some(id) = m.get(key) {
                return id.clone();
            }
            self.submits.fetch_add(1, Ordering::SeqCst);
            let id = format!("p-{}", m.len() + 1);
            let mut s = self.script.lock().unwrap();
            let polls = if s.is_empty() {
                vec!["done"]
            } else {
                s.remove(0)
            };
            self.polls.lock().unwrap().insert(id.clone(), polls);
            m.insert(key.into(), id.clone());
            id
        }
        fn poll(&self, id: &str) -> &'static str {
            let mut p = self.polls.lock().unwrap();
            let q = p.get_mut(id).expect("polled an unknown provider id");
            if q.len() > 1 {
                q.remove(0)
            } else {
                q[0]
            }
        }
    }

    /// GenRight's runner loop over the generic store.
    struct GenHandler {
        provider: Arc<FakeProvider>,
    }
    impl JobHandler for GenHandler {
        fn run(&self, _job: &Job, ctl: &JobControl) -> JobResult<Value> {
            loop {
                match ctl.begin_submission()? {
                    None => return Err(JobError::cancelled()),
                    Some(Submission::Exhausted { .. }) => {
                        return Err(JobError::new(
                            "max_attempts",
                            "provider failed on every allowed attempt",
                        ))
                    }
                    Some(Submission::Submit {
                        idempotency_key, ..
                    }) => {
                        let pid = self.provider.submit(&idempotency_key);
                        ctl.accept_submission(&pid, Some("running"))?;
                    }
                    Some(Submission::Resume { external_id, .. }) => {
                        match self.provider.poll(&external_id) {
                            "running" => {
                                return Err(JobError::retryable(
                                    "offline",
                                    "provider still running",
                                ))
                            }
                            "failed" => {
                                ctl.fail_submission(
                                    &JobError::new("provider_failed", "confirmed failure"),
                                    Some("submitted"),
                                )?;
                            }
                            _ => return Ok(json!({"provider_job_id": external_id})),
                        }
                    }
                }
            }
        }
    }

    fn gen_runner(db: &Path, locks: &Path, p: &Arc<FakeProvider>) -> Runner {
        let store = Arc::new(JobStore::open_configured(db, genright_config()).unwrap());
        Runner::new(
            store,
            JobLocks::new(locks),
            Arc::new(GenHandler {
                provider: p.clone(),
            }),
        )
        .with_attempt_policy(AttemptPolicy::ByHandler)
        .with_max_attempts(3)
    }

    #[test]
    fn crash_and_restart_never_double_submits() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("j.db");
        let provider = FakeProvider::scripted(vec![]);

        // Process 1 counts attempt 1 (reserving spend) and dies before the provider id is stored.
        let store = JobStore::open_configured(&db, genright_config()).unwrap();
        let (r, _) = store.submit_ext(&gen_job(None), &gen_ext(0.5)).unwrap();
        let id = r.job.job_id.clone();
        let Some(Submission::Submit {
            attempt: 1,
            idempotency_key: k1,
            replay: false,
        }) = store.begin_submission(&id, 3).unwrap()
        else {
            panic!("first submission")
        };
        let _accepted_by_provider = provider.submit(&k1); // reached the provider, then crash
        drop(store);

        // Process 2: same attempt and key, no second reservation; the provider dedups.
        let store = JobStore::open_configured(&db, genright_config()).unwrap();
        let Some(Submission::Submit {
            attempt: 1,
            idempotency_key: k1b,
            replay: true,
        }) = store.begin_submission(&id, 3).unwrap()
        else {
            panic!("replay")
        };
        assert_eq!(k1, k1b);
        let pid = provider.submit(&k1b);
        store.accept_submission(&id, &pid, Some("running")).unwrap();
        drop(store);

        // Process 3: stored provider id means poll, never resubmit.
        let store = JobStore::open_configured(&db, genright_config()).unwrap();
        assert_eq!(
            store.begin_submission(&id, 3).unwrap(),
            Some(Submission::Resume {
                external_id: pid.clone(),
                attempt: 1
            })
        );
        let rec = store.record(&id).unwrap();
        assert_eq!((rec.job.status.as_str(), rec.job.attempts), ("running", 1));
        assert_eq!(provider.submits.load(Ordering::SeqCst), 1);
        assert_eq!(ledger_rows(&store, &id), 1);
        drop(store);

        // Runner, GenRight loop: confirmed failure resubmits; a pause then restart resumes by id.
        let p = FakeProvider::scripted(vec![vec!["failed"], vec!["running", "done"]]);
        let runner = gen_runner(&db, &dir.path().join("locks"), &p);
        let (j, _) = runner
            .store()
            .submit_ext(&gen_job(None), &gen_ext(0.25))
            .unwrap();
        let out = runner.run(&j.job.job_id).unwrap();
        assert!(matches!(out, RunOutcome::Paused(_)), "{out:?}");
        drop(runner);
        let runner = gen_runner(&db, &dir.path().join("locks"), &p);
        assert!(runner.recoverable_ids().unwrap().contains(&j.job.job_id));
        let RunOutcome::Finished(done) = runner.run(&j.job.job_id).unwrap() else {
            panic!()
        };
        assert_eq!((done.status.as_str(), done.attempts), (COMPLETE, 2));
        assert_eq!(
            p.submits.load(Ordering::SeqCst),
            2,
            "one per attempt, none on resume"
        );
        let subs: Vec<String> = runner
            .store()
            .submissions(&j.job.job_id)
            .unwrap()
            .into_iter()
            .map(|s| s.state)
            .collect();
        assert_eq!(subs, ["failed", "accepted"]);
        assert_eq!(ledger_rows(runner.store(), &j.job.job_id), 2);

        // Bounded resubmission: three confirmed failures then max_attempts.
        let p = FakeProvider::scripted(vec![
            vec!["failed"],
            vec!["failed"],
            vec!["failed"],
            vec!["failed"],
        ]);
        let runner = gen_runner(&db, &dir.path().join("locks"), &p);
        let (j, _) = runner
            .store()
            .submit_ext(&gen_job(None), &gen_ext(0.0))
            .unwrap();
        let RunOutcome::Finished(f) = runner.run(&j.job.job_id).unwrap() else {
            panic!()
        };
        assert_eq!((f.status.as_str(), f.attempts), (FAILED, 3));
        assert_eq!(f.error.unwrap()["code"], "max_attempts");
        assert_eq!(p.submits.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn custom_assets_table_and_wire_names() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("j.db");
        let store = JobStore::open_configured(&db, genright_config()).unwrap();
        assert!(has_table(&db, "assets") && !has_table(&db, "artifacts"));
        let (r, _) = store.submit_ext(&gen_job(None), &gen_ext(0.0)).unwrap();
        let f = dir.path().join("x.png");
        std::fs::write(&f, b"abc").unwrap();
        let a = store
            .add_artifact_with_id(&r.job.job_id, "sha-abc", &f, "image/png")
            .unwrap();
        // Idempotent by id (GenRight records descriptors with INSERT OR REPLACE).
        store
            .add_artifact_with_id(&r.job.job_id, "sha-abc", &f, "image/png")
            .unwrap();
        assert_eq!(store.artifacts(&r.job.job_id).unwrap(), vec![a.clone()]);
        let n: i64 = store
            .read(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM assets WHERE asset_id='sha-abc'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(n, 1);
        let v = store.artifact_value(&a);
        assert_eq!(v["asset_id"], "sha-abc");
        assert!(v.get("artifact_id").is_none());

        // Default names are unchanged.
        let plain = JobStore::open(dir.path().join("p.db")).unwrap();
        let (j, _) = plain.submit(&gen_job(None)).unwrap();
        let pa = plain.add_artifact(&j.job_id, &f, "image/png").unwrap();
        assert!(plain.artifact_value(&pa)["artifact_id"].is_string());
        assert!(has_table(&dir.path().join("p.db"), "artifacts"));
    }

    struct GenWire;
    impl PayloadMapper for GenWire {
        fn input(&self, method: &str, mut p: Value) -> JobResult<Value> {
            if method == "job.wait" {
                if let Some(t) = p.get("timeout_s").cloned() {
                    p["wait_timeout_s"] = t;
                }
            }
            if method == "job.submit" {
                // GenRight's generate input carries provider/model at the top level.
                let ext = json!({"provider": p["provider"], "model": p["model"], "est_usd": p["est_usd"].as_f64().unwrap_or(0.0)});
                p["ext"] = ext;
            }
            Ok(p)
        }
        fn output(&self, _method: &str, mut v: Value) -> JobResult<Value> {
            if let Some(o) = v.as_object_mut() {
                o.remove("deduplicated");
            }
            Ok(v)
        }
        fn event(&self, mut e: Value) -> Value {
            if let Some(o) = e.as_object_mut() {
                o.remove("seq");
            }
            e
        }
        fn error(&self, _method: &str, mut e: JobError) -> JobError {
            if e.code == "artifact_not_found" {
                e.code = "asset_not_found".into();
            }
            e
        }
    }

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for SharedBuf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn custom_stdio_contract_keeps_the_app_wire() {
        let dir = tempfile::tempdir().unwrap();
        let p = FakeProvider::scripted(vec![]);
        let runner = Arc::new(gen_runner(
            &dir.path().join("j.db"),
            &dir.path().join("locks"),
            &p,
        ));
        let cmds = JobCommands::new(runner.clone())
            .with_name("artifact.resolve", "asset.resolve")
            .without("job.recover")
            .without("job.recoverable")
            .without("job.events")
            .with_mapper(Arc::new(GenWire));
        let d = Arc::new(
        Dispatcher::new("genright-engine", "9.9.9")
            .without_builtin("ping")
            .with_doctor(Arc::new(
                |dry, methods| json!({"contract": "genright", "dry_run": dry, "commands": methods}),
            ))
            .with_cli_target("asset", "asset_id")
            .with(Arc::new(cmds)),
    );
        let methods = d.methods();
        assert!(methods.contains(&"asset.resolve".to_string()));
        for gone in [
            "artifact.resolve",
            "job.recover",
            "job.recoverable",
            "job.events",
            "ping",
        ] {
            assert!(!methods.contains(&gone.to_string()), "{gone}");
        }

        let input = [
        r#"{"type":"request","id":1,"method":"doctor"}"#,
        r#"{"type":"request","id":2,"method":"ping"}"#,
        r#"{"type":"request","id":3,"method":"job.submit","params":{"kind":"image","request_id":"g1","provider":"fal","model":"flux","est_usd":0.1,"request":{"prompt":"x"},"run":true}}"#,
        r#"{"type":"request","id":5,"method":"asset.resolve","params":{"asset_id":"missing"}}"#,
        r#"{"type":"request","id":6,"method":"job.recover"}"#,
        r#"{"type":"request","id":7,"method":"shutdown"}"#,
    ]
    .join("\n");
        let out = SharedBuf::default();
        serve(
            d.clone(),
            BufReader::new(Cursor::new(input)),
            out.clone(),
            false,
        )
        .unwrap();
        let frames: Vec<Value> = String::from_utf8(out.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let resp = |id: u64| {
            frames
                .iter()
                .find(|f| f["type"] == "response" && f["id"] == id)
                .unwrap_or_else(|| panic!("no response {id}"))
                .clone()
        };
        assert_eq!(resp(1)["result"]["contract"], "genright");
        assert_eq!(resp(2)["error"]["code"], "unknown_method");
        let sub = resp(3);
        assert_eq!(sub["result"]["status"], "complete", "{sub}");
        assert_eq!(sub["result"]["provider"], "fal");
        assert_eq!(sub["result"]["provider_job_id"], "p-1");
        assert!(sub["result"].get("deduplicated").is_none());
        let events: Vec<&Value> = frames
            .iter()
            .filter(|f| f["type"] == "event" && f["id"] == 3)
            .collect();
        assert!(!events.is_empty() && events.iter().all(|e| e["event"].get("seq").is_none()));
        assert_eq!(resp(5)["error"]["code"], "asset_not_found");
        assert_eq!(resp(6)["error"]["code"], "unknown_method");

        // `timeout_s` reaches the canonical `wait_timeout_s` (default would be 30s).
        let sink: Sink = Arc::new(|_| {});
        d.call(
            "job.submit",
            &json!({"kind": "image", "request_id": "g2", "provider": "fal", "model": "flux"}),
            false,
            &sink,
        )
        .unwrap();
        // serve joined the submit thread; wait follows the finished job.
        let wait = json!({"result": d.call("job.wait", &json!({"request_id": "g1", "timeout_s": 20}), false, &sink).unwrap()});
        assert_eq!(
            (
                wait["result"]["timed_out"].as_bool(),
                wait["result"]["model"].as_str()
            ),
            (Some(false), Some("flux"))
        );
        let t = std::time::Instant::now();
        let w = d
            .call(
                "job.wait",
                &json!({"request_id": "g2", "timeout_s": 0}),
                false,
                &sink,
            )
            .unwrap();
        assert!(w["timed_out"] == true && t.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(w["status"], "submitted");

        // CLI: `asset resolve <id>` fills asset_id; the result uses the asset wire id.
        let job_id = runner.store().get_by_request("g1").unwrap().job_id;
        let f = dir.path().join("a.png");
        std::fs::write(&f, b"img").unwrap();
        runner
            .store()
            .add_artifact_with_id(&job_id, "a-7", &f, "image/png")
            .unwrap();
        let (mut o, mut e) = (Vec::new(), Vec::new());
        let code = run_cli(
            &d,
            ["asset", "resolve", "a-7"].iter().map(|s| s.to_string()),
            &mut std::io::empty(),
            &mut o,
            &mut e,
        );
        let v: Value = serde_json::from_slice(&o).unwrap();
        assert_eq!(code, 0, "{v}");
        assert_eq!(
            (v["asset_id"].as_str(), v["verified"].as_bool()),
            (Some("a-7"), Some(true))
        );
    }
}

/// Caller-invoked pruning of finished jobs (`JobStore::prune`) and the optional bound applied at
/// submit time (`SubmitOptions::prune`). Artifact files are returned to the caller, never deleted.
#[cfg(all(test, feature = "store"))]
mod restored_prune_tests {
    use std::time::Duration;

    use crate::{ExtColumn, JobError, JobStore, NewJob, PrunePolicy, StoreConfig, SubmitOptions};
    use serde_json::json;

    fn new_job(tag: &str) -> NewJob {
        NewJob {
            request_id: None,
            kind: "scan".into(),
            request: json!({"tag": tag}),
        }
    }

    fn open(dir: &std::path::Path) -> JobStore {
        JobStore::open_configured(dir.join("j.db"), StoreConfig::new()).unwrap()
    }

    /// A finished job with an event and an artifact file on disk.
    fn finished(store: &JobStore, dir: &std::path::Path, tag: &str) -> String {
        let id = store.submit(&new_job(tag)).unwrap().0.job_id;
        store.add_event(&id, "work", Some(0.5), None).unwrap();
        let file = dir.join(format!("{tag}.bin"));
        std::fs::write(&file, tag).unwrap();
        store.add_artifact(&id, &file, "text/plain").unwrap();
        store.complete(&id, &json!({"tag": tag})).unwrap();
        id
    }

    fn set_updated(store: &JobStore, id: &str, at: &str) {
        store
            .write(|c| {
                c.execute(
                    "UPDATE jobs SET updated_at=?2, created_at=?2 WHERE job_id=?1",
                    [id, at],
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn count(store: &JobStore, table: &str) -> i64 {
        store
            .read(|c| Ok(c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?))
            .unwrap()
    }

    #[test]
    fn a_policy_without_a_limit_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        finished(&store, dir.path(), "a");
        let e = store.prune(&PrunePolicy::new()).unwrap_err();
        assert_eq!(e.code, "bad_input");
        assert_eq!(count(&store, "jobs"), 1);
    }

    #[test]
    fn older_than_removes_terminal_jobs_with_events_and_artifact_rows_but_not_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let old = finished(&store, dir.path(), "old");
        let fresh = finished(&store, dir.path(), "fresh");
        let running = store.submit(&new_job("running")).unwrap().0.job_id;
        set_updated(&store, &old, "2020-01-01T00:00:00Z");
        set_updated(&store, &running, "2020-01-01T00:00:00Z");

        let report = store
            .prune(&PrunePolicy::new().older_than(Duration::from_secs(3600)))
            .unwrap();
        assert_eq!(report.jobs, vec![old.clone()]);
        assert_eq!(report.events, 1);
        assert_eq!(report.artifacts.len(), 1);
        let path = std::path::Path::new(&report.artifacts[0].path);
        assert!(
            path.exists(),
            "the caller owns artifact files; they are returned, not deleted"
        );
        assert!(store.get(&old).is_err());
        assert!(store.get(&fresh).is_ok());
        assert!(
            !store.get(&running).unwrap().is_terminal(),
            "a non-terminal job is never pruned, however old"
        );
        assert_eq!(count(&store, "job_events"), 1);
        assert_eq!(count(&store, "artifacts"), 1);
    }

    #[test]
    fn keep_latest_keeps_the_newest_terminal_jobs_and_every_live_job() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let ids: Vec<String> = (0..5)
            .map(|i| {
                let id = finished(&store, dir.path(), &format!("j{i}"));
                set_updated(&store, &id, &format!("2024-01-0{}T00:00:00Z", i + 1));
                id
            })
            .collect();
        let live = store.submit(&new_job("live")).unwrap().0.job_id;
        set_updated(&store, &live, "2000-01-01T00:00:00Z");

        let report = store.prune(&PrunePolicy::new().keep_latest(2)).unwrap();
        let mut gone = report.jobs.clone();
        gone.sort();
        let mut want = vec![ids[0].clone(), ids[1].clone(), ids[2].clone()];
        want.sort();
        assert_eq!(gone, want);
        assert!(store.get(&ids[3]).is_ok() && store.get(&ids[4]).is_ok());
        assert!(store.get(&live).is_ok());
        assert_eq!(report.artifacts.len(), 3);
    }

    #[test]
    fn both_limits_apply_independently() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let a = finished(&store, dir.path(), "a");
        let b = finished(&store, dir.path(), "b");
        let c = finished(&store, dir.path(), "c");
        set_updated(&store, &a, "2020-01-01T00:00:00Z");
        set_updated(&store, &b, "2999-01-02T00:00:00Z");
        set_updated(&store, &c, "2999-01-03T00:00:00Z");
        // a is too old; b is beyond the newest one even though it is young.
        let report = store
            .prune(
                &PrunePolicy::new()
                    .older_than(Duration::from_secs(3600))
                    .keep_latest(1),
            )
            .unwrap();
        let mut gone = report.jobs;
        gone.sort();
        let mut want = vec![a, b];
        want.sort();
        assert_eq!(gone, want);
        assert!(store.get(&c).is_ok());
    }

    #[test]
    fn failed_and_cancelled_jobs_are_terminal_too() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let f = store.submit(&new_job("f")).unwrap().0.job_id;
        store.fail(&f, &JobError::new("boom", "x")).unwrap();
        let c = store.submit(&new_job("c")).unwrap().0.job_id;
        store.cancel(&c).unwrap();
        let report = store.prune(&PrunePolicy::new().keep_latest(0)).unwrap();
        assert_eq!(report.jobs.len(), 2);
        assert_eq!(store.get(&f).unwrap_err().code, "job_not_found");
    }

    #[test]
    fn prune_is_one_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let a = finished(&store, dir.path(), "a");
        let b = finished(&store, dir.path(), "b");
        // Deleting b's job row (the last step) fails after every event and artifact row already went.
        store
            .write(|c| {
                c.execute_batch(&format!(
                    "CREATE TRIGGER block_b BEFORE DELETE ON jobs WHEN OLD.job_id='{b}' \
                     BEGIN SELECT RAISE(ABORT,'blocked'); END;"
                ))?;
                Ok(())
            })
            .unwrap();
        assert!(store.prune(&PrunePolicy::new().keep_latest(0)).is_err());
        assert!(store.get(&a).is_ok() && store.get(&b).is_ok());
        assert_eq!(count(&store, "jobs"), 2);
        assert_eq!(count(&store, "job_events"), 2);
        assert_eq!(count(&store, "artifacts"), 2);
    }

    #[test]
    fn submit_time_bound_prunes_in_the_submit_transaction_and_reports_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let a = finished(&store, dir.path(), "a");
        let b = finished(&store, dir.path(), "b");
        let c = finished(&store, dir.path(), "c");
        set_updated(&store, &a, "2024-01-01T00:00:00Z");
        set_updated(&store, &b, "2024-01-02T00:00:00Z");
        set_updated(&store, &c, "2024-01-03T00:00:00Z");
        let s = store
            .submit_with(
                &new_job("new"),
                &Default::default(),
                &SubmitOptions::new().prune(PrunePolicy::new().keep_latest(1)),
            )
            .unwrap();
        let mut gone = s.pruned.jobs.clone();
        gone.sort();
        let mut want = vec![a, b];
        want.sort();
        assert_eq!(gone, want);
        assert_eq!(s.pruned.artifacts.len(), 2);
        assert!(store.get(&c).is_ok());
        assert!(!store.get(&s.record.job.job_id).unwrap().is_terminal());
    }

    #[test]
    fn prune_removes_submission_rows_with_the_job() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = StoreConfig::new()
            .column(ExtColumn::text("provider_job_id"))
            .external_id("provider_job_id");
        let store = JobStore::open_configured(dir.path().join("j.db"), cfg).unwrap();
        let id = store.submit(&new_job("s")).unwrap().0.job_id;
        store.begin_submission(&id, 3).unwrap();
        store.complete(&id, &json!({})).unwrap();
        let report = store.prune(&PrunePolicy::new().keep_latest(0)).unwrap();
        assert_eq!(report.submissions, 1);
        assert_eq!(count(&store, "rk_job_submissions"), 0);
    }

    #[test]
    fn keep_total_counts_and_removes_only_terminal_rows() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let mut terminal = Vec::new();
        for i in 0..201 {
            let id = store.submit(&new_job(&format!("t{i}"))).unwrap().0.job_id;
            store.complete(&id, &json!({})).unwrap();
            set_updated(
                &store,
                &id,
                &format!("2024-01-01T00:{:02}:{:02}Z", i / 60, i % 60),
            );
            terminal.push(id);
        }
        let active: Vec<String> = (0..3)
            .map(|i| {
                let id = store.submit(&new_job(&format!("a{i}"))).unwrap().0.job_id;
                set_updated(&store, &id, "2000-01-01T00:00:00Z");
                id
            })
            .collect();

        // Active rows neither count toward the bound nor are removed by it.
        let report = store.prune(&PrunePolicy::new().keep_total(200)).unwrap();
        assert_eq!(
            report.jobs,
            vec![terminal[0].clone()],
            "only the oldest went"
        );
        assert_eq!(
            count(&store, "jobs"),
            203,
            "200 terminal rows plus 3 active"
        );
        for id in &active {
            assert!(store.get(id).is_ok(), "an active job is never dropped");
        }
        assert!(store.get(&terminal[200]).is_ok());

        // More active jobs than the bound: the newest `n` terminal rows still stay.
        let report = store.prune(&PrunePolicy::new().keep_total(2)).unwrap();
        assert_eq!(report.jobs.len(), 198);
        assert_eq!(count(&store, "jobs"), 5);
        for id in &active {
            assert!(store.get(id).is_ok());
        }
        assert!(store.get(&terminal[200]).is_ok());
        assert!(store.get(&terminal[199]).is_ok());
    }

    #[test]
    fn keep_total_in_a_submit_bounds_the_terminal_rows_only() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        for i in 0..5 {
            let id = store.submit(&new_job(&format!("t{i}"))).unwrap().0.job_id;
            store.complete(&id, &json!({})).unwrap();
            set_updated(&store, &id, &format!("2024-01-0{}T00:00:00Z", i + 1));
        }
        let s = store
            .submit_with(
                &new_job("new"),
                &Default::default(),
                &SubmitOptions::new().prune(PrunePolicy::new().keep_total(3)),
            )
            .unwrap();
        assert_eq!(s.pruned.jobs.len(), 2);
        assert_eq!(
            count(&store, "jobs"),
            4,
            "three kept terminal rows plus the new job"
        );
        assert!(!store.get(&s.record.job.job_id).unwrap().is_terminal());
    }
}

/// Single-flight, latest-wins submit keyed by a caller string: a queued predecessor is superseded
/// and never handed to a handler, a running one is signalled and its late result discarded, and
/// keys are independent. Jobs live in a temporary database.
#[cfg(all(test, feature = "store"))]
mod restored_single_flight_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::{
        Job, JobControl, JobHandler, JobLocks, JobResult, JobStore, NewJob, RunOutcome, Runner,
        SubmitOptions, CANCELLED, COMPLETE, SUPERSEDED,
    };
    use serde_json::{json, Value};

    fn new_job(tag: &str) -> NewJob {
        NewJob {
            request_id: None,
            kind: "scan".into(),
            request: json!({"tag": tag}),
        }
    }

    fn flight(key: &str) -> SubmitOptions {
        SubmitOptions::new().single_flight(key)
    }

    fn open(dir: &std::path::Path) -> Arc<JobStore> {
        Arc::new(JobStore::open(dir.join("j.db")).unwrap())
    }

    struct Counter(AtomicUsize);

    impl JobHandler for Counter {
        fn run(&self, _job: &Job, _ctl: &JobControl) -> JobResult<Value> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(json!({}))
        }
    }

    #[test]
    fn queued_predecessor_is_superseded_and_never_handed_to_a_handler() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let a = store
            .submit_with(&new_job("a"), &Default::default(), &flight("scan:home"))
            .unwrap();
        assert!(a.superseded.is_empty());
        let b = store
            .submit_with(&new_job("b"), &Default::default(), &flight("scan:home"))
            .unwrap();
        let (a_id, b_id) = (a.record.job.job_id, b.record.job.job_id);
        assert_ne!(a_id, b_id);
        assert_eq!(b.superseded, vec![a_id.clone()]);

        let old = store.get(&a_id).unwrap();
        assert_eq!(old.status, CANCELLED);
        let err = old.error.unwrap();
        assert_eq!(err["code"], SUPERSEDED);
        assert!(err["message"].as_str().unwrap().contains(&b_id));
        assert!(!store.get(&b_id).unwrap().is_terminal());

        let counter = Arc::new(Counter(AtomicUsize::new(0)));
        let runner = Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            counter.clone(),
        );
        assert!(
            matches!(runner.run(&a_id).unwrap(), RunOutcome::Finished(j) if j.status == CANCELLED)
        );
        assert_eq!(counter.0.load(Ordering::SeqCst), 0);
        assert!(
            matches!(runner.run(&b_id).unwrap(), RunOutcome::Finished(j) if j.status == COMPLETE)
        );
    }

    /// Runs until its token fires, then returns a late `Ok` result to prove it is discarded.
    struct Late {
        entered: Mutex<mpsc::Sender<()>>,
    }

    impl JobHandler for Late {
        fn run(&self, _job: &Job, ctl: &JobControl) -> JobResult<Value> {
            let token = ctl.cancel_token();
            self.entered.lock().unwrap().send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !token.is_cancelled() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(
                token.is_cancelled(),
                "superseded predecessor must be told to stop"
            );
            Ok(json!({"stale": true}))
        }
    }

    #[test]
    fn running_predecessor_is_cancelled_signalled_and_its_late_result_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let (tx, rx) = mpsc::channel();
        let runner = Arc::new(Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            Arc::new(Late {
                entered: Mutex::new(tx),
            }),
        ));
        let a = store
            .submit_with(&new_job("a"), &Default::default(), &flight("k"))
            .unwrap()
            .record
            .job
            .job_id;
        let t = {
            let (runner, a) = (runner.clone(), a.clone());
            std::thread::spawn(move || runner.run(&a).unwrap())
        };
        rx.recv_timeout(Duration::from_secs(5)).unwrap();

        let b = store
            .submit_with(&new_job("b"), &Default::default(), &flight("k"))
            .unwrap();
        assert_eq!(b.superseded, vec![a.clone()]);
        // The predecessor is cancelled in the database at once, before its handler has stopped.
        let now = store.get(&a).unwrap();
        assert_eq!(now.status, CANCELLED);
        assert_eq!(now.error.unwrap()["code"], SUPERSEDED);

        let out = t.join().unwrap();
        assert!(
            matches!(out, RunOutcome::Finished(j) if j.status == CANCELLED && j.result.is_none())
        );
        assert_eq!(
            store.get(&a).unwrap().result,
            None,
            "the stale result was discarded"
        );
        assert!(!store.get(&b.record.job.job_id).unwrap().is_terminal());
    }

    #[test]
    fn keys_are_independent_and_terminal_jobs_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let a = store
            .submit_with(&new_job("a"), &Default::default(), &flight("x"))
            .unwrap()
            .record
            .job
            .job_id;
        let other = store
            .submit_with(&new_job("o"), &Default::default(), &flight("y"))
            .unwrap();
        assert!(other.superseded.is_empty());
        let plain = store.submit(&new_job("p")).unwrap().0;
        store.complete(&a, &json!({"done": true})).unwrap();
        let b = store
            .submit_with(&new_job("b"), &Default::default(), &flight("x"))
            .unwrap();
        assert!(b.superseded.is_empty(), "a finished job is not superseded");
        assert_eq!(store.get(&a).unwrap().status, COMPLETE);
        assert!(!store.get(&other.record.job.job_id).unwrap().is_terminal());
        assert!(!store.get(&plain.job_id).unwrap().is_terminal());
    }

    #[test]
    fn deduplicated_submit_supersedes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path());
        let mut n = new_job("a");
        n.request_id = Some("req-1".into());
        let first = store
            .submit_with(&n, &Default::default(), &flight("k"))
            .unwrap();
        let again = store
            .submit_with(&n, &Default::default(), &flight("k"))
            .unwrap();
        assert!(again.deduplicated && again.superseded.is_empty());
        assert_eq!(again.record.job.job_id, first.record.job.job_id);
        assert!(!store.get(&first.record.job.job_id).unwrap().is_terminal());
    }
}

/// 0.2.1 additions to the store: an explicit event status and attempt, an optional `retryable`
/// in stored errors, and an error stored before the option is stripped on read. Databases live in
/// a temporary directory.
#[cfg(all(test, feature = "store"))]
mod restored_v021_store_tests {
    use crate::{JobError, JobStore, NewJob, StatusModel, StoreConfig};
    use serde_json::json;

    fn two_status() -> StatusModel {
        StatusModel::new("submitted", ["submitted", "running"])
            .allow("submitted", "running")
            .allow("running", "submitted")
    }

    fn new_job() -> NewJob {
        NewJob {
            request_id: None,
            kind: "k".into(),
            request: json!({}),
        }
    }

    #[test]
    fn add_event_with_records_explicit_status_and_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open_configured(
            dir.path().join("j.db"),
            StoreConfig::new().statuses(two_status()),
        )
        .unwrap();
        let (job, _) = store.submit(&new_job()).unwrap();
        let id = job.job_id;
        // Default: from the row (status `submitted`, attempts 0).
        let d = store.add_event(&id, "downloading", None, None).unwrap();
        assert_eq!((d.status.as_str(), d.attempt), ("submitted", 0));
        // Explicit status and attempt.
        let e = store
            .add_event_with(
                &id,
                Some("running"),
                "downloading",
                Some(7),
                Some(0.5),
                Some("m"),
            )
            .unwrap();
        assert_eq!(
            (e.status.as_str(), e.attempt, e.progress),
            ("running", 7, Some(0.5))
        );
        // Partial: status only keeps the row attempt; attempt only keeps the row status.
        let s = store
            .add_event_with(&id, Some("running"), "x", None, None, None)
            .unwrap();
        assert_eq!((s.status.as_str(), s.attempt), ("running", 0));
        let a = store
            .add_event_with(&id, None, "x", Some(3), None, None)
            .unwrap();
        assert_eq!((a.status.as_str(), a.attempt), ("submitted", 3));
        // Stored as given.
        let evs = store.events_after(&id, 0).unwrap();
        assert_eq!(evs[1].status, "running");
        assert_eq!(evs[1].attempt, 7);
        // Unknown status and unknown job are refused.
        assert_eq!(
            store
                .add_event_with(&id, Some("bogus"), "x", None, None, None)
                .unwrap_err()
                .code,
            "bad_input"
        );
        assert_eq!(
            store
                .add_event_with("nope", None, "x", None, None, None)
                .unwrap_err()
                .code,
            "job_not_found"
        );
    }

    #[test]
    fn retryable_is_optional_in_stored_errors() {
        let err = JobError::retryable("rate", "slow down");
        assert_eq!(err.to_json()["retryable"], true);
        assert!(err.to_json_with(false).get("retryable").is_none());

        for (include, cfg) in [
            (true, StoreConfig::new()),
            (true, StoreConfig::new().include_retryable(true)),
            (false, StoreConfig::new().include_retryable(false)),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let store = JobStore::open_configured(dir.path().join("j.db"), cfg).unwrap();
            let (a, _) = store.submit(&new_job()).unwrap();
            store.record_error(&a.job_id, &err).unwrap();
            let e = store.get(&a.job_id).unwrap().error.unwrap();
            assert_eq!(e.get("retryable").is_some(), include, "recorded: {e}");
            assert_eq!(e["code"], "rate");
            store.fail(&a.job_id, &err).unwrap();
            let e = store.get(&a.job_id).unwrap().error.unwrap();
            assert_eq!(e.get("retryable").is_some(), include, "failed: {e}");
            assert_eq!(e["message"], "slow down");
            let v = store.get(&a.job_id).unwrap().to_value();
            assert_eq!(v["error"].get("retryable").is_some(), include);
        }
    }

    #[test]
    fn retryable_is_stripped_from_errors_stored_before_the_option() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("j.db");
        let id = {
            let store = JobStore::open(&db).unwrap();
            let (a, _) = store.submit(&new_job()).unwrap();
            store
                .fail(&a.job_id, &JobError::new("boom", "bad"))
                .unwrap();
            assert_eq!(
                store.get(&a.job_id).unwrap().error.unwrap()["retryable"],
                false
            );
            a.job_id
        };
        let store =
            JobStore::open_configured(&db, StoreConfig::new().include_retryable(false)).unwrap();
        let e = store.get(&id).unwrap().error.unwrap();
        assert_eq!(e, json!({"code": "boom", "message": "bad"}));
    }
}

/// Progress events may be written with relaxed durability and coalesced; transitions never are.
/// Databases live in a temporary directory.
#[cfg(all(test, feature = "store"))]
mod restored_progress_policy_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use crate::{
        Job, JobControl, JobHandler, JobLocks, JobResult, JobStore, NewJob, ProgressPolicy, Runner,
        StoreConfig,
    };
    use serde_json::{json, Value};

    fn new_job() -> NewJob {
        NewJob {
            request_id: None,
            kind: "scan".into(),
            request: json!({}),
        }
    }

    fn open(dir: &std::path::Path, policy: ProgressPolicy) -> JobStore {
        JobStore::open_configured(dir.join("j.db"), StoreConfig::new().progress_policy(policy))
            .unwrap()
    }

    fn synchronous(store: &JobStore) -> i64 {
        store
            .read(|c| Ok(c.query_row("PRAGMA synchronous", [], |r| r.get(0))?))
            .unwrap()
    }

    fn started(store: &JobStore) -> (String, i64) {
        let id = store.submit(&new_job()).unwrap().0.job_id;
        let (_, gen) = store.begin_run_fenced(&id, true).unwrap().unwrap();
        (id, gen)
    }

    const FULL: i64 = 2;

    #[test]
    fn default_policy_writes_every_progress_event_fully_durable() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), ProgressPolicy::default());
        let (id, gen) = started(&store);
        for i in 0..10 {
            let ev = store
                .progress_fenced(&id, gen, "work", Some(i as f64 / 10.0), None)
                .unwrap();
            assert!(ev.is_some());
        }
        assert_eq!(store.events_after(&id, 0).unwrap().len(), 10);
        let stats = store.progress_stats();
        assert_eq!((stats.relaxed_writes, stats.coalesced), (0, 0));
        assert_eq!(synchronous(&store), FULL);
    }

    #[test]
    fn coalescing_keeps_the_latest_progress_per_interval_and_flushes_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(
            dir.path(),
            ProgressPolicy::default().coalesce(Duration::from_secs(60)),
        );
        let (id, gen) = started(&store);
        for i in 0..100 {
            store
                .progress_fenced(&id, gen, "work", Some(i as f64 / 100.0), None)
                .unwrap();
        }
        let evs = store.events_after(&id, 0).unwrap();
        assert_eq!(
            evs.len(),
            1,
            "only the first tick is written inside the interval"
        );
        assert_eq!(evs[0].progress, Some(0.0));
        assert_eq!(store.progress_stats().coalesced, 99);

        store.flush_progress(&id).unwrap();
        let evs = store.events_after(&id, 0).unwrap();
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[1].progress, Some(0.99), "the latest tick wins");
    }

    #[test]
    fn a_transition_flushes_pending_progress_before_it_commits() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(
            dir.path(),
            ProgressPolicy::default().coalesce(Duration::from_secs(60)),
        );
        let (id, gen) = started(&store);
        for i in 0..5 {
            store
                .progress_fenced(&id, gen, "work", Some(i as f64 / 10.0), None)
                .unwrap();
        }
        store.complete_fenced(&id, gen, &json!({})).unwrap();
        let evs = store.events_after(&id, 0).unwrap();
        assert_eq!(evs.last().unwrap().progress, Some(0.4));
        assert_eq!(
            evs.last().unwrap().status,
            "running",
            "flushed before the status change"
        );
    }

    #[test]
    fn due_progress_is_visible_to_a_polling_reader() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(
            dir.path(),
            ProgressPolicy::default().coalesce(Duration::from_millis(50)),
        );
        let (id, gen) = started(&store);
        store
            .progress_fenced(&id, gen, "work", Some(0.1), None)
            .unwrap();
        store
            .progress_fenced(&id, gen, "work", Some(0.2), None)
            .unwrap();
        assert_eq!(store.events_after(&id, 0).unwrap().len(), 1);
        std::thread::sleep(Duration::from_millis(120));
        let evs = store.events_after(&id, 0).unwrap();
        assert_eq!(evs.last().unwrap().progress, Some(0.2));
    }

    #[test]
    fn events_without_a_fraction_are_not_coalesced() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(
            dir.path(),
            ProgressPolicy::default().coalesce(Duration::from_secs(60)),
        );
        let (id, gen) = started(&store);
        for i in 0..5 {
            store
                .progress_fenced(&id, gen, "stage", None, Some(&format!("m{i}")))
                .unwrap();
        }
        assert_eq!(store.events_after(&id, 0).unwrap().len(), 5);
    }

    #[test]
    fn pending_progress_of_a_superseded_attempt_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(
            dir.path(),
            ProgressPolicy::default().coalesce(Duration::from_secs(60)),
        );
        let (id, gen) = started(&store);
        store
            .progress_fenced(&id, gen, "work", Some(0.1), None)
            .unwrap();
        store
            .progress_fenced(&id, gen, "work", Some(0.9), None)
            .unwrap();
        store.fence(&id, gen).unwrap();
        store.flush_progress(&id).unwrap();
        assert_eq!(
            store.events_after(&id, 0).unwrap().len(),
            1,
            "stale tick never lands"
        );
    }

    #[test]
    fn relaxed_durability_applies_to_progress_only_and_restores_full() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(
            dir.path(),
            ProgressPolicy::default().relaxed_durability(true),
        );
        let (id, gen) = started(&store);
        for i in 0..4 {
            store
                .progress_fenced(&id, gen, "work", Some(i as f64 / 4.0), None)
                .unwrap();
        }
        assert_eq!(store.events_after(&id, 0).unwrap().len(), 4);
        assert_eq!(store.progress_stats().relaxed_writes, 4);
        assert_eq!(
            synchronous(&store),
            FULL,
            "the connection is back to full durability"
        );
        let before = store.progress_stats().relaxed_writes;
        store.complete_fenced(&id, gen, &json!({})).unwrap();
        store.add_event(&id, "marker", None, None).unwrap();
        assert_eq!(
            store.progress_stats().relaxed_writes,
            before,
            "transitions and plain events are never relaxed"
        );
    }

    struct Ticker(AtomicUsize);

    impl JobHandler for Ticker {
        fn run(&self, _job: &Job, ctl: &JobControl) -> JobResult<Value> {
            for i in 0..50 {
                ctl.progress("work", Some(i as f64 / 50.0), None);
                self.0.fetch_add(1, Ordering::SeqCst);
            }
            Ok(json!({"ok": true}))
        }
    }

    #[test]
    fn runner_lifecycle_events_stay_durable_under_coalescing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(open(
            dir.path(),
            ProgressPolicy::default()
                .coalesce(Duration::from_secs(60))
                .relaxed_durability(true),
        ));
        let runner = Runner::new(
            store.clone(),
            JobLocks::new(dir.path().join("locks")),
            Arc::new(Ticker(AtomicUsize::new(0))),
        );
        let id = store.submit(&new_job()).unwrap().0.job_id;
        runner.run(&id).unwrap();
        let stages: Vec<String> = store
            .events_after(&id, 0)
            .unwrap()
            .into_iter()
            .map(|e| e.stage)
            .collect();
        assert_eq!(stages.first().map(String::as_str), Some("started"));
        assert_eq!(stages.last().map(String::as_str), Some("complete"));
        let work = stages.iter().filter(|s| *s == "work").count();
        assert!(
            (1..=3).contains(&work),
            "coalesced to the first and latest tick, got {work}"
        );
        assert_eq!(synchronous(&store), FULL);
    }
}

#[cfg(all(test, feature = "store"))]
mod ack_race_tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use crate::rusqlite::Connection;
    use crate::{JobStore, NewJob, StoreConfig};
    use serde_json::json;

    /// The first consumer's ack lands after the second call has read the row as unacknowledged and
    /// before it writes: `ack` asks the store's clock for `acked_at` exactly there.
    #[test]
    fn a_concurrent_ack_does_not_overwrite_the_winner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jobs.db");
        let armed = Arc::new(AtomicBool::new(false));
        let clock = {
            let (armed, path) = (armed.clone(), path.clone());
            move || {
                if armed.swap(false, Ordering::SeqCst) {
                    let first = Connection::open(&path).unwrap();
                    let won = first
                        .execute(
                            "UPDATE jobs SET acked_by='first', acked_at='first-time' \
                             WHERE acked_by IS NULL",
                            [],
                        )
                        .unwrap();
                    assert_eq!(won, 1);
                }
                "2026-01-01T00:00:00Z".to_string()
            }
        };
        let store = JobStore::open_configured(&path, StoreConfig::default().clock(clock)).unwrap();
        let new = NewJob {
            request_id: None,
            kind: "scan".into(),
            request: json!({}),
        };
        let id = store.submit(&new).unwrap().0.job_id;
        store.complete(&id, &json!({})).unwrap();

        armed.store(true, Ordering::SeqCst);
        let loser = store.ack(&id, "second").unwrap();

        assert!(!armed.load(Ordering::SeqCst), "the first ack never ran");
        assert_eq!(loser.acked_by.as_deref(), Some("first"));
        assert_eq!(loser.acked_at.as_deref(), Some("first-time"));
    }
}
