//! Engine facade (engine-split Move 2, docs/plans/ENGINE-SPLIT.md section C).
//!
//! The engine is the half of the app that owns the database and its key. This
//! module is its call surface: a method table of `"group.method"` names, each
//! taking and returning JSON, behind `EngineTransport`. `InProcess` is a direct
//! table lookup in the same process; the IPC transport (`core_ipc`) carries the
//! same method names and JSON over a pipe to the core process.
//!
//! Nothing in this module names a window-toolkit type.
//!
//! Handlers are synchronous and may block on SQLite: callers run them on a
//! blocking thread (`forward`), never on an async worker.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde_json::Value;

use self::db_timing::{report_if_slow, DbConn};
pub use self::remote::{LiveRemote, MailRemote};

use crate::runtime::events::EventSink;
use crate::AppState;

pub(crate) mod accounts;
pub(crate) mod agents;
pub(crate) mod ai;
pub(crate) mod approvals;
pub(crate) mod attachments;
pub(crate) mod bulk;
pub(crate) mod creds;
pub(crate) mod db_timing;
pub(crate) mod drafts;
pub(crate) mod exports;
pub(crate) mod held;
pub(crate) mod lock;
pub(crate) mod maintenance;
mod mutations;
pub(crate) mod os_keys;
pub(crate) mod people;
pub(crate) mod quit;
pub(crate) mod reads;
pub mod remote;
mod settings;
pub(crate) mod status;
mod workspace;

/// Why an engine call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// No such method in the table.
    UnknownMethod(String),
    /// The params did not match the method's shape.
    BadParams { method: String, detail: String },
    /// The operation ran and failed. The string is the exact message the
    /// pre-facade command returned, so the frontend sees the same text.
    Failed(String),
}

impl EngineError {
    /// The message a window command returns to the frontend. For `Failed` it is
    /// the original error string, unchanged.
    pub fn into_message(self) -> String {
        match self {
            EngineError::UnknownMethod(m) => format!("unknown engine method {m:?}"),
            EngineError::BadParams { method, detail } => {
                format!("bad params for {method}: {detail}")
            }
            EngineError::Failed(msg) => msg,
        }
    }
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.clone().into_message())
    }
}

impl std::error::Error for EngineError {}

/// One call into the engine. `Send + Sync` so one transport serves every
/// command thread.
pub trait EngineTransport: Send + Sync {
    fn call(&self, method: &str, params: Value) -> Result<Value, EngineError>;
}

/// Hands the engine the app's database state without naming how it is owned.
/// The core implements it over its own `AppState`; tests hold one
/// directly. The reference lives as long as the provider.
pub trait StateProvider: Send + Sync {
    fn app_state(&self) -> &AppState;
}

/// Everything a handler may touch: database state, the event sink, the
/// bundled-resource folder and the data folder.
pub struct EngineCtx {
    state: Arc<dyn StateProvider>,
    events: Arc<dyn EventSink>,
    resource_dir: PathBuf,
    data_dir: PathBuf,
    remote: Arc<dyn MailRemote>,
    checkpoint: Arc<dyn Fn(u64) + Send + Sync>,
    lock: lock::LockHooks,
}

/// Shared handle to the database state. Repositories and the Gmail adapters
/// hold this instead of a window app handle.
pub(crate) type StateRef = Arc<dyn StateProvider>;

/// Run a future to completion on the engine's own blocking runtime: the one
/// bridge from synchronous handlers and adapters to async code. Never call it
/// from inside an async task. A runtime that cannot be built is the call's error.
pub(crate) fn block_on<T>(
    fut: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    run_blocking(fut)?
}

/// [`block_on`] for a future whose output is not `Result<_, String>`. An error means the runtime
/// could not be built and the future never started.
pub(crate) fn run_blocking<F: std::future::Future>(fut: F) -> Result<F::Output, String> {
    static RT: std::sync::LazyLock<std::io::Result<tokio::runtime::Runtime>> =
        std::sync::LazyLock::new(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
        });
    match RT.as_ref() {
        Ok(runtime) => Ok(runtime.block_on(fut)),
        Err(e) => Err(format!("engine runtime unavailable: {e}")),
    }
}

/// Spawn a long-lived engine task (the sync loop) on the engine's own task
/// runtime, so the engine needs no window toolkit async runtime. Separate from the
/// `block_on` runtime so a long task never starves a blocking adapter. An error
/// means the runtime could not be built and the task never started.
pub(crate) fn spawn<F>(fut: F) -> Result<(), String>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    static RT: std::sync::LazyLock<std::io::Result<tokio::runtime::Runtime>> =
        std::sync::LazyLock::new(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("engine-tasks")
                .enable_all()
                .build()
        });
    let runtime = RT
        .as_ref()
        .map_err(|e| format!("engine task runtime unavailable: {e}"))?;
    drop(runtime.spawn(fut));
    Ok(())
}

