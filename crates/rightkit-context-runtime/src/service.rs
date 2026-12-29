//! Console-free Windows entrypoint for the installed resident service. No shell wrapper or
//! visible console host sits between its lifecycle owner and the resident service.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use rightkit_repo_graph::{CancellationToken, NativeService, Operation, ServiceConfig};

mod resident_blueprint;
use resident_blueprint::{
    build_info, drain_resident_repositories, ledger_status_json, stop_resident_blueprint,
    supervisor_stage, wait_for_thread_exit,
};
pub(crate) use resident_blueprint::{
    emit_lifecycle, install_resident_store, open_installed_lexical_store, open_installed_store,
    release_resident_store, replace_resident_store, resident_blueprint_service,
    resident_service_id, resident_store, resident_store_for_db, runtime_from_installed_exe,
};
pub use resident_blueprint::{
    install_lifecycle_control, installed_binding_projection, lifecycle_control,
    resident_blueprint_status, start_endpoint, start_resident_blueprint, start_resident_engine,
};

const RESIDENT_SUPERVISOR_STOP_TIMEOUT: Duration = Duration::from_secs(5);

struct BackgroundCancellationEpoch {
    blueprint: CancellationToken,
    ledger: tokio_util::sync::CancellationToken,
}

impl BackgroundCancellationEpoch {
    fn fresh() -> Self {
        Self {
            blueprint: CancellationToken::new(),
            ledger: tokio_util::sync::CancellationToken::new(),
        }
    }
}

#[derive(Clone)]
pub struct LifecycleControl {
    admission_open: Arc<AtomicBool>,
    background_authority: Arc<AtomicBool>,
    shutdown_requested: Arc<AtomicBool>,
    background_cancellation: Arc<Mutex<BackgroundCancellationEpoch>>,
    shutdown_cancellation: tokio_util::sync::CancellationToken,
    command: Arc<Mutex<Option<String>>>,
    failure: Arc<Mutex<Option<String>>>,
    /// Waits that a drain must cut short (see `new_wake`).
    wakes: Arc<Mutex<Vec<crate::wake::Wake>>>,
}

