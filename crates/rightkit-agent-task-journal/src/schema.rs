//! The journal's storage shape: the job store's configuration, the task status vocabulary on top
//! of it, the transactional hook that enforces the C0 transition table and writes the event
//! outbox, and the small metadata table (schema version, owner epoch, admission, publish cursor).
//!
//! Status mapping. The job store fixes its terminal names to `complete`, `failed` and
//! `cancelled`; the C0 names are `succeeded`, `failed` and `cancelled`. `complete` is stored and read
//! back as `succeeded`; every other status is stored under its C0 name (`waiting-user`,
//! `cancel-requested`, ...). The store's own model only knows "non-terminal to non-terminal pairs
//! allowed, anything to terminal allowed"; the hook below applies `rightkit_agent_task_contract::transition` to
//! every status change inside the same SQLite transaction, so a move the C0 table forbids rolls
//! back and nothing is written.

use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rightkit_agent_task_contract::{
    effect_key, is_legal_effect_transition, is_legal_transition, thread_id_for, transition, Claim,
    ClaimBasis, Effect, EffectState, Message, MessageAuthor, PersonScope, TaskLinks, TaskStatus,
    Thread,
};
use rightkit_db::{
    checkpoint_truncate, migrate, migration_version, open_read_only, rollback_to_with_storage,
    stored_version_is_newer, DbError, MigrateOptions, Migration, VersionStorage,
};
use rightkit_job_queue::rusqlite::types::Type;
use rightkit_job_queue::rusqlite::{
    params, Connection, Error as SqlError, ErrorCode, OptionalExtension, Row,
};
use rightkit_job_queue::{
    ExtColumn, JobError, JobRecord, JobResult, StatusModel, StoreConfig, StoreHook,
};
use serde_json::{json, Value};

use crate::host::JournalHost;
use crate::link::{self, PendingLink};

/// Version of the journal's tables and of the meaning of their columns. Recorded in
/// `pulse_journal_meta` at first open. A binary that finds a larger number refuses to open the
/// journal (`journal_schema_newer`) instead of reading state it cannot interpret.
pub const JOURNAL_SCHEMA_VERSION: u32 = 3;

pub const META_SCHEMA: &str = "schema_version";
pub const META_EPOCH: &str = "epoch";
pub const META_ADMISSION: &str = "admission";
pub const META_PUBLISHED: &str = "published_seq";
const META_STOP: &str = "automation_stop";
/// Last change number given to a record in `pulse_records` (see [`next_change_seq`]).
pub const META_RECORD_SEQ: &str = "record_seq";

const NON_TERMINAL: [TaskStatus; 7] = [
    TaskStatus::Accepted,
    TaskStatus::Leased,
    TaskStatus::Running,
    TaskStatus::WaitingUser,
    TaskStatus::WaitingDevice,
    TaskStatus::CancelRequested,
    TaskStatus::Uncertain,
];

/// The name a status is stored under in `jobs.status`.
pub fn store_name(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Accepted => "accepted",
        TaskStatus::Leased => "leased",
        TaskStatus::Running => "running",
        TaskStatus::WaitingUser => "waiting-user",
        TaskStatus::WaitingDevice => "waiting-device",
        TaskStatus::CancelRequested => "cancel-requested",
        TaskStatus::Uncertain => "uncertain",
        TaskStatus::Succeeded => "complete",
        TaskStatus::Failed => "failed",
        TaskStatus::Cancelled => "cancelled",
    }
}

/// The C0 name of a status, as the commands and events show it.
pub fn pulse_name(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Succeeded => "succeeded",
        other => store_name(other),
    }
}

/// Reads a stored `jobs.status` back as a C0 status. `None` for a name this version does not
/// know (written by a newer binary).
pub fn parse_status(stored: &str) -> Option<TaskStatus> {
    Some(match stored {
        "accepted" => TaskStatus::Accepted,
        "leased" => TaskStatus::Leased,
        "running" => TaskStatus::Running,
        "waiting-user" => TaskStatus::WaitingUser,
        "waiting-device" => TaskStatus::WaitingDevice,
        "cancel-requested" => TaskStatus::CancelRequested,
        "uncertain" => TaskStatus::Uncertain,
        "complete" => TaskStatus::Succeeded,
        "failed" => TaskStatus::Failed,
        "cancelled" => TaskStatus::Cancelled,
        _ => return None,
    })
}

/// The event topic a status change publishes: `task.<status>`.
pub fn topic_for(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Accepted => "task.accepted",
        TaskStatus::Leased => "task.leased",
        TaskStatus::Running => "task.running",
        TaskStatus::WaitingUser => "task.waiting-user",
        TaskStatus::WaitingDevice => "task.waiting-device",
        TaskStatus::CancelRequested => "task.cancel-requested",
        TaskStatus::Succeeded => "task.succeeded",
        TaskStatus::Failed => "task.failed",
        TaskStatus::Cancelled => "task.cancelled",
        TaskStatus::Uncertain => "task.uncertain",
    }
}

/// The store's vocabulary: the seven non-terminal C0 statuses and exactly the non-terminal moves
/// the C0 table allows (built from `is_legal_transition`, so the two cannot drift).
fn status_model() -> StatusModel {
    let mut model = StatusModel::new(
        store_name(TaskStatus::Accepted),
        NON_TERMINAL.iter().map(|s| store_name(*s)),
    );
    for from in NON_TERMINAL {
        for to in NON_TERMINAL {
            if from != to && is_legal_transition(from, to) {
                model = model.allow(store_name(from), store_name(to));
            }
        }
    }
    model
}

const APP_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS pulse_journal_meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS pulse_task_events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id TEXT NOT NULL,
  topic TEXT NOT NULL,
  at_ms INTEGER NOT NULL,
  status TEXT NOT NULL,
  owner_epoch INTEGER NOT NULL,
  attempt INTEGER NOT NULL,
  detail TEXT
);
CREATE INDEX IF NOT EXISTS pulse_task_events_task ON pulse_task_events(task_id, seq);
CREATE INDEX IF NOT EXISTS pulse_task_utterance ON jobs(utterance_id, utterance_generation);
";

/// The device-link request replay memory (`link.rs`), part of the one schema.
pub(crate) const LINK_REQUESTS_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS pulse_link_requests (
  request_id TEXT PRIMARY KEY,
  device_id TEXT NOT NULL,
  pairing_id TEXT NOT NULL,
  body_sha256 TEXT NOT NULL,
  issued_at_ms INTEGER NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  outcome TEXT NOT NULL,
  task_id TEXT,
  reason TEXT,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS pulse_link_requests_expiry ON pulse_link_requests(expires_at_ms);
";

/// The job store's configuration for the journal. `pending` is the link request the
/// acceptance in progress belongs to (see `link`); the hook writes its row in the
/// acceptance transaction. `host` names the route of a kind for its events.
pub(crate) fn store_config(pending: PendingLink, host: Arc<dyn JournalHost>) -> StoreConfig {
    StoreConfig::new()
        .statuses(status_model())
        // Fencing epoch of the engine process that holds the task's lease.
        .column(ExtColumn::integer("owner_epoch").not_null().default(0))
        .column(ExtColumn::text("utterance_id"))
        .column(ExtColumn::integer("utterance_generation"))
        .column(ExtColumn::text("device_id"))
        .column(ExtColumn::integer("deadline_ms"))
        // Reason for the latest transition. Every transition the journal writes sets it (to
        // null when there is none), so the hook never reads a stale value.
        .column(ExtColumn::text("note"))
        // The journal's own version is `pulse_journal_meta`; the pragma is left alone so an
        // older binary cannot write a smaller number over a newer journal's.
        .user_version(None)
        .hook(Arc::new(JournalHook { pending, host }))
        .app_schema(format!("{APP_SCHEMA}{LINK_REQUESTS_SCHEMA}"))
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

// ---- metadata -----------------------------------------------------------------------------

/// The persisted stop of all automation. `generation` rises by one with every stop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutomationStop {
    pub stopped: bool,
    pub generation: u64,
}

impl AutomationStop {
    /// The reply form: `{stopped, generation}`.
    pub fn to_json(self) -> Value {
        json!({ "stopped": self.stopped, "generation": self.generation })
    }
}

/// The stop record as it stands. An unreadable record is an error, never "running".
pub fn automation_stop(conn: &Connection) -> JobResult<AutomationStop> {
    let Some(text) = meta_get(conn, META_STOP)? else {
        return Ok(AutomationStop::default());
    };
    let unreadable = || invalid("stop_record_invalid", "the stop record is unreadable");
    let (state, generation) = text.split_once(':').ok_or_else(unreadable)?;
    Ok(AutomationStop {
        stopped: match state {
            "stopped" => true,
            "running" => false,
            _ => return Err(unreadable()),
        },
        generation: generation.parse().map_err(|_| unreadable())?,
    })
}

pub(crate) fn write_automation_stop(conn: &Connection, stopped: bool) -> JobResult<AutomationStop> {
    let mut next = automation_stop(conn)?;
    if stopped {
        next.generation += 1;
    }
    next.stopped = stopped;
    let state = if stopped { "stopped" } else { "running" };
    meta_set(conn, META_STOP, &format!("{state}:{}", next.generation))?;
    Ok(next)
}

pub(crate) fn meta_get(conn: &Connection, key: &str) -> JobResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM pulse_journal_meta WHERE key=?1",
            [key],
            |r| r.get::<_, String>(0),
        )
        .optional()?)
}

