//! The ports the dispatch needs from its host. The host owns the brief and envelope store, the contract check, the
//! text gate, the envelope acceptance, the write lock of its database and the engine's install location. This crate
//! owns the rules. No SQL and no schema live here: the store owner keeps `dispatch_attempts` and its migrations.
use std::path::{Path, PathBuf};

use rightkit_social_publish::Fail;
use rightkit_social_publish::protocol::Scope;
use serde_json::Value;

use crate::EngineDef;
use crate::child::EngineRecord;
use crate::protocol::DispatchAttempt;

/// One outgoing brief as the dispatch reads it.
#[derive(Debug, Clone)]
pub struct BriefView {
    /// `issued`, `partial` or `delivered`.
    pub state: String,
    /// The brief exactly as the host accepted it.
    pub document: Value,
    /// Every envelope stored for the brief, as the host's delivery records (JSON objects with a `deliverable` key).
    pub deliveries: Vec<Value>,
}

/// One envelope the engine produced, read from its project, for the host to accept.
#[derive(Debug, Clone)]
pub struct BatchEnvelope {
    /// The deliverable key the engine gave the row (empty when it gave none).
    pub deliverable: String,
    pub document: Value,
}

/// A `running` attempt row as the sweep reads it.
#[derive(Debug, Clone)]
pub struct RunningRow {
    pub attempt_id: i64,
    pub request_id: String,
    pub owner_pid: i64,
    pub started_at: String,
    /// The engine identity recorded on the row (all fields `None` when none was recorded).
    pub record: EngineRecord,
    pub sweep_action: Option<String>,
    pub sweep_detail: Option<String>,
}

/// A new attempt row. `finished_at` is `None` while the attempt runs.
#[derive(Debug, Clone)]
pub struct NewAttempt<'a> {
    pub scope: &'a Scope,
    pub request_id: &'a str,
    pub engine: &'a str,
    pub owner_pid: i64,
    pub started_at: &'a str,
    pub finished_at: Option<&'a str>,
    pub outcome: &'a str,
    pub detail: &'a Value,
}

/// What the dispatch asks of its host.
pub trait DispatchHost {
    /// The outgoing brief of a request in this scope; `None` when the request is unknown here. A scope that matches
    /// no stored channel is an `Err`.
    fn load_brief(&self, scope: &Scope, request_id: &str) -> Result<Option<BriefView>, Fail>;
    /// Refuses a scope that matches no stored channel.
    fn check_scope(&self, scope: &Scope) -> Result<(), Fail>;
    /// The contract check of a brief document, as `{ "ok": bool, "errors": ... }`.
    fn check_brief(&self, document: &Value) -> Result<Value, Fail>;
    /// The text gate's disposition for the hook text (`pass`, `block`, ...); `None` when the gate gives none.
    /// The gate records nothing.
    fn gate_hook(
        &self,
        scope: &Scope,
        request_id: &str,
        hook: &str,
        now: &str,
    ) -> Result<Option<String>, Fail>;
    /// Accepts every envelope in one all-or-nothing write. Returns the stored delivery records, in envelope order.
    /// `is_done` is true for an engine status `done`, false for `partial`.
    fn accept_batch(
        &self,
        scope: &Scope,
        request_id: &str,
        envelopes: &[BatchEnvelope],
        is_done: bool,
        now: &str,
    ) -> Result<Vec<Value>, Fail>;
    /// The engine executable. The default looks it up through the installed app (rightkit-daemon discovery): no
    /// environment variable, no PATH search, no checkout.
    fn locate_engine(&self, engine: &EngineDef) -> Result<PathBuf, String> {
        crate::commands::discover_engine(engine)
    }
    /// The directory the dispatch writes its brief files under (`dispatch/` is created below it).
    fn scratch_root(&self) -> &Path;
}

/// The attempt rows. Reads and writes go through a read handle or a write transaction the store provides.
pub trait AttemptStore {
    /// A read handle, outside any write lock.
    fn read(&self) -> Result<Box<dyn AttemptRead + '_>, Fail>;
    /// A write transaction that holds the store's write lock until `commit`. Dropping it without `commit` rolls it
    /// back.
    fn write(&self) -> Result<Box<dyn AttemptTxn + '_>, Fail>;
}

/// Reads of attempt rows and of the brief state.
pub trait AttemptRead {
    /// The attempt with this id; `None` when there is none.
    fn attempt(&self, attempt_id: i64) -> Result<Option<DispatchAttempt>, Fail>;
    /// The attempts of one scope, or of one request in it, oldest first (by attempt id).
    fn list(&self, scope: &Scope, request_id: Option<&str>) -> Result<Vec<DispatchAttempt>, Fail>;
    /// The `running` attempts of one scope, or of one request in it, oldest first (by attempt id).
    fn running(&self, scope: &Scope, request_id: Option<&str>) -> Result<Vec<RunningRow>, Fail>;
    /// The outcome of the newest attempt of a request.
    fn latest_outcome(&self, scope: &Scope, request_id: &str) -> Result<Option<String>, Fail>;
    /// The newest attempt of a request whose outcome is `delivered`.
    fn last_delivered(
        &self,
        scope: &Scope,
        request_id: &str,
    ) -> Result<Option<DispatchAttempt>, Fail>;
}

/// A write transaction over the attempt rows. Every read in it sees the write lock's view.
pub trait AttemptTxn: AttemptRead {
    /// The brief state read under this transaction's write lock: a delivery accepted by any other writer is either
    /// fully before this transaction or waits for it.
    fn brief_state_locked(&self, scope: &Scope, request_id: &str) -> Result<Option<String>, Fail>;
    /// Inserts an attempt row and returns its id.
    fn insert(&mut self, row: &NewAttempt<'_>) -> Result<i64, Fail>;
    /// Sets the finish stamp, exit code, outcome and detail of an attempt, whatever its outcome is now.
    fn finish(
        &mut self,
        attempt_id: i64,
        finished_at: &str,
        exit_code: Option<i32>,
        outcome: &str,
        detail: &Value,
    ) -> Result<(), Fail>;
    /// Settles an attempt only while it is `running`. Returns whether a row changed.
    fn settle_if_running(
        &mut self,
        attempt_id: i64,
        finished_at: &str,
        outcome: &str,
        detail: &Value,
    ) -> Result<bool, Fail>;
    /// Writes the engine identity of a `running` attempt. Returns whether a row changed.
    fn record_engine(&mut self, attempt_id: i64, record: &EngineRecord) -> Result<bool, Fail>;
    /// Writes what the leftover sweep did, once, and only while the attempt is `running`: a finished row or one
    /// whose sweep action is already set is left alone.
    fn record_sweep(
        &mut self,
        attempt_id: i64,
        action: &str,
        at: &str,
        detail: &str,
    ) -> Result<(), Fail>;
    /// Commits the transaction and releases the write lock.
    fn commit(self: Box<Self>) -> Result<(), Fail>;
}