impl Default for LifecycleControl {
    fn default() -> Self {
        Self {
            admission_open: Arc::new(AtomicBool::new(true)),
            background_authority: Arc::new(AtomicBool::new(false)),
            shutdown_requested: Arc::new(AtomicBool::new(false)),
            background_cancellation: Arc::new(Mutex::new(BackgroundCancellationEpoch::fresh())),
            shutdown_cancellation: tokio_util::sync::CancellationToken::new(),
            command: Arc::new(Mutex::new(None)),
            failure: Arc::new(Mutex::new(None)),
            wakes: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl LifecycleControl {
    /// A wait that `request_drain` closes, so a loop blocked on it stops at once instead of
    /// waiting out its backstop. Already closed when the drain has begun.
    pub(crate) fn new_wake(&self) -> crate::wake::Wake {
        let wake = crate::wake::Wake::new();
        if let Ok(mut wakes) = self.wakes.lock() {
            // Drop wakes whose loop has ended (only this list still holds them).
            wakes.retain(|held| held.is_shared());
            wakes.push(wake.clone());
        }
        if self.shutdown_requested() {
            wake.close();
        }
        wake
    }

    pub fn admission_open(&self) -> bool {
        self.admission_open.load(Ordering::Acquire)
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested.load(Ordering::Acquire)
    }

    /// Descendant work observes engine drain without owning engine lifetime.
    pub(crate) fn cancellation_token(&self) -> tokio_util::sync::CancellationToken {
        self.shutdown_cancellation.child_token()
    }

    /// Background work (watcher, refresh, indexers) is authorized for the
    /// whole life of the resident and drains only with the engine.
    pub fn background_authority_open(&self) -> bool {
        if self.background_cancellation.is_poisoned() {
            self.background_authority.store(false, Ordering::Release);
            return false;
        }
        self.background_authority.load(Ordering::Acquire)
    }

    pub(crate) fn background_cancellation_token(&self) -> tokio_util::sync::CancellationToken {
        self.background_cancellation
            .lock()
            .map(|epoch| epoch.ledger.child_token())
            .unwrap_or_else(|_| {
                let token = tokio_util::sync::CancellationToken::new();
                token.cancel();
                token
            })
    }

    pub(crate) fn background_blueprint_cancellation_token(&self) -> CancellationToken {
        self.background_cancellation
            .lock()
            .map(|epoch| epoch.blueprint.clone())
            .unwrap_or_else(|_| {
                let token = CancellationToken::new();
                token.cancel();
                token
            })
    }

    pub fn grant_background(&self, reason: &str) {
        if self.shutdown_requested() {
            return;
        }
        let Ok(mut token) = self.background_cancellation.lock() else {
            self.background_authority.store(false, Ordering::Release);
            return;
        };
        if self.shutdown_requested() {
            return;
        }
        let was_open = self.background_authority.load(Ordering::Acquire);
        if !was_open {
            *token = BackgroundCancellationEpoch::fresh();
            self.background_authority.store(true, Ordering::Release);
            emit_lifecycle("background_authority_granted", Some(reason));
            drop(token);
            self.notify_wakes();
        }
    }

    pub fn drain_background(&self, reason: &str) {
        let Ok(token) = self.background_cancellation.lock() else {
            self.background_authority.store(false, Ordering::Release);
            return;
        };
        let was_open = self.background_authority.swap(false, Ordering::AcqRel);
        if was_open {
            token.blueprint.cancel();
            token.ledger.cancel();
            emit_lifecycle("background_authority_drained", Some(reason));
            drop(token);
            self.notify_wakes();
        }
    }

    /// Signals every registered wait that authority changed, so it re-evaluates now.
    fn notify_wakes(&self) {
        if let Ok(wakes) = self.wakes.lock() {
            for wake in wakes.iter() {
                wake.notify();
            }
        }
    }

    pub fn request_drain(&self, command: Option<&str>) {
        if let Some(command) = command {
            if let Ok(mut current) = self.command.lock() {
                if current.is_none() {
                    *current = Some(command.to_string());
                }
            }
        }
        self.admission_open.store(false, Ordering::Release);
        let first_drain = !self.shutdown_requested.swap(true, Ordering::AcqRel);
        match self.background_cancellation.lock() {
            Ok(token) => {
                self.background_authority.store(false, Ordering::Release);
                token.blueprint.cancel();
                token.ledger.cancel();
            }
            Err(_) => self.background_authority.store(false, Ordering::Release),
        }
        self.shutdown_cancellation.cancel();
        if let Ok(wakes) = self.wakes.lock() {
            for wake in wakes.iter() {
                wake.close();
            }
        }
        if first_drain {
            let reason = self
                .command()
                .or_else(|| self.failure())
                .unwrap_or_else(|| "unspecified".to_string());
            emit_lifecycle("drain_requested", Some(&reason));
        }
    }

    pub fn fail(&self, reason: impl Into<String>) {
        if let Ok(mut failure) = self.failure.lock() {
            if failure.is_none() {
                *failure = Some(reason.into());
            }
        }
        self.request_drain(None);
    }

    pub fn failure(&self) -> Option<String> {
        self.failure.lock().ok().and_then(|value| value.clone())
    }

    pub fn command(&self) -> Option<String> {
        self.command.lock().ok().and_then(|value| value.clone())
    }
}

static LIFECYCLE_CONTROL: OnceLock<RwLock<LifecycleControl>> = OnceLock::new();
static RESIDENT_ENGINE_ACTIVE: AtomicBool = AtomicBool::new(false);

const RESIDENT_SNAPSHOT_MAX_BYTES: u64 = 512 * 1024 * 1024;

const RESIDENT_SNAPSHOT_INTERVAL_MS: u64 = 5_000;

const RESIDENT_HEALTHY_SNAPSHOT_INTERVAL_MS: u64 = 30_000;

const RESIDENT_REFRESH_DEFERRED: &str = "blueprint_incremental_deferred_memory_budget";

struct ResidentRepo {
    root: String,
    service: Arc<NativeService>,
    generation_id: String,
    generation_complete: bool,
    rebuild_due: bool,
}

impl ResidentRepo {
    fn watched(&self) -> bool {
        !self.rebuild_due && self.service.status() == ServiceStatus::Running
    }
}

struct ResidentBlueprintState {
    repos: Vec<ResidentRepo>,
    enrolled_repo_count: u64,
    registry_error: Option<String>,
    cancellation: CancellationToken,
    build_failures: std::collections::HashMap<String, (u32, Instant)>,
    build_failure_reasons: std::collections::HashMap<String, String>,
    oversized: std::collections::HashMap<String, (u64, String)>,
    skipped_roots: std::collections::BTreeMap<String, String>,
    initialization_completed: bool,
    supervisor_stage: Arc<Mutex<String>>,
    watcher_panics: u64,
    last_watcher_panic: Option<String>,
}

/// On-disk Blueprint retry memory (#435). A relaunch used to forget every failing and
/// over-limit root, so each start repeated a full read and digest of each one. Wall-clock times
/// are stored because `Instant` does not survive the process.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct BlueprintRetryRecord {
    #[serde(default)]
    build_failures: std::collections::BTreeMap<String, RetryFailureRecord>,
    #[serde(default)]
    oversized: std::collections::BTreeMap<String, OversizedRecord>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RetryFailureRecord {
    attempts: u32,
    last_failure_unix_ms: u64,
    #[serde(default, rename = "reasonV1")]
    reason: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct OversizedRecord {
    limit: u64,
    reason: String,
}

type RetryMaps = (
    std::collections::HashMap<String, (u32, Instant)>,
    std::collections::HashMap<String, String>,
    std::collections::HashMap<String, (u64, String)>,
);

struct ResidentBlueprint {
    state: Arc<Mutex<ResidentBlueprintState>>,
    lifecycle: LifecycleControl,
    supervisor: Option<std::thread::JoinHandle<()>>,
    ledger_supervisor: Option<std::thread::JoinHandle<()>>,
}

static RESIDENT_BLUEPRINT: OnceLock<Mutex<Option<ResidentBlueprint>>> = OnceLock::new();

const RESIDENT_SUPERVISE_MIN: Duration = Duration::from_millis(250);
const RESIDENT_SUPERVISE_MAX: Duration = Duration::from_secs(1);
/// Safety net: a full registry reconcile runs at least this often.
const RESIDENT_RECONCILE_MAX: Duration = Duration::from_secs(60);

/// First wait after a watcher panic; each consecutive panic doubles it up to the cap.
const RESIDENT_PANIC_BACKOFF_MIN: Duration = Duration::from_secs(1);
const RESIDENT_PANIC_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// A pass that ran this long before panicking starts a fresh backoff streak.
const RESIDENT_PANIC_STREAK_RESET: Duration = Duration::from_secs(60);

/// Resident Ledger maintenance cadence: the persisted document projection is
/// reconciled in the background under the same `background_authority_open`
/// gate as watcher work — never inside a retrieval request. Five minutes is
/// the maintenance interval; a faster discovery path stays available through
/// the explicit `ledger sync` operation.
const LEDGER_MAINTENANCE_INTERVAL: Duration = Duration::from_secs(300);

const LEDGER_OWNER_RETRY_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Default, Clone)]
struct LedgerPassState {
    last_attempt_ms: Option<i64>,
    last_run_ms: Option<i64>,
    last_error: Option<String>,
    last_skip: Option<String>,
    maintained: u32,
    failed: u32,
}

#[derive(Default, Clone)]
struct LedgerPasses {
    documents: LedgerPassState,
    history: LedgerPassState,
}

static LEDGER_PASSES: OnceLock<Mutex<LedgerPasses>> = OnceLock::new();

impl Drop for ResidentBlueprint {
    fn drop(&mut self) {
        if let Err(error) = self.stop_bounded(RESIDENT_SUPERVISOR_STOP_TIMEOUT) {
            stderr_line!("resident Blueprint stop failed: {error}");
        }
    }
}

impl ResidentBlueprint {
    fn stop_bounded(&mut self, timeout: Duration) -> Result<(), String> {
        if let Ok(state) = self.state.lock() {
            state.cancellation.cancel();
        }
        self.lifecycle.request_drain(Some("resident_runtime_exit"));
        if let Some(supervisor) = self.supervisor.as_ref() {
            if !wait_for_thread_exit(supervisor, timeout) {
                let stage = match self.state.lock() {
                    Ok(state) => supervisor_stage(&state.supervisor_stage),
                    Err(_) => "state_unavailable".to_owned(),
                };
                crate::lifecycle_log::emit(serde_json::json!({
                    "event": "resident_blueprint_supervisor_stop_timeout",
                    "stage": stage,
                    "timeoutMs": timeout.as_millis() as u64,
                }));
                return Err(format!(
                    "resident Blueprint supervisor drain timeout; singleton retained (supervisor stage at timeout: {stage})"
                ));
            }
        }
        if let Some(supervisor) = self.supervisor.take() {
            supervisor
                .join()
                .map_err(|_| "resident Blueprint supervisor panicked while draining".to_string())?;
        }
        if let Some(ledger) = self.ledger_supervisor.as_ref() {
            if !wait_for_thread_exit(ledger, timeout) {
                crate::lifecycle_log::emit(serde_json::json!({
                    "event": "resident_ledger_maintenance_stop_timeout",
                    "timeoutMs": timeout.as_millis() as u64,
                }));
                return Err(
                    "resident Ledger maintenance drain timeout; singleton retained".to_owned(),
                );
            }
        }
        if let Some(ledger) = self.ledger_supervisor.take() {
            ledger
                .join()
                .map_err(|_| "resident Ledger maintenance panicked while draining".to_string())?;
        }
        drain_resident_repositories(&self.state);
        Ok(())
    }
}

struct ResidentEngineClaim;

impl ResidentEngineClaim {
    fn acquire() -> Result<Self, String> {
        RESIDENT_ENGINE_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self)
            .map_err(|_| "membrane_resident_already_active".to_string())
    }
}

impl Drop for ResidentEngineClaim {
    fn drop(&mut self) {
        RESIDENT_ENGINE_ACTIVE.store(false, Ordering::Release);
    }
}

/// OS-backed owner for the installed resident engine, held through `rightkit-fs`.  The lock is
/// acquired before any store, embedder, watcher, or listener initialization.  A contender fails
/// closed instead of selecting another port/store.  The OS drops the lock if the process dies;
/// the owner record (pid, host, label) lives in the sibling `membrane-engine.lock.owner`.
pub(crate) struct EngineOwner {
    _lock: rightkit_fs::lock::FileLock,
}

impl EngineOwner {
    pub(crate) fn acquire(runtime: &Runtime) -> Result<Self, String> {
        Self::acquire_waiting(runtime, Duration::ZERO)
    }