pub(crate) fn meta_set(conn: &Connection, key: &str, value: &str) -> JobResult<()> {
    conn.execute(
        "INSERT INTO pulse_journal_meta (key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// The journal's schema version, recorded by RightKit's migration owner (`rightkit-db`) with the
/// version kept in `pulse_journal_meta` under `schema_version`. The tables are `APP_SCHEMA` (with
/// `LINK_REQUESTS_SCHEMA`), which the store creates at every open (`IF NOT EXISTS`), so neither
/// step runs anything. Version 3 (the record, mandate reservation and tool-pick tables) is the first
/// step that runs SQL, and the only one with a `down`. The number was 2 because journals made before the 2026-10-23 port
/// (2f6ac1b0) recorded 2 for these same tables; that port wrote 1, and every engine since refused
/// those journals as newer (`journal_schema_newer` on the Mac, the Dell and the box, #500).
const MIGRATIONS: &[Migration] = &[
    Migration::code(1, "journal_v1", |_| Ok(())),
    Migration::code(2, "journal_v2_link_requests", |_| Ok(())),
    // Additive: three new tables and one metadata key; no existing table or column is touched, so
    // version 3 data never changes how a version 2 row reads. The `down` drops exactly those.
    Migration::sql(3, "journal_v3_records", RECORDS_UP).with_down(RECORDS_DOWN),
];

const _: () = assert!(MIGRATIONS[MIGRATIONS.len() - 1].version == JOURNAL_SCHEMA_VERSION as i64);

fn version_storage() -> VersionStorage {
    VersionStorage::Table {
        table: "pulse_journal_meta".into(),
        key: META_SCHEMA.into(),
    }
}

fn schema_error(error: DbError) -> JobError {
    match error {
        DbError::NewerDatabase { current, max } => JobError::new(
            "journal_schema_newer",
            format!("the journal is schema {current}; this engine reads schema {max}"),
        ),
        DbError::InvalidMigrations(why) => JobError::new(
            "journal_schema_unreadable",
            format!("journal schema version is unreadable: {why}"),
        ),
        other => JobError::from(other),
    }
}

/// Refuses a journal written by a newer binary. Called BEFORE the store opens the file, because
/// the store creates and alters tables at open: a newer journal must not see any DDL from this
/// engine. Reads only. An existing file that cannot be opened here is an error (the store's open
/// is never reached with an unknown version).
pub(crate) fn refuse_newer(path: &Path) -> JobResult<()> {
    if !path.exists() {
        return Ok(());
    }
    // An existing file that cannot be opened to read its version is a failure, not a pass: the
    // store's open that follows would otherwise run DDL on a file whose version is unknown.
    let conn = open_read_only(path).map_err(schema_error)?;
    // The owner's read-only newer-version test (nothing is migrated or written); the version is
    // read again only to name it in the refusal.
    if stored_version_is_newer(&conn, &version_storage(), MIGRATIONS).map_err(schema_error)? {
        let stored = migration_version(&conn, &version_storage()).map_err(schema_error)?;
        return Err(schema_error(DbError::NewerDatabase {
            current: stored,
            max: MIGRATIONS.last().map_or(0, |m| m.version),
        }));
    }
    Ok(())
}

/// Raises the journal to the current version (the first open of a new journal runs every step),
/// one transaction per step. A newer version is refused again here, before any step.
pub(crate) fn migrate_journal(path: &Path, conn: &Connection) -> JobResult<()> {
    let options = MigrateOptions {
        version_storage: version_storage(),
        backup: false,
        optimize_after: false,
        ..MigrateOptions::default()
    };
    migrate(conn, Some(path), MIGRATIONS, &options)
        .map(|_| ())
        .map_err(schema_error)
}

/// The next owner epoch: one more than any epoch a previous engine process took. Committed
/// before the process leases anything, so a lease of an older epoch is provably from a process
/// that is no longer the owner.
pub(crate) fn bump_epoch(conn: &Connection) -> JobResult<u64> {
    let current: u64 = match meta_get(conn, META_EPOCH)? {
        Some(text) => text.parse().map_err(|_| {
            JobError::new(
                "journal_schema_unreadable",
                format!("owner epoch {text:?} is not a number"),
            )
        })?,
        None => 0,
    };
    let next = current + 1;
    meta_set(conn, META_EPOCH, &next.to_string())?;
    Ok(next)
}

/// Tables that say how the journal works and hold nothing a person wrote: versions, counters, the owner epoch and the switches.
/// `sqlite_sequence` is SQLite's own counter: event numbers must go on rising. The spent mandate budget must not reset.
const KEPT_BY_ERASE: [&str; 4] = [
    "pulse_journal_meta",
    rightkit_job_queue::OWNER_TABLE,
    "sqlite_sequence",
    "pulse_mandate_reservations",
];

/// Deletes every row but those of [`KEPT_BY_ERASE`], inside the caller's transaction. It goes by the tables the file has, so a table
/// added later is erased too, and so are SQLite's statistics, which hold samples of the indexed ids. A link request that could still
/// be delivered again keeps its row, or it would run a second time; the row holds ids only. No tombstone is written: sync must not
/// carry this to another computer as deletions.
pub(crate) fn erase_rows(conn: &Connection, link_margin_ms: u64) -> JobResult<()> {
    conn.execute_batch("PRAGMA defer_foreign_keys = ON")?;
    let tables = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for table in tables {
        if table == "pulse_link_requests" {
            link::prune(conn, now_ms(), link_margin_ms)?;
        } else if !KEPT_BY_ERASE.contains(&table.as_str()) {
            conn.execute(&format!("DELETE FROM \"{table}\""), [])?;
        }
    }
    Ok(())
}

/// Rewrites the file without the freed pages and empties the write-ahead log, so deleted rows cannot be read from the disk files.
pub(crate) fn shrink(conn: &Connection) -> JobResult<()> {
    conn.execute_batch("VACUUM")?;
    let status = checkpoint_truncate(conn).map_err(schema_error)?;
    if status.busy != 0 {
        return Err(JobError::new(
            "journal_busy",
            "the journal is being read; the erased rows are not off the disk yet",
        ));
    }
    Ok(())
}

// ---- events -------------------------------------------------------------------------------

/// Appends one lifecycle event row on `conn` (inside the caller's transaction). `detail` holds
/// codes and counts only: never task content, file names or messages.
pub(crate) fn insert_event(
    conn: &Connection,
    task_id: &str,
    topic: &str,
    status: &str,
    owner_epoch: i64,
    attempt: i64,
    detail: &Value,
) -> JobResult<()> {
    conn.execute(
        "INSERT INTO pulse_task_events (task_id, topic, at_ms, status, owner_epoch, attempt, detail) \
         VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![
            task_id,
            topic,
            now_ms(),
            status,
            owner_epoch,
            attempt,
            detail.to_string()
        ],
    )?;
    Ok(())
}

/// Adds `route` to an event's `detail` for a kind that has one (`agent.request`). Content-free.
pub(crate) fn add_route(host: &dyn JournalHost, detail: &mut Value, kind: &str) {
    if let (Some(route), Value::Object(map)) = (host.kind(kind).and_then(|k| k.route), detail) {
        map.insert("route".into(), json!(route));
    }
}

/// Adds `origin_kind` to an event's `detail`: the kind of principal that submitted the task
/// (`owner`, `local-client`, `paired-device`, ...), read from the stored envelope. A word from a
/// closed vocabulary, never a subject id or content. A notch shows an answer only for its own
/// owner's requests, so it keys on this.
pub(crate) fn add_origin_kind(detail: &mut Value, request: &Value) {
    if let (Some(kind), Value::Object(map)) = (
        request
            .pointer("/envelope/origin/kind")
            .and_then(Value::as_str),
        detail,
    ) {
        map.insert("origin_kind".into(), json!(kind));
    }
}

pub(crate) fn ext_i64(record: &JobRecord, name: &str) -> i64 {
    record.ext.get(name).and_then(Value::as_i64).unwrap_or(0)
}

/// Runs in the same SQLite transaction as every journal write.
struct JournalHook {
    pending: PendingLink,
    host: Arc<dyn JournalHost>,
}

impl StoreHook for JournalHook {
    /// ACCEPTANCE: the task row and its `task.accepted` event commit together.
    fn on_create(&self, conn: &Connection, job: &JobRecord) -> JobResult<()> {
        let mut detail = json!({
            "kind": job.job.kind,
            "target_device": job.ext.get("device_id").cloned().unwrap_or(Value::Null),
        });
        add_route(self.host.as_ref(), &mut detail, &job.job.kind);
        add_origin_kind(&mut detail, &job.job.request);
        insert_event(
            conn,
            &job.job.job_id,
            topic_for(TaskStatus::Accepted),
            store_name(TaskStatus::Accepted),
            0,
            0,
            &detail,
        )?;
        // A device-link request's replay row commits with the task, or neither does. The unique
        // key makes a second concurrent delivery fail here, which rolls its task back.
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(entry) = pending {
            link::insert_accepted(conn, &entry, &job.job.job_id)?;
        }
        Ok(())
    }

    fn on_transition(
        &self,
        conn: &Connection,
        before: &JobRecord,
        after: &JobRecord,
    ) -> JobResult<()> {
        let unknown = |name: &str| {
            JobError::new(
                "illegal_transition",
                format!("unknown task status {name:?} on {}", after.job.job_id),
            )
        };
        let from = parse_status(&before.job.status).ok_or_else(|| unknown(&before.job.status))?;
        let to = parse_status(&after.job.status).ok_or_else(|| unknown(&after.job.status))?;
        transition(from, to).map_err(|e| JobError::new("illegal_transition", e.to_string()))?;
        let mut detail = json!({
            "kind": after.job.kind,
            "from": pulse_name(from),
            "note": after.ext.get("note").cloned().unwrap_or(Value::Null),
            "error": after.job.error.as_ref().and_then(|e| e.get("code")).cloned().unwrap_or(Value::Null),
        });
        add_route(self.host.as_ref(), &mut detail, &after.job.kind);
        add_origin_kind(&mut detail, &after.job.request);
        insert_event(
            conn,
            &after.job.job_id,
            topic_for(to),
            store_name(to),
            ext_i64(after, "owner_epoch"),
            after.job.attempts,
            &detail,
        )
    }
}

// ---- records (schema 3) ---------------------------------------------------------------------
//
// One table, `pulse_records`, holds every record the circle shares: thread, message, task links,
// claim, effect and the collections the contract crate has no dedicated type for yet. Each row has a
// version that only rises, a change number from this journal's own counter (the order a sync round
// reads in), and a tombstone flag. A tombstone erases the body and wins over every live version, in
// both directions: a delete is never undone by a late copy, and writing to a deleted id is refused.
//
// Two further tables are local to the computer and never shared: `pulse_mandate_reservations` (a
// mandate's budget is spent in its executor computer's journal only) and `pulse_tool_picks` (the
// request text and the tool chosen; no recording leaves the machine).
//
// Every function takes the caller's connection and runs inside the caller's transaction (the job
// store's `write`), so a message and its task, or a task and its first claim, commit together.
// A function that writes more than one row wraps them in a savepoint, so a failed second write
// rolls the first back even if the caller keeps its transaction. Nothing here starts a run:
// applying a replicated record only stores it.

/// The collections a record may belong to; the ones the circle replicates. Credentials, tokens and
/// vault contents are never a collection.
pub const COLLECTION_THREAD: &str = "thread";
pub const COLLECTION_MESSAGE: &str = "message";
/// Holds [`TaskLinks`]; the task row itself stays in the job store.
pub const COLLECTION_TASK: &str = "task";
pub const COLLECTION_CLAIM: &str = "claim";
pub const COLLECTION_HUMAN_REQUEST: &str = "human-request";
pub const COLLECTION_APPROVAL: &str = "approval";
pub const COLLECTION_MANDATE: &str = "mandate";
pub const COLLECTION_EFFECT: &str = "effect";
pub const COLLECTION_SCHEDULE: &str = "schedule";
pub const COLLECTION_INSTRUCTION: &str = "instruction";
pub const COLLECTION_DEVICE: &str = "device";
pub const COLLECTION_GRANT: &str = "grant";

/// Every replicated collection (R5 C-01).
pub const SYNC_COLLECTIONS: [&str; 12] = [
    COLLECTION_THREAD,
    COLLECTION_MESSAGE,
    COLLECTION_TASK,
    COLLECTION_CLAIM,
    COLLECTION_HUMAN_REQUEST,
    COLLECTION_APPROVAL,
    COLLECTION_MANDATE,
    COLLECTION_EFFECT,
    COLLECTION_SCHEDULE,
    COLLECTION_INSTRUCTION,
    COLLECTION_DEVICE,
    COLLECTION_GRANT,
];

/// Longest record id, in bytes.
pub const MAX_RECORD_ID_BYTES: usize = 256;
/// Largest record body, in bytes of JSON.
pub const MAX_RECORD_BODY_BYTES: usize = 1_048_576;

const RECORDS_UP: &str = "
CREATE TABLE IF NOT EXISTS pulse_records (
  collection TEXT NOT NULL,
  record_id TEXT NOT NULL,
  version INTEGER NOT NULL CHECK (version >= 1),
  change_seq INTEGER NOT NULL,
  tombstone INTEGER NOT NULL DEFAULT 0 CHECK (tombstone IN (0, 1)),
  record_schema INTEGER NOT NULL,
  body TEXT,
  parent_id TEXT,
  ordinal INTEGER,
  origin_device TEXT,
  created_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL,
  deleted_at_ms INTEGER,
  PRIMARY KEY (collection, record_id),
  CHECK ((tombstone = 1 AND body IS NULL) OR (tombstone = 0 AND body IS NOT NULL))
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS pulse_records_changes ON pulse_records(collection, change_seq);
CREATE INDEX IF NOT EXISTS pulse_records_parent ON pulse_records(collection, parent_id)
  WHERE parent_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS pulse_records_message_order ON pulse_records(parent_id, ordinal)
  WHERE collection = 'message' AND ordinal IS NOT NULL;
CREATE TABLE IF NOT EXISTS pulse_mandate_reservations (
  effect_key TEXT PRIMARY KEY,
  mandate_id TEXT NOT NULL,
  executor_device_id TEXT NOT NULL,
  task_id TEXT NOT NULL,
  currency TEXT NOT NULL,
  reserved_minor INTEGER NOT NULL CHECK (reserved_minor > 0),
  settled_minor INTEGER CHECK (settled_minor IS NULL OR settled_minor >= 0),
  state TEXT NOT NULL CHECK (state IN ('reserved', 'settled', 'released')),
  created_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS pulse_mandate_reservations_mandate
  ON pulse_mandate_reservations(mandate_id, state);
CREATE TABLE IF NOT EXISTS pulse_tool_picks (
  task_id TEXT PRIMARY KEY,
  request TEXT NOT NULL,
  offered_tools TEXT NOT NULL,
  tool_used TEXT,
  outcome TEXT NOT NULL CHECK (outcome IN ('succeeded', 'failed', 'cancelled')),
  recorded_at_ms INTEGER NOT NULL,
  exported_at_ms INTEGER
);
";

const RECORDS_DOWN: &str = "
DROP TABLE IF EXISTS pulse_tool_picks;
DROP TABLE IF EXISTS pulse_mandate_reservations;
DROP INDEX IF EXISTS pulse_records_message_order;
DROP INDEX IF EXISTS pulse_records_parent;
DROP INDEX IF EXISTS pulse_records_changes;
DROP TABLE IF EXISTS pulse_records;
DELETE FROM pulse_journal_meta WHERE key = 'record_seq';
";

/// Reverts the journal to schema `target` (2 at the lowest: steps 1 and 2 have no `down`). Offline
/// only: the engine must not hold the journal open. It drops the three version 3 tables and the
/// change counter, so rows in them are lost; export first. After it, a binary that reads schema 2
/// opens the journal again (a version 3 journal is refused by one, `journal_schema_newer`).
pub fn rollback_journal(conn: &Connection, target: u32) -> JobResult<Vec<i64>> {
    rollback_to_with_storage(conn, MIGRATIONS, i64::from(target), &version_storage())
        .map_err(|e| JobError::new("journal_rollback_refused", e.to_string()))
}

fn invalid(code: &str, why: impl std::fmt::Display) -> JobError {
    JobError::new(code, why.to_string())
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn from_i64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

/// A constraint violation (a second message at an order number, say) is a refusal, not a fault.
fn conflict(error: SqlError) -> JobError {
    match error {
        SqlError::SqliteFailure(failure, _) if failure.code == ErrorCode::ConstraintViolation => {
            invalid(
                "record_conflict",
                "the record collides with one already stored",
            )
        }
        other => JobError::from(other),
    }
}

/// Runs `f` as one unit inside the caller's transaction: a failure undoes what `f` wrote.
fn atomically<T>(conn: &Connection, f: impl FnOnce() -> JobResult<T>) -> JobResult<T> {
    conn.execute_batch("SAVEPOINT pulse_records_op")?;
    match f() {
        Ok(value) => {
            conn.execute_batch("RELEASE pulse_records_op")?;
            Ok(value)
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK TO pulse_records_op; RELEASE pulse_records_op");
            Err(error)
        }
    }
}

fn check_collection(collection: &str) -> JobResult<()> {
    if SYNC_COLLECTIONS.contains(&collection) {
        Ok(())
    } else {
        Err(invalid(
            "record_collection_unknown",
            format!("{collection:?} is not a record collection"),
        ))
    }
}

fn check_record_id(record_id: &str) -> JobResult<()> {
    if record_id.trim().is_empty()
        || record_id.len() > MAX_RECORD_ID_BYTES
        || record_id.chars().any(char::is_control)
    {
        return Err(invalid(
            "record_id_invalid",
            "a record id is 1 to 256 bytes with no control character",
        ));
    }
    Ok(())
}

fn check_body(body: &Value) -> JobResult<String> {
    if !body.is_object() {
        return Err(invalid(
            "record_body_invalid",
            "a record body is a JSON object",
        ));
    }
    let text = body.to_string();
    if text.len() > MAX_RECORD_BODY_BYTES {
        return Err(invalid(
            "record_body_invalid",
            "the record body is too large",
        ));
    }
    Ok(text)
}

/// The next change number: one more than any this journal gave before. Rises with every write
/// (local or applied from a peer), so a peer that read up to number N asks for those after N.
pub fn next_change_seq(conn: &Connection) -> JobResult<u64> {
    let current: u64 = match meta_get(conn, META_RECORD_SEQ)? {
        Some(text) => text.parse().map_err(|_| {
            invalid(
                "journal_schema_unreadable",
                format!("record change counter {text:?} is not a number"),
            )
        })?,
        None => 0,
    };
    let next = current + 1;
    meta_set(conn, META_RECORD_SEQ, &next.to_string())?;
    Ok(next)
}

/// One stored record as the sync layer sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredRecord {
    pub collection: String,
    pub record_id: String,
    /// Rises by one with every change; a replicated copy keeps its origin's number.
    pub version: u64,
    /// This journal's own change number for the row (not replicated).
    pub change_seq: u64,
    pub tombstone: bool,
    /// The `schema_version` of the contract record in `body`; 0 for a tombstone nobody saw live.
    pub record_schema: u32,
    /// The contract record as JSON; `None` exactly when `tombstone`.
    pub body: Option<Value>,
    /// The record this one belongs to (the thread of a message, the task of a claim or effect).
    pub parent_id: Option<String>,
    /// Place within the parent (a message's order number).
    pub ordinal: Option<i64>,
    /// The computer that wrote the latest version.
    pub origin_device: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub deleted_at_ms: Option<i64>,
}

const RECORD_COLUMNS: &str =
    "collection, record_id, version, change_seq, tombstone, record_schema, \
     body, parent_id, ordinal, origin_device, created_at_ms, updated_at_ms, deleted_at_ms";

fn read_record(row: &Row<'_>) -> Result<StoredRecord, SqlError> {
    let body = match row.get::<_, Option<String>>(6)? {
        Some(text) => Some(
            serde_json::from_str::<Value>(&text)
                .map_err(|e| SqlError::FromSqlConversionFailure(6, Type::Text, Box::new(e)))?,
        ),
        None => None,
    };
    Ok(StoredRecord {
        collection: row.get(0)?,
        record_id: row.get(1)?,
        version: from_i64(row.get(2)?),
        change_seq: from_i64(row.get(3)?),
        tombstone: row.get::<_, i64>(4)? != 0,
        record_schema: u32::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
        body,
        parent_id: row.get(7)?,
        ordinal: row.get(8)?,
        origin_device: row.get(9)?,
        created_at_ms: row.get(10)?,
        updated_at_ms: row.get(11)?,
        deleted_at_ms: row.get(12)?,
    })
}

/// Where a record sits and who wrote it. `parent_id` and `ordinal` are fixed at the first write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecordPlace {
    pub parent_id: Option<String>,
    pub ordinal: Option<i64>,
    pub origin_device: Option<String>,
}

pub fn get_record(
    conn: &Connection,
    collection: &str,
    record_id: &str,
) -> JobResult<Option<StoredRecord>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {RECORD_COLUMNS} FROM pulse_records WHERE collection=?1 AND record_id=?2"
            ),
            params![collection, record_id],
            read_record,
        )
        .optional()?)
}