/// The context background jobs (FTS rebuild, semantic index, WAL checkpoint)
/// run against. Installed once by the core at start-up.
static JOBS_CTX: std::sync::OnceLock<Arc<EngineCtx>> = std::sync::OnceLock::new();
/// The semantic index starter, installed by the shell (it lives beside the
/// Pro gate, which is shell-only). Unset in a UI-free build: a no-op.
static SEMANTIC_START: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

pub(crate) fn install_jobs_ctx(ctx: Arc<EngineCtx>) {
    if JOBS_CTX.set(ctx).is_err() {
        crate::write_perf_diag("engine job context already installed; keeping the first");
    }
}

pub(crate) fn install_semantic_start(start: fn()) {
    if SEMANTIC_START.set(start).is_err() {
        crate::write_perf_diag("semantic start hook already installed; keeping the first");
    }
}

/// Ask the shell's semantic index job to look again, if one is installed.
pub(crate) fn start_semantic_index() {
    if let Some(start) = SEMANTIC_START.get() {
        start();
    }
}

/// The installed job context, or `None` before the shell installs one (tests).
pub(crate) fn jobs_ctx() -> Option<Arc<EngineCtx>> {
    JOBS_CTX.get().cloned()
}

/// Ask the installed engine for a background PASSIVE checkpoint of at least
/// `min_wal_bytes`. A no-op before the shell installs its context.
pub(crate) fn request_checkpoint(min_wal_bytes: u64) {
    if let Some(ctx) = jobs_ctx() {
        ctx.request_checkpoint(min_wal_bytes);
    }
}

/// A write may leave the WAL alone below this size; above it the write pays a
/// background PASSIVE checkpoint (`ctx.request_checkpoint`).
pub(crate) const AUTO_CHECKPOINT_WAL_THRESHOLD_BYTES: u64 = 16 * 1024 * 1024;

impl EngineCtx {
    pub fn new(
        state: Arc<dyn StateProvider>,
        events: Arc<dyn EventSink>,
        resource_dir: PathBuf,
        data_dir: PathBuf,
    ) -> Self {
        Self {
            state,
            events,
            resource_dir,
            data_dir,
            remote: Arc::new(LiveRemote),
            checkpoint: Arc::new(|_| {}),
            lock: lock::LockHooks::live(),
        }
    }

    /// Install the background-checkpoint hook. The shell wires it to
    /// `wal_checkpoint::request`; the default does nothing.
    pub fn with_checkpoint(mut self, hook: Arc<dyn Fn(u64) + Send + Sync>) -> Self {
        self.checkpoint = hook;
        self
    }

    pub(crate) fn lock_hooks(&self) -> &lock::LockHooks {
        &self.lock
    }

    pub(crate) fn remote(&self) -> &dyn MailRemote {
        self.remote.as_ref()
    }

    /// Ask for a background PASSIVE checkpoint when the WAL is at least
    /// `min_wal_bytes` (0 = always). Returns at once.
    pub(crate) fn request_checkpoint(&self, min_wal_bytes: u64) {
        (self.checkpoint)(min_wal_bytes)
    }

    pub fn state(&self) -> &AppState {
        self.state.app_state()
    }

    /// The database-state provider, shareable with a background thread.
    pub(crate) fn state_provider(&self) -> Arc<dyn StateProvider> {
        self.state.clone()
    }

    pub fn events(&self) -> &dyn EventSink {
        self.events.as_ref()
    }