    /// Like `acquire`, but a busy lock is retried for up to `wait` before failing closed.
    pub(crate) fn acquire_waiting(runtime: &Runtime, wait: Duration) -> Result<Self, String> {
        std::fs::create_dir_all(&runtime.workspace_root)
            .map_err(|error| format!("create resident state root: {error}"))?;
        let state_root = std::fs::canonicalize(&runtime.workspace_root)
            .map_err(|error| format!("canonicalize resident state root: {error}"))?;
        let path = state_root.join("tools/.cache/memory/membrane-engine.lock");
        let parent = path
            .parent()
            .ok_or_else(|| "resident owner lock has no parent".to_string())?;
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create resident owner lock directory: {error}"))?;
        let options = rightkit_fs::lock::LockOptions::wait(wait).labeled("membrane-engine");
        let lock =
            rightkit_fs::lock::FileLock::acquire(&path, &options).map_err(|error| match error {
                rightkit_fs::FsError::Locked { .. } | rightkit_fs::FsError::LockTimeout { .. } => {
                    emit_lifecycle("owner_contended", Some("owner_lock_held"));
                    format!("membrane_engine_already_owned: {error}")
                }
                other => format!("open resident owner lock {}: {other}", path.display()),
            })?;
        emit_lifecycle("owner_acquired", Some("resident_engine"));
        Ok(Self { _lock: lock })
    }
}

impl Drop for EngineOwner {
    fn drop(&mut self) {
        emit_lifecycle("owner_released", Some("resident_engine"));
    }
}

static RESIDENT_STORE: RwLock<Option<crate::MemoryStore>> = RwLock::new(None);

/// The resident's paths: its state root, the Cortex database inside it, and where the binary
/// was found (`Helpers/` in an installed the host app).
pub(crate) struct Runtime {
    pub(crate) workspace_root: PathBuf,
    pub(crate) db: PathBuf,
    pub(crate) stable_current: Option<PathBuf>,
    pub(crate) version_root: Option<PathBuf>,
}

// Installed ownership lasts until OS process exit, including any blocking
// tasks left behind by Tokio shutdown_timeout. Never unlock beneath a writer.
static INSTALLED_ENGINE_OWNER: OnceLock<EngineOwner> = OnceLock::new();
static RESIDENT_SERVICE_ID: OnceLock<String> = OnceLock::new();

/// What `membrane serve` holds for the life of the resident: the identity claim, the
/// environment the engine reads, the Blueprint supervisor, and the lifecycle control that
/// drains them. The owner lock lives in a process-wide static and is released at process exit.
pub struct ResidentEngine {
    pub db: PathBuf,
    pub state_root: PathBuf,
    pub started: Instant,
    pub identity: crate::installation_identity::InstallationIdentity,
    pub claim: crate::installation_identity::StartupClaim,
    lifecycle: LifecycleControl,
    _claim: ResidentEngineClaim,
}

impl ResidentEngine {
    pub fn lifecycle(&self) -> LifecycleControl {
        self.lifecycle.clone()
    }