/// Writes a record's next version. A first write is version 1; a write whose body and place equal
/// the stored ones changes nothing (a retry is the same write). Refused for a deleted id
/// (`record_tombstoned`) and for a changed parent or ordinal (`record_place_changed`).
pub fn put_record(
    conn: &Connection,
    collection: &str,
    record_id: &str,
    record_schema: u32,
    body: &Value,
    place: &RecordPlace,
    now_ms: i64,
) -> JobResult<StoredRecord> {
    check_collection(collection)?;
    check_record_id(record_id)?;
    let text = check_body(body)?;
    let existing = get_record(conn, collection, record_id)?;
    match existing {
        Some(old) if old.tombstone => Err(invalid(
            "record_tombstoned",
            format!("{collection} {record_id} was deleted"),
        )),
        Some(old) => {
            if old.parent_id != place.parent_id || old.ordinal != place.ordinal {
                return Err(invalid(
                    "record_place_changed",
                    "a record keeps its parent and its place",
                ));
            }
            if old.body.as_ref() == Some(body) && old.record_schema == record_schema {
                return Ok(old);
            }
            let seq = next_change_seq(conn)?;
            conn.execute(
                "UPDATE pulse_records SET version=?3, change_seq=?4, record_schema=?5, body=?6, \
                 origin_device=?7, updated_at_ms=?8 WHERE collection=?1 AND record_id=?2",
                params![
                    collection,
                    record_id,
                    to_i64(old.version + 1),
                    to_i64(seq),
                    record_schema,
                    text,
                    place.origin_device,
                    now_ms
                ],
            )
            .map_err(conflict)?;
            reread(conn, collection, record_id)
        }
        None => {
            let seq = next_change_seq(conn)?;
            conn.execute(
                &format!(
                    "INSERT INTO pulse_records ({RECORD_COLUMNS}) \
                     VALUES (?1,?2,1,?3,0,?4,?5,?6,?7,?8,?9,?9,NULL)"
                ),
                params![
                    collection,
                    record_id,
                    to_i64(seq),
                    record_schema,
                    text,
                    place.parent_id,
                    place.ordinal,
                    place.origin_device,
                    now_ms
                ],
            )
            .map_err(conflict)?;
            reread(conn, collection, record_id)
        }
    }
}