    pub fn resource_dir(&self) -> &Path {
        &self.resource_dir
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Run `f` on a pooled read connection, refusing while locked. Same gate
    /// the command layer used (`db_gate::with_reader_gated`); a slow lock wait
    /// or closure run emits the `db_slow` warning (`db_timing`), labelled `op`.
    pub(crate) fn read<T>(
        &self,
        op: &'static str,
        f: impl FnOnce(&rightkit_db::rusqlite::Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let start = Instant::now();
        let mut run: Option<(Instant, Instant)> = None;
        let out = crate::db_gate::with_reader_gated(self.state(), op, |conn| {
            let acquired = Instant::now();
            let result = f(conn);
            run = Some((acquired, Instant::now()));
            result
        });
        // The lock is released by now, so the warn write never holds it.
        if let Some((acquired, done)) = run {
            report_if_slow(
                op,
                DbConn::Reader,
                acquired.duration_since(start),
                done.duration_since(acquired),
            );
        }
        out
    }

    /// Run `f` on the writer connection, refusing while locked
    /// (`db_gate::with_writer_gated`). Repository timing is the caller's.
    pub(crate) fn write<T>(
        &self,
        f: impl FnOnce(&rightkit_db::rusqlite::Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        crate::db_gate::with_writer_gated(self.state(), f)
    }
}

/// Run `safety::guard` against the briefly-locked writer so its audit-log
/// INSERT lands (the reader is `query_only`). Deliberately not lock-gated, as
/// the command layer's `guard_on_writer` was not.
pub(crate) fn guard_on_writer(
    state: &AppState,
    class: crate::safety::MutationClass,
    action: &str,
    account_id: Option<&str>,
) -> Result<(), String> {
    let wait = Instant::now();
    let guard = state
        .inner
        .lock()
        .map_err(|_| "the database writer was interrupted; try again".to_string())?;
    crate::runtime::timing::record_lock_wait("writer", wait);
    let conn = guard.conn.as_ref().ok_or("database not open")?;
    crate::safety::guard(conn, class, action, account_id)
}

/// A fresh 128-bit id as lowercase hex (pending-op and outbox ids): random, or
/// time and a counter if the OS random source fails. It never panics, because
/// some callers hold the writer lock.
pub(crate) fn new_id() -> String {
    let mut b = [0u8; 16];
    if let Err(e) = getrandom::fill(&mut b) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        eprintln!("new_id: OS random source failed: {e}");
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        b = ((nanos << 32) | u128::from(seq)).to_be_bytes();
    }
    rightkit_fs::digest::hex(&b)
}

/// A method handler: parse `params`, run, serialize the result.
pub(crate) type Handler = fn(&EngineCtx, Value) -> Result<Value, EngineError>;

/// Add one group's methods to the table. A name registered twice is a bug.
pub(crate) fn register_methods(
    table: &mut HashMap<&'static str, Handler>,
    methods: impl IntoIterator<Item = (&'static str, Handler)>,
) {
    for (name, handler) in methods {
        let clash = table.insert(name, handler);
        assert!(clash.is_none(), "engine method {name} registered twice");
    }
}

/// Every method name to its handler. One registrar per command group; names are
/// unique, so registration order carries no meaning.
pub(crate) fn method_table() -> HashMap<&'static str, Handler> {
    let mut table: HashMap<&'static str, Handler> = HashMap::new();
    register_methods(&mut table, reads::methods());
    register_methods(&mut table, mutations::methods());
    register_methods(&mut table, settings::methods());
    register_methods(&mut table, workspace::methods());
    register_methods(&mut table, lock::methods());
    maintenance::register(&mut table);
    drafts::register(&mut table);
    accounts::register(&mut table);
    agents::register(&mut table);
    approvals::register(&mut table);
    // Move 8: the commands that still read the shell's database moved here.
    exports::register(&mut table);
    status::register(&mut table);
    ai::register(&mut table);
    bulk::register(&mut table);
    people::register(&mut table);
    attachments::register(&mut table);
    quit::register(&mut table);
    held::register(&mut table);
    table
}

/// Direct table lookup in this process.
pub struct InProcess {
    ctx: Arc<EngineCtx>,
    table: HashMap<&'static str, Handler>,
}

impl InProcess {
    /// Serve a context the shell also shares with the background jobs.
    pub(crate) fn shared(ctx: Arc<EngineCtx>) -> Self {
        Self {
            ctx,
            table: method_table(),
        }
    }
}

impl EngineTransport for InProcess {
    fn call(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        let handler = self
            .table
            .get(method)
            .ok_or_else(|| EngineError::UnknownMethod(method.to_string()))?;
        handler(self.ctx.as_ref(), params)
    }
}

/// What the shell manages and the commands call. Cheap to clone out a
/// transport handle for a blocking thread.
pub struct Engine {
    transport: Arc<dyn EngineTransport>,
}

impl Engine {
    pub fn new(transport: Arc<dyn EngineTransport>) -> Self {
        Self { transport }
    }

    pub fn transport(&self) -> Arc<dyn EngineTransport> {
        self.transport.clone()
    }
}

/// The forwarder every command uses: run the engine call on the blocking pool
/// (handlers block on SQLite) and hand back the engine's error string unchanged.
pub async fn forward(
    engine: &Engine,
    method: &'static str,
    params: Value,
) -> Result<Value, String> {
    let transport = engine.transport();
    tokio::task::spawn_blocking(move || transport.call(method, params))
        .await
        .map_err(|e| format!("{method} join: {e}"))?
        .map_err(EngineError::into_message)
}

/// Deserialize a method's params.
pub(crate) fn parse<P: serde::de::DeserializeOwned>(
    method: &str,
    params: Value,
) -> Result<P, EngineError> {
    serde_json::from_value(params).map_err(|e| EngineError::BadParams {
        method: method.to_string(),
        detail: e.to_string(),
    })
}

/// Serialize a handler result; a handler's own `String` error passes through
/// unchanged.
pub(crate) fn finish<T: serde::Serialize>(result: Result<T, String>) -> Result<Value, EngineError> {
    let value = result.map_err(EngineError::Failed)?;
    serde_json::to_value(value).map_err(|e| EngineError::Failed(format!("serialize result: {e}")))
}

#[cfg(test)]
mod accounts_tests;
#[cfg(test)]
mod agents_tests;
#[cfg(test)]
mod approvals_tests;
#[cfg(test)]
mod drafts_tests;
#[cfg(test)]
mod lock_tests;
#[cfg(test)]
mod maintenance_tests;
#[cfg(test)]
mod move8_tests;
#[cfg(test)]
mod mutation_tests;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod workspace_tests;

#[cfg(test)]
mod creds_tests;

#[cfg(test)]
mod rekey_drain_tests;