    /// Drain background work and stop the Blueprint supervisor. The owner lock is released at
    /// process exit.
    pub fn stop(&self, reason: &str) -> Result<(), String> {
        self.lifecycle.request_drain(Some(reason));
        stop_resident_blueprint()?;
        emit_lifecycle("engine_stopped", Some("resident_engine"));
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Resident endpoint (C3)
// ---------------------------------------------------------------------------

const ENDPOINT_RANK: u8 = 10;

/// A running endpoint. Dropping it releases the socket or pipe and removes
/// the discovery record.
pub struct Endpoint {
    hosted: rightkit_daemon::Hosted,
}

impl Endpoint {
    /// Socket path (Mac) or pipe name (Windows) the endpoint is bound to,
    /// for `resident.json`.
    pub fn endpoint(&self) -> String {
        self.hosted.record().endpoint.clone()
    }

    pub fn shutdown(&self) {
        self.hosted.shutdown();
    }

    /// Block until the endpoint released, or the timeout passes.
    pub fn wait_released(&self, timeout: Duration) -> bool {
        self.hosted.wait_released(timeout)
    }
}

struct EndpointHandler;

impl rightkit_daemon::Handler for EndpointHandler {
    fn call(
        &self,
        _cx: &rightkit_daemon::CallContext,
        method: &str,
        params: &serde_json::Value,
        _emit: &rightkit_daemon::Emit,
    ) -> Result<serde_json::Value, rightkit_daemon::ServiceError> {
        let answer = self.answer(method, params);
        serde_json::to_value(answer).map_err(|error| {
            rightkit_daemon::ServiceError::new("internal_error", error.to_string())
        })
    }
}

impl EndpointHandler {
    fn answer(
        &self,
        method: &str,
        params: &serde_json::Value,
    ) -> rightkit_context_protocol::ResidentAnswerV1 {
        use rightkit_context_protocol::{ResidentAnswerV1, ResidentOp, ResidentRequestV1};
        let request: ResidentRequestV1 = match serde_json::from_value(params.clone()) {
            Ok(request) => request,
            Err(error) => {
                return ResidentAnswerV1::failure("bad_request", error.to_string(), false);
            }
        };
        if request.v != rightkit_context_protocol::RESIDENT_ENDPOINT_VERSION {
            return ResidentAnswerV1::failure(
                "version_unsupported",
                "unsupported request version",
                false,
            );
        }
        if request.op.as_str() != method {
            return ResidentAnswerV1::failure("bad_request", "op does not match method", false);
        }
        if !lifecycle_control().admission_open() {
            return ResidentAnswerV1::failure("draining", "resident is shutting down", true);
        }
        if request.op == ResidentOp::Embed {
            return Self::embed(request.args);
        }
        let Some(store) = resident_store() else {
            return ResidentAnswerV1::failure("starting", "the memory store is not open yet", true);
        };
        let args = request.args;
        match request.op {
            ResidentOp::Pull => Self::fold_pull_answer(crate::cli::op_pull(&args)),
            ResidentOp::Blueprint => Self::blueprint(&args),
            ResidentOp::Push => Self::push(&store, &args),
            ResidentOp::Status => ResidentAnswerV1::success(Self::status(&store)),
            ResidentOp::Hook => ResidentAnswerV1::success(crate::hook::run_hook_payload(args)),
            ResidentOp::MemorySearch => Self::fold(crate::cli::op_memory_search(&store, &args)),
            ResidentOp::MemoryDelete => Self::fold(crate::cli::op_memory_delete(&store, &args)),
            ResidentOp::AdaptOperator => Self::status_envelope(
                crate::adapt_service::operator_response(&store, &args.to_string()),
            ),
            ResidentOp::AdaptObservation => Self::status_envelope(
                crate::serve::observation_body_response(&store, &args.to_string()),
            ),
            ResidentOp::TranscriptTip => {
                Self::status_envelope(crate::adapt_observations::session_transcript::tip_response(
                    &store,
                    &args.to_string(),
                ))
            }
            ResidentOp::Embed => Self::embed(args),
        }
    }

    fn embed(args: serde_json::Value) -> rightkit_context_protocol::ResidentAnswerV1 {
        use rightkit_context_protocol::{
            EmbedArgs, EmbedDataV1, EmbedRole, ResidentAnswerV1, EMBED_MAX_TEXTS,
            EMBED_MAX_TEXT_BYTES,
        };
        let args: EmbedArgs = match serde_json::from_value(args) {
            Ok(args) => args,
            Err(error) => {
                return ResidentAnswerV1::failure("bad_request", error.to_string(), false);
            }
        };
        if args.texts.is_empty()
            || args.texts.len() > EMBED_MAX_TEXTS
            || args
                .texts
                .iter()
                .any(|text| text.is_empty() || text.len() > EMBED_MAX_TEXT_BYTES)
        {
            return ResidentAnswerV1::failure(
                "bad_request",
                "embed takes 1 to 32 texts of 1 to 8192 bytes",
                false,
            );
        }
        let query = args.role == EmbedRole::Query;
        match crate::resident_model::embed_for_client(&args.texts, query, args.load) {
            Ok((pipeline, vectors)) => {
                match serde_json::to_value(EmbedDataV1 { pipeline, vectors }) {
                    Ok(data) => ResidentAnswerV1::success(data),
                    Err(error) => {
                        ResidentAnswerV1::failure("operation_failed", error.to_string(), false)
                    }
                }
            }
            Err((code, message, retryable)) => ResidentAnswerV1::failure(code, message, retryable),
        }
    }

    fn status_envelope(answer: (u16, String)) -> rightkit_context_protocol::ResidentAnswerV1 {
        let (status, text) = answer;
        let body = match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => value,
            Err(_) => serde_json::Value::String(text),
        };
        rightkit_context_protocol::ResidentAnswerV1::success(
            serde_json::json!({"status": status, "body": body}),
        )
    }

    fn blueprint(args: &serde_json::Value) -> rightkit_context_protocol::ResidentAnswerV1 {
        use rightkit_context_protocol::ResidentAnswerV1;
        // Every path this op takes, by its text, before anything below looks at one.
        let text = |name: &str| args.get(name).and_then(serde_json::Value::as_str);
        let query = |index: usize| {
            args.get("query")
                .and_then(|query| query.get(index))
                .and_then(serde_json::Value::as_str)
        };
        let checked_file = query(1).filter(|_| query(0) == Some("check"));
        if [text("cwd"), text("file"), checked_file]
            .into_iter()
            .flatten()
            .any(|path| !crate::outside_path::accepted(path))
        {
            return ResidentAnswerV1::failure("bad_request", crate::outside_path::REFUSED, false);
        }
        crate::blueprint_wire::note_change(args);
        if let Some(checked) = crate::sensor_hub::resident_check(args) {
            return Self::fold(checked);
        }
        let writes = args
            .get("query")
            .and_then(serde_json::Value::as_array)
            .and_then(|query| query.first())
            .and_then(serde_json::Value::as_str)
            .is_some_and(|verb| verb == "build" || verb == "refresh");
        let size_check = args.get("sizeCheck").and_then(serde_json::Value::as_bool) == Some(true);
        if writes && size_check {
            if let Some(cwd) = args.get("cwd").and_then(serde_json::Value::as_str) {
                let mut config = rightkit_repo_graph::watch::SnapshotConfig::new(cwd);
                config.max_bytes = RESIDENT_SNAPSHOT_MAX_BYTES;
                match rightkit_repo_graph::watch::check_limits(
                    &config,
                    &rightkit_repo_graph::CancellationToken::new(),
                ) {
                    Ok(()) => {}
                    Err(rightkit_repo_graph::watch::SnapshotError::Limit {
                        kind,
                        actual,
                        limit,
                    }) => {
                        return ResidentAnswerV1::failure(
                            "over_snapshot_limit",
                            format!(
                                "over_snapshot_limit: {kind} (actual {actual}, limit {limit}); not built"
                            ),
                            false,
                        );
                    }
                    Err(error) => {
                        return ResidentAnswerV1::failure(
                            "operation_failed",
                            error.to_string(),
                            false,
                        );
                    }
                }
            }
        }
        let answer = crate::sensor_hub::observe_blueprint(args, crate::cli::op_blueprint(args));
        let wants_identity =
            args.get("servedBy").and_then(serde_json::Value::as_bool) == Some(true);
        Self::fold(answer.map(|mut data| {
            if wants_identity {
                if let serde_json::Value::Object(fields) = &mut data {
                    fields.insert(
                        "servedBy".into(),
                        crate::release_identity::engine_identity("resident"),
                    );
                }
            }
            data
        }))
    }

    fn fold(
        result: Result<serde_json::Value, String>,
    ) -> rightkit_context_protocol::ResidentAnswerV1 {
        use rightkit_context_protocol::ResidentAnswerV1;
        match result {
            Ok(data) => ResidentAnswerV1::success(data),
            Err(error) => ResidentAnswerV1::failure("operation_failed", error, false),
        }
    }

    fn fold_pull_answer(
        result: Result<serde_json::Value, String>,
    ) -> rightkit_context_protocol::ResidentAnswerV1 {
        match result {
            Err(error) if error.starts_with(crate::authorization::PULL_REFUSAL_PREFIX) => {
                rightkit_context_protocol::ResidentAnswerV1::failure(
                    crate::authorization::PULL_REFUSAL_CODE,
                    error,
                    false,
                )
            }
            other => Self::fold(other),
        }
    }

    fn push(
        store: &crate::MemoryStore,
        args: &serde_json::Value,
    ) -> rightkit_context_protocol::ResidentAnswerV1 {
        use rightkit_context_protocol::ResidentAnswerV1;
        let Some(request) = args.as_object() else {
            return ResidentAnswerV1::failure("bad_request", "push args must be an object", false);
        };
        let (status, body) = crate::serve::explicit_memory_response(
            store,
            rightkit_context_protocol::explicit::ExplicitOperation::Remember,
            request,
        );
        if (200..300).contains(&status) {
            ResidentAnswerV1::success(body)
        } else {
            let text = |key: &str| {
                body.get(key)
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            };
            ResidentAnswerV1::failure(
                &text("code").unwrap_or_else(|| format!("http_{status}")),
                text("error").unwrap_or_else(|| "memory write refused".into()),
                status >= 500,
            )
        }
    }

    fn status(store: &crate::MemoryStore) -> serde_json::Value {
        serde_json::json!({
            "running": true,
            "pid": std::process::id(),
            "build": build_info(),
            "blueprint": resident_blueprint_status(),
            "ledger": ledger_status_json(),
            "embedderDim": store.embedder_dim(),
            "model": crate::resident_model::status().to_json(),
            "background": lifecycle_control().background_authority_open(),
        })
    }
}

#[cfg(test)]
mod embed_endpoint_tests {
    use super::*;
    use rightkit_context_protocol::{ResidentOp, ResidentRequestV1, EMBED_MAX_TEXTS};

    fn code(args: serde_json::Value) -> String {
        let request = ResidentRequestV1::new(ResidentOp::Embed, args);
        let params = serde_json::to_value(request).unwrap();
        let answer = EndpointHandler.answer("embed", &params);
        assert!(!answer.ok);
        answer.error.unwrap().code
    }

    #[test]
    fn out_of_bounds_is_refused_and_no_model_answers_without_waiting() {
        let many = vec!["a"; EMBED_MAX_TEXTS + 1];
        let long = "a".repeat(9000);
        for texts in [
            serde_json::json!([]),
            serde_json::json!(many),
            serde_json::json!([long]),
        ] {
            assert_eq!(
                code(serde_json::json!({"role": "query", "texts": texts})),
                "bad_request"
            );
        }
        let answered = code(serde_json::json!({"role": "query", "texts": ["tax"]}));
        assert!(answered.starts_with("embed_"), "{answered}");
    }
}