fn reread(conn: &Connection, collection: &str, record_id: &str) -> JobResult<StoredRecord> {
    get_record(conn, collection, record_id)?.ok_or_else(|| {
        invalid(
            "record_missing",
            format!("{collection} {record_id} vanished inside its transaction"),
        )
    })
}

/// Deletes a record by tombstone: the body is erased, the version rises and nothing may write the
/// id again. A record never seen here gets a tombstone too, so a late live copy cannot appear.
/// Deleting a tombstone returns it unchanged.
pub fn tombstone_record(
    conn: &Connection,
    collection: &str,
    record_id: &str,
    origin_device: Option<&str>,
    now_ms: i64,
) -> JobResult<StoredRecord> {
    check_collection(collection)?;
    check_record_id(record_id)?;
    match get_record(conn, collection, record_id)? {
        Some(old) if old.tombstone => Ok(old),
        Some(old) => {
            let seq = next_change_seq(conn)?;
            conn.execute(
                "UPDATE pulse_records SET version=?3, change_seq=?4, tombstone=1, body=NULL, \
                 origin_device=?5, updated_at_ms=?6, deleted_at_ms=?6 \
                 WHERE collection=?1 AND record_id=?2",
                params![
                    collection,
                    record_id,
                    to_i64(old.version + 1),
                    to_i64(seq),
                    origin_device,
                    now_ms
                ],
            )?;
            reread(conn, collection, record_id)
        }
        None => {
            let seq = next_change_seq(conn)?;
            conn.execute(
                &format!(
                    "INSERT INTO pulse_records ({RECORD_COLUMNS}) \
                     VALUES (?1,?2,1,?3,1,0,NULL,NULL,NULL,?4,?5,?5,?5)"
                ),
                params![collection, record_id, to_i64(seq), origin_device, now_ms],
            )?;
            reread(conn, collection, record_id)
        }
    }
}

/// Records of `collection` changed after change number `after_seq`, oldest first, tombstones
/// included. This is what a peer's pull reads; who may read it is the mesh layer's rule.
pub fn changes_since(
    conn: &Connection,
    collection: &str,
    after_seq: u64,
    limit: usize,
) -> JobResult<Vec<StoredRecord>> {
    check_collection(collection)?;
    let mut statement = conn.prepare(&format!(
        "SELECT {RECORD_COLUMNS} FROM pulse_records WHERE collection=?1 AND change_seq>?2 \
         ORDER BY change_seq LIMIT ?3"
    ))?;
    let rows = statement.query_map(
        params![collection, to_i64(after_seq), to_i64(limit as u64)],
        read_record,
    )?;
    rows.collect::<Result<Vec<_>, _>>().map_err(JobError::from)
}

/// The highest change number given in `collection`, or 0.
pub fn head_seq(conn: &Connection, collection: &str) -> JobResult<u64> {
    check_collection(collection)?;
    let head: i64 = conn.query_row(
        "SELECT COALESCE(MAX(change_seq), 0) FROM pulse_records WHERE collection=?1",
        [collection],
        |r| r.get(0),
    )?;
    Ok(from_i64(head))
}

/// What applying a replicated record did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// The copy was stored.
    Applied,
    /// The stored record already wins; nothing changed.
    Ignored,
}

/// Stores a record copied from a peer if it wins: a tombstone beats any live version and nothing
/// beats a tombstone; otherwise the higher version wins, and equal versions are settled by the
/// writing computer's id and then the body text, so both sides keep the same one. It gives the row
/// a new local change number. It only stores: applying a replicated record never starts a run.
pub fn apply_remote(conn: &Connection, incoming: &StoredRecord) -> JobResult<ApplyOutcome> {
    check_collection(&incoming.collection)?;
    check_record_id(&incoming.record_id)?;
    if incoming.version == 0 {
        return Err(invalid(
            "record_version_invalid",
            "a record version starts at 1",
        ));
    }
    let text = match (&incoming.body, incoming.tombstone) {
        (Some(body), false) => Some(check_body(body)?),
        (None, true) => None,
        _ => {
            return Err(invalid(
                "record_body_invalid",
                "a tombstone has no body and a live record has one",
            ))
        }
    };
    let local = get_record(conn, &incoming.collection, &incoming.record_id)?;
    let wins = match &local {
        None => true,
        Some(old) if old.tombstone => false,
        Some(_) if incoming.tombstone => true,
        Some(old) => {
            incoming.version > old.version
                || (incoming.version == old.version
                    && (incoming.origin_device.as_deref(), text.as_deref())
                        > (
                            old.origin_device.as_deref(),
                            old.body.as_ref().map(Value::to_string).as_deref(),
                        ))
        }
    };
    if !wins {
        return Ok(ApplyOutcome::Ignored);
    }
    let seq = next_change_seq(conn)?;
    conn.execute(
        &format!(
            "INSERT INTO pulse_records ({RECORD_COLUMNS}) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13) \
             ON CONFLICT(collection, record_id) DO UPDATE SET version=excluded.version, \
             change_seq=excluded.change_seq, tombstone=excluded.tombstone, \
             record_schema=excluded.record_schema, body=excluded.body, \
             origin_device=excluded.origin_device, updated_at_ms=excluded.updated_at_ms, \
             deleted_at_ms=excluded.deleted_at_ms"
        ),
        params![
            incoming.collection,
            incoming.record_id,
            to_i64(incoming.version),
            to_i64(seq),
            i64::from(incoming.tombstone),
            incoming.record_schema,
            text,
            incoming.parent_id,
            incoming.ordinal,
            incoming.origin_device,
            incoming.created_at_ms,
            incoming.updated_at_ms,
            incoming.deleted_at_ms
        ],
    )
    .map_err(conflict)?;
    Ok(ApplyOutcome::Applied)
}

fn encode<T: serde::Serialize>(record: &T) -> JobResult<Value> {
    serde_json::to_value(record).map_err(|e| invalid("record_body_invalid", e))
}

fn decode<T: serde::de::DeserializeOwned>(stored: &StoredRecord) -> JobResult<Option<T>> {
    match &stored.body {
        None => Ok(None),
        Some(body) => serde_json::from_value(body.clone())
            .map(Some)
            .map_err(|e| invalid("record_body_unreadable", e)),
    }
}

// ---- threads and messages ------------------------------------------------------------------

fn message_record_id(thread_id: &str, message_id: &str) -> String {
    format!("{thread_id}/{message_id}")
}

/// The thread of one person, or `None` before the first message (or after a deletion).
pub fn get_thread(conn: &Connection, scope: &PersonScope) -> JobResult<Option<Thread>> {
    match get_record(conn, COLLECTION_THREAD, &thread_id_for(scope))? {
        Some(stored) => decode(&stored),
        None => Ok(None),
    }
}

/// Writes a thread. Its id must be the person's, and its last order never goes down.
pub fn put_thread(
    conn: &Connection,
    thread: &Thread,
    origin_device: &str,
    now_ms: i64,
) -> JobResult<StoredRecord> {
    thread
        .scope
        .validate()
        .map_err(|e| invalid("thread_invalid", e))?;
    if thread.thread_id != thread_id_for(&thread.scope) {
        return Err(invalid(
            "thread_invalid",
            "the thread id is not the one of its person",
        ));
    }
    if let Some(old) = get_record(conn, COLLECTION_THREAD, &thread.thread_id)? {
        if let Some(stored) = decode::<Thread>(&old)? {
            if thread.last_order < stored.last_order {
                return Err(invalid(
                    "thread_order_regressed",
                    "a thread's last order never goes down",
                ));
            }
        }
    }
    put_record(
        conn,
        COLLECTION_THREAD,
        &thread.thread_id,
        thread.schema_version,
        &encode(thread)?,
        &RecordPlace {
            origin_device: Some(origin_device.to_string()),
            ..RecordPlace::default()
        },
        now_ms,
    )
}

/// A message to record. `message_id` is chosen by the origin before it posts.
#[derive(Clone, Debug)]
pub struct NewMessage {
    pub message_id: String,
    pub origin_device: String,
    pub author: MessageAuthor,
    pub body: String,
    /// The task the message opened or continued, when known at posting.
    pub task_id: Option<String>,
}

/// The result of [`post_message`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostedMessage {
    pub message: Message,
    /// The same `message_id` was already recorded; nothing was written.
    pub duplicate: bool,
}

/// Records a message at the next place in the person's thread (creating the thread at the first
/// message) and advances the thread, in one unit. A retry with the same `message_id` and the same
/// content returns the recorded message; the same id with other content is `message_id_reused`.
pub fn post_message(
    conn: &Connection,
    scope: &PersonScope,
    new: &NewMessage,
    now_ms: i64,
) -> JobResult<PostedMessage> {
    scope.validate().map_err(|e| invalid("thread_invalid", e))?;
    atomically(conn, || {
        let thread_id = thread_id_for(scope);
        let record_id = message_record_id(&thread_id, &new.message_id);
        if let Some(stored) = get_record(conn, COLLECTION_MESSAGE, &record_id)? {
            let Some(message) = decode::<Message>(&stored)? else {
                return Err(invalid("record_tombstoned", "the message was deleted"));
            };
            if message.origin_device != new.origin_device
                || message.author != new.author
                || message.body != new.body
            {
                return Err(invalid(
                    "message_id_reused",
                    "this message id was recorded with other content",
                ));
            }
            return Ok(PostedMessage {
                message,
                duplicate: true,
            });
        }
        let mut thread = get_thread(conn, scope)?
            .unwrap_or_else(|| Thread::new(scope.clone(), from_i64(now_ms)));
        let message = thread
            .next_message(
                &new.message_id,
                &new.origin_device,
                new.author.clone(),
                &new.body,
                new.task_id.clone(),
                from_i64(now_ms),
            )
            .map_err(|e| invalid("message_invalid", e))?;
        put_thread(conn, &thread, &new.origin_device, now_ms)?;
        put_record(
            conn,
            COLLECTION_MESSAGE,
            &record_id,
            message.schema_version,
            &encode(&message)?,
            &RecordPlace {
                parent_id: Some(thread_id),
                ordinal: Some(to_i64(message.order)),
                origin_device: Some(new.origin_device.clone()),
            },
            now_ms,
        )?;
        Ok(PostedMessage {
            message,
            duplicate: false,
        })
    })
}

/// Sets the task a message opened or continued, once the task exists. The same task again is a
/// no-op; another task is refused (`message_task_set`).
pub fn link_message_task(
    conn: &Connection,
    thread_id: &str,
    message_id: &str,
    task_id: &str,
    origin_device: &str,
    now_ms: i64,
) -> JobResult<Message> {
    let record_id = message_record_id(thread_id, message_id);
    let stored = get_record(conn, COLLECTION_MESSAGE, &record_id)?
        .ok_or_else(|| invalid("message_unknown", "no such message"))?;
    let mut message = decode::<Message>(&stored)?
        .ok_or_else(|| invalid("record_tombstoned", "the message was deleted"))?;
    match message.task_id.as_deref() {
        Some(existing) if existing == task_id => return Ok(message),
        Some(_) => {
            return Err(invalid(
                "message_task_set",
                "the message already opened another task",
            ))
        }
        None => {}
    }
    rightkit_agent_task_contract::check_id("task_id", task_id)
        .map_err(|e| invalid("message_invalid", e))?;
    message.task_id = Some(task_id.to_string());
    put_record(
        conn,
        COLLECTION_MESSAGE,
        &record_id,
        message.schema_version,
        &encode(&message)?,
        &RecordPlace {
            parent_id: stored.parent_id.clone(),
            ordinal: stored.ordinal,
            origin_device: Some(origin_device.to_string()),
        },
        now_ms,
    )?;
    Ok(message)
}

/// Messages of a thread after order number `after_order`, in order. Deleted messages are skipped.
pub fn read_messages(
    conn: &Connection,
    thread_id: &str,
    after_order: u64,
    limit: usize,
) -> JobResult<Vec<Message>> {
    let mut statement = conn.prepare(
        "SELECT body FROM pulse_records WHERE collection='message' AND parent_id=?1 \
         AND ordinal>?2 AND tombstone=0 ORDER BY ordinal LIMIT ?3",
    )?;
    let rows = statement.query_map(
        params![thread_id, to_i64(after_order), to_i64(limit as u64)],
        |r| r.get::<_, String>(0),
    )?;
    let mut messages = Vec::new();
    for text in rows {
        messages.push(
            serde_json::from_str::<Message>(&text?)
                .map_err(|e| invalid("record_body_unreadable", e))?,
        );
    }
    Ok(messages)
}

// ---- task links and claims -------------------------------------------------------------------

pub fn get_task_links(conn: &Connection, task_id: &str) -> JobResult<Option<TaskLinks>> {
    match get_record(conn, COLLECTION_TASK, task_id)? {
        Some(stored) => decode(&stored),
        None => Ok(None),
    }
}

/// Writes a task's links (origin device, runner, thread message, profile, owner).
pub fn put_task_links(
    conn: &Connection,
    links: &TaskLinks,
    origin_device: &str,
    now_ms: i64,
) -> JobResult<StoredRecord> {
    links
        .validate()
        .map_err(|e| invalid("task_links_invalid", e))?;
    put_record(
        conn,
        COLLECTION_TASK,
        &links.task_id,
        links.schema_version,
        &encode(links)?,
        &RecordPlace {
            parent_id: links.thread_id.clone(),
            ordinal: None,
            origin_device: Some(origin_device.to_string()),
        },
        now_ms,
    )
}

/// The record id a claim is stored under: its occurrence id for background work, so two computers
/// claiming the same schedule minute or the same mail write one record; its task id otherwise.
pub fn claim_key(claim: &Claim) -> &str {
    claim.occurrence_id.as_deref().unwrap_or(&claim.task_id)
}

pub fn get_claim(conn: &Connection, key: &str) -> JobResult<Option<Claim>> {
    match get_record(conn, COLLECTION_CLAIM, key)? {
        Some(stored) => decode(&stored),
        None => Ok(None),
    }
}

/// The result of [`put_claim`].
#[derive(Clone, Debug, PartialEq)]
pub enum ClaimWrite {
    /// The claim is the stored one now.
    Written(Box<StoredRecord>),
    /// Another computer's claim for the same task or occurrence at the same generation wins
    /// (always-on first, then the lower device id); this one is not stored.
    Lost(Box<Claim>),
}

/// Records a claim. An older generation than the stored one is refused (`claim_stale_generation`);
/// a newer one replaces it; at the same generation the same holder may renew or confirm it (a
/// confirmed claim never goes back to unconfirmed) and a different holder competes by
/// [`Claim::beats`].
pub fn put_claim(conn: &Connection, claim: &Claim, now_ms: i64) -> JobResult<ClaimWrite> {
    claim.validate().map_err(|e| invalid("claim_invalid", e))?;
    let key = claim_key(claim).to_string();
    let mut to_write = claim.clone();
    if let Some(stored) = get_record(conn, COLLECTION_CLAIM, &key)? {
        let Some(old) = decode::<Claim>(&stored)? else {
            return Err(invalid("record_tombstoned", "the claim was deleted"));
        };
        if claim.generation < old.generation {
            return Err(invalid(
                "claim_stale_generation",
                "the claim is from an older generation than the stored one",
            ));
        }
        if claim.generation == old.generation {
            if claim.holder_device_id != old.holder_device_id {
                return if claim.beats(&old) {
                    write_claim(conn, &key, &to_write, now_ms)
                } else {
                    Ok(ClaimWrite::Lost(Box::new(old)))
                };
            }
            if old.confirmed && !to_write.confirmed {
                to_write.confirmed = true;
                to_write.basis = old.basis;
            }
        }
    }
    write_claim(conn, &key, &to_write, now_ms)
}

fn write_claim(conn: &Connection, key: &str, claim: &Claim, now_ms: i64) -> JobResult<ClaimWrite> {
    put_record(
        conn,
        COLLECTION_CLAIM,
        key,
        claim.schema_version,
        &encode(claim)?,
        &RecordPlace {
            parent_id: Some(claim.task_id.clone()),
            ordinal: None,
            origin_device: Some(claim.holder_device_id.clone()),
        },
        now_ms,
    )
    .map(|record| ClaimWrite::Written(Box::new(record)))
}

/// Confirms the stored claim at `generation` on `basis` (`Acknowledged` or `SyncRound`).
pub fn confirm_claim(
    conn: &Connection,
    key: &str,
    generation: u64,
    basis: ClaimBasis,
    now_ms: i64,
) -> JobResult<Claim> {
    let mut claim =
        get_claim(conn, key)?.ok_or_else(|| invalid("claim_unknown", "no such claim"))?;
    if claim.generation != generation {
        return Err(invalid(
            "claim_stale_generation",
            "the stored claim is of another generation",
        ));
    }
    claim.confirm(basis);
    put_claim(conn, &claim, now_ms)?;
    Ok(claim)
}

/// Writes a task's links and its first claim in one unit, the way a typed request is accepted. The
/// claim and the links must name the same task and person. A claim by the computer the task
/// originated on must be confirmed on the `Originated` basis (build it with `Claim::originated`);
/// the links' `runner` is set to the holder. Call it in the same transaction as the task row.
pub fn begin_task(
    conn: &Connection,
    links: &TaskLinks,
    first_claim: &Claim,
    now_ms: i64,
) -> JobResult<(StoredRecord, ClaimWrite)> {
    links
        .validate()
        .map_err(|e| invalid("task_links_invalid", e))?;
    first_claim
        .validate()
        .map_err(|e| invalid("claim_invalid", e))?;
    if links.task_id != first_claim.task_id || !links.scope.same_person(&first_claim.scope) {
        return Err(invalid(
            "claim_invalid",
            "the claim and the task links are not of one task and one person",
        ));
    }
    if first_claim.holder_device_id == links.origin_device
        && !(first_claim.confirmed && first_claim.basis == ClaimBasis::Originated)
    {
        return Err(invalid(
            "claim_originated_unconfirmed",
            "a claim on a task its own computer originated is confirmed at once",
        ));
    }
    atomically(conn, || {
        let mut written = links.clone();
        written.runner = Some(first_claim.holder_device_id.clone());
        let stored = put_task_links(conn, &written, &links.origin_device, now_ms)?;
        let claim = put_claim(conn, first_claim, now_ms)?;
        Ok((stored, claim))
    })
}

/// Sets the computer running a task now, once a claim is held.
pub fn set_runner(
    conn: &Connection,
    task_id: &str,
    runner: &str,
    origin_device: &str,
    now_ms: i64,
) -> JobResult<TaskLinks> {
    let mut links = get_task_links(conn, task_id)?
        .ok_or_else(|| invalid("task_links_unknown", "no links are recorded for this task"))?;
    links.runner = Some(runner.to_string());
    put_task_links(conn, &links, origin_device, now_ms)?;
    Ok(links)
}

// ---- effects ---------------------------------------------------------------------------------

pub fn get_effect(conn: &Connection, key: &str) -> JobResult<Option<Effect>> {
    match get_record(conn, COLLECTION_EFFECT, key)? {
        Some(stored) => decode(&stored),
        None => Ok(None),
    }
}

/// Writes an effect, before the outside call (state `intended`) and after (the outcome). The key
/// must be the task's and operation's. Against a stored effect the state stays or moves by the
/// contract's table, the claim generation is the one it was written under, and the digest and class
/// never change; anything else is refused. `intended` is never written over a later state, so a
/// replayed start cannot reopen a settled effect.
pub fn put_effect(conn: &Connection, effect: &Effect, now_ms: i64) -> JobResult<StoredRecord> {
    effect
        .validate()
        .map_err(|e| invalid("effect_invalid", e))?;
    if let Some(old) = get_effect(conn, &effect.effect_key)? {
        if old.effect_key != effect_key(&effect.task_id, &effect.operation) {
            return Err(invalid("effect_invalid", "the stored key does not match"));
        }
        if old.claim_generation != effect.claim_generation {
            return Err(invalid(
                "effect_stale_generation",
                "the effect was written under another claim generation",
            ));
        }
        if old.digest != effect.digest || old.class != effect.class {
            return Err(invalid(
                "effect_changed",
                "an effect keeps its digest and class",
            ));
        }
        if old.state != effect.state && !is_legal_effect_transition(old.state, effect.state) {
            return Err(invalid(
                "effect_illegal_transition",
                format!(
                    "an effect does not move from {:?} to {:?}",
                    old.state, effect.state
                ),
            ));
        }
    }
    put_record(
        conn,
        COLLECTION_EFFECT,
        &effect.effect_key,
        effect.schema_version,
        &encode(effect)?,
        &RecordPlace {
            parent_id: Some(effect.task_id.clone()),
            ordinal: None,
            origin_device: effect.owner.as_ref().map(|o| o.device_id.clone()),
        },
        now_ms,
    )
}

/// Every effect of a task.
pub fn effects_for_task(conn: &Connection, task_id: &str) -> JobResult<Vec<Effect>> {
    let mut statement = conn.prepare(
        "SELECT body FROM pulse_records WHERE collection='effect' AND parent_id=?1 \
         AND tombstone=0 ORDER BY created_at_ms, record_id",
    )?;
    let rows = statement.query_map([task_id], |r| r.get::<_, String>(0))?;
    let mut effects = Vec::new();
    for text in rows {
        effects.push(
            serde_json::from_str::<Effect>(&text?)
                .map_err(|e| invalid("record_body_unreadable", e))?,
        );
    }
    Ok(effects)
}

/// Effects whose outcome is unknown or not yet written (`intended`, `uncertain`): the ones that
/// block a retry and that a reconciler must read again. Oldest first.
pub fn held_effects(conn: &Connection) -> JobResult<Vec<Effect>> {
    let mut statement = conn.prepare(
        "SELECT body FROM pulse_records WHERE collection='effect' AND tombstone=0 \
         ORDER BY created_at_ms, record_id",
    )?;
    let rows = statement.query_map([], |r| r.get::<_, String>(0))?;
    let mut held = Vec::new();
    for text in rows {
        // A row this build cannot read (a newer peer's) does not stop the others. Its key still
        // refuses a second start: `begin_effect` cannot read it either.
        let Ok(effect) = serde_json::from_str::<Effect>(&text?) else {
            continue;
        };
        if matches!(effect.state, EffectState::Intended | EffectState::Uncertain) {
            held.push(effect);
        }
    }
    Ok(held)
}

/// Refuses a new attempt of an operation whose effect is `intended` or `uncertain`
/// (`effect_held`). Ok when there is no effect yet or it is final.
pub fn check_effect_retry(conn: &Connection, key: &str) -> JobResult<()> {
    match get_effect(conn, key)? {
        Some(effect) => effect.check_retry().map_err(|e| invalid("effect_held", e)),
        None => Ok(()),
    }
}

// ---- mandate reservations (local to the executor computer) ----------------------------------

/// Where a reservation stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReservationState {
    /// Budget held before the payment.
    Reserved,
    /// The payment happened; `settled_minor` is what was spent.
    Settled,
    /// The payment provably did not happen; the budget is free again.
    Released,
}

impl ReservationState {
    fn name(self) -> &'static str {
        match self {
            ReservationState::Reserved => "reserved",
            ReservationState::Settled => "settled",
            ReservationState::Released => "released",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "reserved" => ReservationState::Reserved,
            "settled" => ReservationState::Settled,
            "released" => ReservationState::Released,
            _ => return None,
        })
    }
}

/// One reservation against a mandate's cumulative budget. Keyed by the payment's effect key, so a
/// repeated reserve for one payment is the same reservation. Amounts are minor units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reservation {
    pub effect_key: String,
    pub mandate_id: String,
    pub executor_device_id: String,
    pub task_id: String,
    pub currency: String,
    pub reserved_minor: i64,
    pub settled_minor: Option<i64>,
    pub state: ReservationState,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// A request to hold budget for one payment.
#[derive(Clone, Debug)]
pub struct MandateReserve<'a> {
    pub mandate_id: &'a str,
    /// The one computer the mandate names to spend it.
    pub executor_device_id: &'a str,
    /// This computer. Reserving anywhere else is refused (`mandate_not_executor`).
    pub local_device_id: &'a str,
    pub effect_key: &'a str,
    pub task_id: &'a str,
    pub currency: &'a str,
    pub amount_minor: i64,
    /// The mandate's cumulative budget for the window, read by the caller from the confirmed mandate.
    pub cap_minor: i64,
    /// Only reservations created at or after this count against the cap; 0 counts them all.
    pub window_start_ms: i64,
    pub now_ms: i64,
}

fn read_reservation(row: &Row<'_>) -> Result<Reservation, SqlError> {
    let state: String = row.get(7)?;
    Ok(Reservation {
        effect_key: row.get(0)?,
        mandate_id: row.get(1)?,
        executor_device_id: row.get(2)?,
        task_id: row.get(3)?,
        currency: row.get(4)?,
        reserved_minor: row.get(5)?,
        settled_minor: row.get(6)?,
        state: ReservationState::parse(&state).ok_or_else(|| {
            SqlError::FromSqlConversionFailure(7, Type::Text, format!("state {state:?}").into())
        })?,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
    })
}

const RESERVATION_COLUMNS: &str = "effect_key, mandate_id, executor_device_id, task_id, currency, \
     reserved_minor, settled_minor, state, created_at_ms, updated_at_ms";

pub fn get_reservation(conn: &Connection, effect_key: &str) -> JobResult<Option<Reservation>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {RESERVATION_COLUMNS} FROM pulse_mandate_reservations WHERE effect_key=?1"
            ),
            [effect_key],
            read_reservation,
        )
        .optional()?)
}

/// Budget a mandate has spent or holds in the window: reserved plus settled, released excluded.
pub fn mandate_spent(conn: &Connection, mandate_id: &str, window_start_ms: i64) -> JobResult<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(SUM(CASE state WHEN 'reserved' THEN reserved_minor \
         WHEN 'settled' THEN settled_minor ELSE 0 END), 0) \
         FROM pulse_mandate_reservations WHERE mandate_id=?1 AND created_at_ms>=?2",
        params![mandate_id, window_start_ms],
        |r| r.get(0),
    )?)
}

/// Holds budget for one payment, atomically with the cap check (one write transaction in the
/// executor's journal is what makes it atomic). Refused: on a computer that is not the executor,
/// above the cap (`mandate_budget_exceeded`), in another currency than the mandate's earlier
/// reservations, and for an effect key already reserved with other terms. The same request again
/// returns the existing reservation. A payment whose outcome is unknown keeps its reservation.
pub fn reserve_mandate(conn: &Connection, request: &MandateReserve<'_>) -> JobResult<Reservation> {
    for (name, value) in [
        ("mandate_id", request.mandate_id),
        ("effect_key", request.effect_key),
        ("task_id", request.task_id),
        ("currency", request.currency),
        ("executor_device_id", request.executor_device_id),
    ] {
        rightkit_agent_task_contract::check_id(name, value)
            .map_err(|e| invalid("reservation_invalid", e))?;
    }
    if request.amount_minor <= 0 || request.cap_minor <= 0 {
        return Err(invalid(
            "reservation_invalid",
            "the amount and the cap are positive",
        ));
    }
    if request.local_device_id != request.executor_device_id {
        return Err(invalid(
            "mandate_not_executor",
            "only the mandate's executor computer spends against it",
        ));
    }
    atomically(conn, || {
        if let Some(existing) = get_reservation(conn, request.effect_key)? {
            if existing.mandate_id == request.mandate_id
                && existing.reserved_minor == request.amount_minor
                && existing.currency == request.currency
                && existing.task_id == request.task_id
            {
                return Ok(existing);
            }
            return Err(invalid(
                "reservation_conflict",
                "this effect key is reserved with other terms",
            ));
        }
        let other_currency: Option<String> = conn
            .query_row(
                "SELECT currency FROM pulse_mandate_reservations \
                 WHERE mandate_id=?1 AND currency<>?2 LIMIT 1",
                params![request.mandate_id, request.currency],
                |r| r.get(0),
            )
            .optional()?;
        if other_currency.is_some() {
            return Err(invalid(
                "reservation_currency",
                "a mandate spends in one currency",
            ));
        }
        let spent = mandate_spent(conn, request.mandate_id, request.window_start_ms)?;
        match spent.checked_add(request.amount_minor) {
            Some(total) if total <= request.cap_minor => {}
            _ => {
                return Err(invalid(
                    "mandate_budget_exceeded",
                    "the payment does not fit the mandate's remaining budget",
                ))
            }
        }
        conn.execute(
            &format!(
                "INSERT INTO pulse_mandate_reservations ({RESERVATION_COLUMNS}) \
                 VALUES (?1,?2,?3,?4,?5,?6,NULL,'reserved',?7,?7)"
            ),
            params![
                request.effect_key,
                request.mandate_id,
                request.executor_device_id,
                request.task_id,
                request.currency,
                request.amount_minor,
                request.now_ms
            ],
        )?;
        get_reservation(conn, request.effect_key)?
            .ok_or_else(|| invalid("record_missing", "the reservation vanished"))
    })
}

/// Settles a reservation with what was spent (never more than reserved). Settling a settled
/// reservation with the same amount returns it; any other change to a closed one is refused.
pub fn settle_reservation(
    conn: &Connection,
    effect_key: &str,
    settled_minor: i64,
    now_ms: i64,
) -> JobResult<Reservation> {
    let current = get_reservation(conn, effect_key)?
        .ok_or_else(|| invalid("reservation_unknown", "no such reservation"))?;
    match current.state {
        ReservationState::Settled if current.settled_minor == Some(settled_minor) => {
            return Ok(current)
        }
        ReservationState::Reserved => {}
        _ => {
            return Err(invalid(
                "reservation_closed",
                "the reservation is already closed",
            ))
        }
    }
    if settled_minor < 0 || settled_minor > current.reserved_minor {
        return Err(invalid(
            "reservation_invalid",
            "a settlement is between 0 and the amount reserved",
        ));
    }
    close_reservation(
        conn,
        effect_key,
        ReservationState::Settled,
        Some(settled_minor),
        now_ms,
    )
}

/// Frees a reservation whose payment provably did not happen. A released reservation returns as is.
pub fn release_reservation(
    conn: &Connection,
    effect_key: &str,
    now_ms: i64,
) -> JobResult<Reservation> {
    let current = get_reservation(conn, effect_key)?
        .ok_or_else(|| invalid("reservation_unknown", "no such reservation"))?;
    match current.state {
        ReservationState::Released => Ok(current),
        ReservationState::Reserved => {
            close_reservation(conn, effect_key, ReservationState::Released, None, now_ms)
        }
        ReservationState::Settled => Err(invalid(
            "reservation_closed",
            "a settled reservation is not released",
        )),
    }
}

fn close_reservation(
    conn: &Connection,
    effect_key: &str,
    state: ReservationState,
    settled_minor: Option<i64>,
    now_ms: i64,
) -> JobResult<Reservation> {
    conn.execute(
        "UPDATE pulse_mandate_reservations SET state=?2, settled_minor=?3, updated_at_ms=?4 \
         WHERE effect_key=?1 AND state='reserved'",
        params![effect_key, state.name(), settled_minor, now_ms],
    )?;
    get_reservation(conn, effect_key)?
        .ok_or_else(|| invalid("record_missing", "the reservation vanished"))
}

// ---- tool picks (local, never shared) --------------------------------------------------------

/// What one finished task chose: the request, the closed list of tools offered, the tool used and
/// the outcome. One row per task; it stays on this computer, and an export writes files here only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolPick {
    pub task_id: String,
    pub request: String,
    /// The closed list offered for the run; not empty, no repeats.
    pub offered_tools: Vec<String>,
    /// The tool the run used; one of `offered_tools`, or `None` when it used none.
    pub tool_used: Option<String>,
    /// `Succeeded`, `Failed` or `Cancelled`.
    pub outcome: TaskStatus,
    pub recorded_at_ms: i64,
}

fn outcome_name(outcome: TaskStatus) -> Option<&'static str> {
    match outcome {
        TaskStatus::Succeeded => Some("succeeded"),
        TaskStatus::Failed => Some("failed"),
        TaskStatus::Cancelled => Some("cancelled"),
        _ => None,
    }
}

fn outcome_from(name: &str) -> Option<TaskStatus> {
    Some(match name {
        "succeeded" => TaskStatus::Succeeded,
        "failed" => TaskStatus::Failed,
        "cancelled" => TaskStatus::Cancelled,
        _ => return None,
    })
}

/// Most tools offered in one run's pick.
const MAX_OFFERED_TOOLS: usize = 4096;

/// Records a finished task's tool pick. Returns false when the task already has a row (the first
/// write stands). Refused: a task that is not finished, an empty or oversize request or tool list, a
/// repeated tool, or a tool used that was not offered.
pub fn record_tool_pick(conn: &Connection, pick: &ToolPick) -> JobResult<bool> {
    let outcome = outcome_name(pick.outcome).ok_or_else(|| {
        invalid(
            "tool_pick_invalid",
            "a tool pick is recorded for a succeeded, failed or cancelled task",
        )
    })?;
    rightkit_agent_task_contract::check_id("task_id", &pick.task_id)
        .map_err(|e| invalid("tool_pick_invalid", e))?;
    if pick.request.trim().is_empty() || pick.offered_tools.is_empty() {
        return Err(invalid(
            "tool_pick_invalid",
            "a tool pick has a request and a tool list",
        ));
    }
    if pick.request.len() > MAX_RECORD_BODY_BYTES || pick.offered_tools.len() > MAX_OFFERED_TOOLS {
        return Err(invalid(
            "tool_pick_invalid",
            "a tool pick's request or tool list is too large",
        ));
    }
    for (index, tool) in pick.offered_tools.iter().enumerate() {
        rightkit_agent_task_contract::check_id("tool", tool)
            .map_err(|e| invalid("tool_pick_invalid", e))?;
        if pick.offered_tools[..index].contains(tool) {
            return Err(invalid("tool_pick_invalid", "a tool is offered once"));
        }
    }
    if let Some(used) = &pick.tool_used {
        if !pick.offered_tools.contains(used) {
            return Err(invalid(
                "tool_pick_invalid",
                "the tool used was not among those offered",
            ));
        }
    }
    let offered =
        serde_json::to_string(&pick.offered_tools).map_err(|e| invalid("tool_pick_invalid", e))?;
    let written = conn.execute(
        "INSERT OR IGNORE INTO pulse_tool_picks \
         (task_id, request, offered_tools, tool_used, outcome, recorded_at_ms, exported_at_ms) \
         VALUES (?1,?2,?3,?4,?5,?6,NULL)",
        params![
            pick.task_id,
            pick.request,
            offered,
            pick.tool_used,
            outcome,
            pick.recorded_at_ms
        ],
    )?;
    Ok(written == 1)
}

fn read_tool_pick(row: &Row<'_>) -> Result<ToolPick, SqlError> {
    let offered: String = row.get(2)?;
    let outcome: String = row.get(4)?;
    Ok(ToolPick {
        task_id: row.get(0)?,
        request: row.get(1)?,
        offered_tools: serde_json::from_str(&offered)
            .map_err(|e| SqlError::FromSqlConversionFailure(2, Type::Text, Box::new(e)))?,
        tool_used: row.get(3)?,
        outcome: outcome_from(&outcome).ok_or_else(|| {
            SqlError::FromSqlConversionFailure(4, Type::Text, format!("outcome {outcome:?}").into())
        })?,
        recorded_at_ms: row.get(5)?,
    })
}

/// Tool picks not yet exported, oldest first.
pub fn tool_picks_unexported(conn: &Connection, limit: usize) -> JobResult<Vec<ToolPick>> {
    let mut statement = conn.prepare(
        "SELECT task_id, request, offered_tools, tool_used, outcome, recorded_at_ms \
         FROM pulse_tool_picks WHERE exported_at_ms IS NULL ORDER BY recorded_at_ms, task_id \
         LIMIT ?1",
    )?;
    let rows = statement.query_map([to_i64(limit as u64)], read_tool_pick)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(JobError::from)
}

/// Marks tool picks exported, after the export file is written.
pub fn mark_tool_picks_exported(
    conn: &Connection,
    task_ids: &[String],
    now_ms: i64,
) -> JobResult<usize> {
    let mut marked = 0;
    for task_id in task_ids {
        marked += conn.execute(
            "UPDATE pulse_tool_picks SET exported_at_ms=?2 WHERE task_id=?1 AND exported_at_ms IS NULL",
            params![task_id, now_ms],
        )?;
    }
    Ok(marked)
}
