//! EngineSupervisor: the shell's handle on the engine sidecar.
//!
//! The process, its framing and its recovery belong to `rightkit-job-queue`'s
//! `EngineSupervisor`: spawn, `hello` with `contract_version`, bounded restart
//! with backoff, snapshot replay into every replacement engine, an RPC timeout
//! that kills a wedged engine, `frame_too_large` instead of a child kill, and
//! lifecycle events. This file is the app's facade over it:
//!
//! - typed calls: `call` takes an `EngineRequest`, waits as long as that request
//!   may take (`runs_long`) and decodes the reply; engine and supervisor failures
//!   arrive as the app's `EngineError` codes (`down`, `not_ready`, `timeout`,
//!   `engine_restarting`, ...);
//! - the four snapshots (`Init`, `SetSettings`, `ReplaceEntitlements`,
//!   `ReplaceAuthState`) are registered with `set_snapshot`, so the supervisor
//!   replays the newest of each, `Init` first, as the handshake of every new
//!   engine; the engine is not spawned until `Init` is known, so `Ready` means
//!   the engine is built;
//! - `subscribe()` / `subscribe_lifecycle()` re-publish engine events and
//!   lifecycle transitions as tokio broadcast channels for the UI bridge
//!   (`commands_stream`, the event forwarders). RightKit has no
//!   snapshot-atomic stream for that yet.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use parking_lot::Mutex as PMutex;
use rightkit_job_queue::{
    CallOptions, EngineSupervisor as Supervisor, InitialFailure, Lifecycle, OwnedCommand,
    ProgressDeadline, RestartMode, RestartPolicy, SupervisorConfig,
};
use serde_json::Value;
use tokio::sync::broadcast;

use rightkit_ingest_protocol::{
    AuthStateSnapshot, EngineError, EngineEvent, EngineRequest, EntitlementsSnapshot, InitPayload,
    Settings, ENGINE_CONTRACT_VERSION, ENGINE_FRAME_LIMIT,
};

use crate::engine_supervisor_frames::{
    cap_log_line, decode_event, decode_unsolicited, lifecycle_event, map_error, ErrorContext,
};

/// How long a request waits for a booting or recovering engine. A cold first
/// launch (code-signature check, model probing) can take a while; a request made
/// in that window must wait, not fail. `Down` still returns at once.
const CALL_READY_TIMEOUT: Duration = Duration::from_secs(30);

/// App-quit termination: TERM to the engine's whole process group first, then
/// KILL once this grace expires (Windows: job terminate immediately). The engine
/// can be wedged inside yt-dlp/ffmpeg, so the grace stays short.
const SHUTDOWN_GRACE: Duration = Duration::from_millis(1500);

/// Default bound on a single `call()`. A wedged engine (yt-dlp hang, worker
/// panic without process exit) must not block the Tauri command thread forever.
/// Extraction runs on the engine's own worker thread and streams progress via
/// events; the calls that cross this path are fast-return, so the bound is
/// generous, not tight.
const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(120);

/// A `runs_long` call gives up when neither its response nor a progress event of its
/// own request (a model-store progress or error event, tagged with the request
/// id by the engine) has arrived for this long. A backstop only: the model
/// download client already bounds connect (30s), response headers (60s) and each
/// read (120s), so a healthy download reports far more often than this.
const LONG_CALL_INACTIVITY: Duration = Duration::from_secs(10 * 60);

/// Shell-visible engine lifecycle (Booting / Ready / Recovering / Down): what
/// React and tests key UI and banners off. `Recovering` covers the window
/// between an unexpected exit and the replacement reaching `Ready`.
pub use rightkit_job_queue::Lifecycle as EngineLifecycleState;

/// Broadcast payload for `subscribe_lifecycle()`. Carries enough diagnostics
/// that a terminal `Down` is debuggable without a debugger attached: which
/// generation/attempt it was, how many restarts happened in the current rolling
/// window, and (when known) why the previous child exited.
#[derive(Debug, Clone, serde::Serialize)]
pub struct EngineLifecycleEvent {
    pub state: EngineLifecycleState,
    pub generation: u64,
    pub attempt: u32,
    pub restart_count_window: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_exit_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_ms: Option<u64>,
    pub message: String,
}

const KEY_INIT: &str = "init";
const KEY_SETTINGS: &str = "settings";
const KEY_ENTITLEMENTS: &str = "entitlements";
const KEY_AUTH: &str = "auth";

/// Snapshots set before `Init`: registered right after it, so the replay order
/// is always `Init` first (the engine refuses a snapshot before `Init`).
#[derive(Default)]
struct Snapshots {
    init_registered: bool,
    pending: Vec<(&'static str, String, Value)>,
}

/// Owns the sidecar process (through RightKit) and the app's view of it.
pub struct EngineSupervisor {
    sup: Supervisor,
    events: broadcast::Sender<EngineEvent>,
    lifecycle_tx: broadcast::Sender<EngineLifecycleEvent>,
    restart_enabled: bool,
    shutting_down: Arc<AtomicBool>,
    snapshots: PMutex<Snapshots>,
}

impl EngineSupervisor {
    /// The one constructor. It returns at once, so the shell never blocks on
    /// building the `Init` payload (keyring read, auth snapshot): the engine is
    /// spawned when `set_init` is called, and `call()` waits for `Ready`. The
    /// restart policy is the owner's `RestartPolicy` (its `Default` is the
    /// crash-recovery plan: 3 restarts per rolling 60 s, backoff 250 ms to 5 s).
    ///
    /// `data_dir` is the absolute data root the engine pins before it opens its log and crash
    /// folders (`--data-dir`); a test passes its isolated root, the shell passes `None`.
    pub fn start_awaiting_init(
        binary: String,
        restart_policy: RestartPolicy,
        data_dir: Option<std::path::PathBuf>,
    ) -> Result<Self, String> {
        let policy = restart_policy;
        let restart_enabled = policy.mode() == RestartMode::Automatic;
        let config = SupervisorConfig::new(
            rightkit_ingest_protocol::host::host().engine_name,
            move || {
                let mut command = OwnedCommand::new(&binary);
                if let Some(dir) = &data_dir {
                    command.command_mut().arg("--data-dir").arg(dir);
                }
                Ok(command)
            },
        )
        // `Ready` means the engine is built: nothing is spawned before `Init` is registered.
        .defer_first_start(KEY_INIT)
        .with_restart(policy)
        .with_initial_failure(InitialFailure::Terminal)
        .with_ready_wait(CALL_READY_TIMEOUT)
        .with_rpc_timeout(rpc_timeout())
        .with_frame_limit(ENGINE_FRAME_LIMIT)
        .with_shutdown_grace(SHUTDOWN_GRACE)
        .require_contract_version(ENGINE_CONTRACT_VERSION)
        .with_mandatory_contract_check()
        .with_protocol_error_sink(|error| {
            tracing::warn!(
                target: "rightkit_ingest_tauri::supervisor",
                error = %error.message,
                "bad frame on engine stdout"
            );
        })
        .with_stderr_sink(log_stderr_line);
        let sup = Supervisor::new(config);

        // 1024 capacity: the engine can emit several JobUpdate frames per job and
        // the shell may burst-subscribe several components. `Lagged(n)` just skips
        // frames, the sender stays alive.
        let (events, _events_rx) = broadcast::channel::<EngineEvent>(1024);
        let (lifecycle_tx, _lifecycle_rx) = broadcast::channel::<EngineLifecycleEvent>(64);
        let shutting_down = Arc::new(AtomicBool::new(false));

        // Subscribe before the first boot so no transition or event is missed.
        let frames = sup.subscribe_events();
        let events_tx = events.clone();
        spawn_forwarder("ingest-engine-events", move || {
            for frame in frames {
                if let Some(event) = decode_unsolicited(&frame) {
                    let _ = events_tx.send(event);
                }
            }
        })?;
        let transitions = sup.subscribe_lifecycle();
        let lifecycle_out = lifecycle_tx.clone();
        let stopping = shutting_down.clone();
        spawn_forwarder("ingest-engine-lifecycle", move || {
            for transition in transitions {
                let stopping = stopping.load(Ordering::SeqCst);
                if let Some(event) = lifecycle_event(&transition, stopping, restart_enabled) {
                    let _ = lifecycle_out.send(event);
                }
            }
        })?;

        let supervisor = EngineSupervisor {
            sup,
            events,
            lifecycle_tx,
            restart_enabled,
            shutting_down,
            snapshots: PMutex::new(Snapshots::default()),
        };
        // The boot runs on its own thread and waits for `Init`.
        drop(supervisor.sup.start_background());
        Ok(supervisor)
    }

    /// Synchronous RPC call. Returns the deserialized `result` on `Ok`, or a
    /// structured `EngineError`. Waits for `Ready` up to `CALL_READY_TIMEOUT`,
    /// then for the response up to the RPC timeout
    /// (`DEFAULT_RPC_TIMEOUT`, 120s). A timed-out call treats
    /// the engine as wedged: its process tree is killed and the restart policy
    /// takes over, as for an unexpected crash.
    ///
    /// A request that `runs_long` has no overall deadline: it fails with `timeout`
    /// after `LONG_CALL_INACTIVITY` without a response or a progress event of its
    /// own. The ready wait still applies and an engine that exits mid-call answers
    /// the call.
    pub fn call<T: serde::de::DeserializeOwned>(
        &self,
        request: EngineRequest,
    ) -> Result<T, EngineError> {
        let progress = runs_long(&request).then(|| ProgressDeadline::new(LONG_CALL_INACTIVITY));
        let (method, params) = request
            .to_call()
            .map_err(|e| EngineError::new("encode", format!("encode request: {e}")))?;
        // A request over the frame limit is refused by the owner before a byte is written
        // (`bad_input`); `map_error` keeps the app's `request_too_large` code for it.
        // Progress events of this call (model-store progress) join the app's stream.
        let events = self.events.clone();
        let options = CallOptions {
            on_event: Some(Box::new(move |payload: &Value| {
                if let Some(event) = decode_event(payload) {
                    let _ = events.send(event);
                }
            })),
            ..CallOptions::default()
        };
        let timeout = progress.map_or_else(rpc_timeout, |p| p.idle);
        let result = match progress {
            Some(deadline) => self
                .sup
                .call_with_progress_deadline(&method, params, options, deadline),
            None => self.sup.call_with(&method, params, options),
        };
        match result {
            Ok(value) => serde_json::from_value(value)
                .map_err(|e| EngineError::new("decode", format!("decode result: {e}"))),
            Err(error) => Err(map_error(
                error,
                &ErrorContext {
                    restart_enabled: self.restart_enabled,
                    shutting_down: self.shutting_down.load(Ordering::SeqCst),
                    down: self.sup.lifecycle() == Lifecycle::Down,
                    timeout_secs: timeout.as_secs(),
                },
            )),
        }
    }

    /// Register the `Init` snapshot and let the engine spawn. `Init` is replayed
    /// first into every engine this supervisor starts; a snapshot set before it
    /// is registered right after it.
    pub fn set_init(&self, init: InitPayload) -> Result<(), String> {
        self.snapshot(KEY_INIT, EngineRequest::Init(Box::new(init)))
    }

    /// Latest settings, replayed into every replacement engine. `Err` when the
    /// engine is up but did not take it; while it is not up the snapshot is queued.
    pub fn set_settings(&self, settings: Settings) -> Result<(), String> {
        self.snapshot(KEY_SETTINGS, EngineRequest::SetSettings(settings))
    }

    /// Latest entitlements, replayed into every replacement engine.
    pub fn set_entitlements(&self, snapshot: EntitlementsSnapshot) -> Result<(), String> {
        self.snapshot(
            KEY_ENTITLEMENTS,
            EngineRequest::ReplaceEntitlements(snapshot),
        )
    }

    /// Latest auth state, replayed into every replacement engine.
    pub fn set_auth(&self, snapshot: AuthStateSnapshot) -> Result<(), String> {
        self.snapshot(KEY_AUTH, EngineRequest::ReplaceAuthState(snapshot))
    }

    fn snapshot(&self, key: &'static str, request: EngineRequest) -> Result<(), String> {
        let (method, params) = request.to_call().map_err(|e| format!("encode: {e}"))?;
        let registered = if key == KEY_INIT {
            // Held through the registrations so no other snapshot lands before `Init`.
            let mut state = self.snapshots.lock();
            state.init_registered = true;
            let mut result = self.sup.set_snapshot(key, &method, params);
            for (pending_key, pending_method, pending_params) in std::mem::take(&mut state.pending)
            {
                let next = self
                    .sup
                    .set_snapshot(pending_key, &pending_method, pending_params);
                if result.is_ok() {
                    result = next;
                }
            }
            result
        } else {
            {
                let mut state = self.snapshots.lock();
                if !state.init_registered {
                    state
                        .pending
                        .retain(|(pending_key, ..)| *pending_key != key);
                    state.pending.push((key, method, params));
                    return Ok(());
                }
            }
            self.sup.set_snapshot(key, &method, params)
        };
        registered.map_err(|e| format!("[{}] {}", e.code, e.message))
    }

    /// Subscribe to engine events (JobUpdate, JobKind, model-store progress).
    /// The shell maps these to Tauri's `job://update` / `job://kind` events.
    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.events.subscribe()
    }

    /// Subscribe to shell-visible lifecycle transitions. Separate from
    /// `subscribe()` so lifecycle consumers don't filter job-event noise.
    pub fn subscribe_lifecycle(&self) -> broadcast::Receiver<EngineLifecycleEvent> {
        self.lifecycle_tx.subscribe()
    }

    pub fn lifecycle_state(&self) -> EngineLifecycleState {
        self.sup.lifecycle()
    }

    /// Stop the sidecar and its descendants during app shutdown. The engine can
    /// be blocked inside yt-dlp/ffmpeg while its stdio loop cannot consume a
    /// graceful `shutdown`, so RightKit asks, waits `SHUTDOWN_GRACE`, then kills
    /// the whole tree and waits for it. Never restarts.
    pub fn shutdown(&self) {
        if self.shutting_down.swap(true, Ordering::SeqCst) {
            return;
        }
        self.sup.shutdown();
    }
}

impl Drop for EngineSupervisor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn spawn_forwarder(name: &str, body: impl FnOnce() + Send + 'static) -> Result<(), String> {
    thread::Builder::new()
        .name(name.into())
        .spawn(body)
        .map(drop)
        .map_err(|e| format!("spawn {name}: {e}"))
}

/// Route one engine stderr line through `tracing` (the shell's rotating log;
/// the engine's own log file is `<engine name>.log`) and keep the literal
/// `[<engine name> stderr]` line on the shell's own stderr, which the
/// crash-recovery tests grep. Tracing has no stderr sink, so this `eprintln` is
/// the only stderr copy.
fn log_stderr_line(line: &str) {
    // Scrub the whole line first, then truncate: a credential cut by the cap would no longer
    // match the owner's patterns.
    let scrubbed = rightkit_logs::scrub_text(line.trim());
    let line = cap_log_line(&scrubbed);
    tracing::info!(target: "rightkit_ingest_tauri::engine_stderr", line = %line);
    eprintln!(
        "[{} stderr] {line}",
        rightkit_ingest_protocol::host::host().engine_name
    );
}

/// The RPC bound: always [`DEFAULT_RPC_TIMEOUT`]. No environment variable changes it.
fn rpc_timeout() -> Duration {
    DEFAULT_RPC_TIMEOUT
}

/// Requests that legitimately run for minutes and answer from their own engine
/// thread. The two listings are bounded by the engine itself (yt-dlp 120s; the
/// signed-in browser 180s to start and 60s to list) and queue jobs when they
/// end: at the RPC timeout the user would see a failure and the engine would be
/// killed, with those jobs queued all the same.
fn runs_long(request: &EngineRequest) -> bool {
    matches!(
        request,
        EngineRequest::SubmitPlaylist { .. }
            | EngineRequest::SubmitProfileImages { .. }
            | EngineRequest::PreparePlayback { .. }
            | EngineRequest::ModelStoreEnsure { .. }
            | EngineRequest::ModelStoreStatus { deep: true }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_that_queues_jobs_is_not_cut_off_at_the_rpc_timeout() {
        let url = "https://www.youtube.com/playlist?list=PL1".to_string();
        assert!(runs_long(&EngineRequest::SubmitPlaylist {
            url: url.clone(),
            limit: None,
            media: None,
        }));
        assert!(runs_long(&EngineRequest::SubmitProfileImages {
            url,
            limit: None
        }));
        assert!(runs_long(&EngineRequest::ModelStoreStatus { deep: true }));
        // A quick request keeps the bound that finds a wedged engine.
        assert!(!runs_long(&EngineRequest::ModelStoreStatus { deep: false }));
        assert!(!runs_long(&EngineRequest::Health));
    }

    #[test]
    fn long_call_inactivity_is_the_old_ten_minutes() {
        // A long call hands `ProgressDeadline::new(LONG_CALL_INACTIVITY)` to
        // RightKit: it fails after that much silence from its own request.
        assert_eq!(
            ProgressDeadline::new(LONG_CALL_INACTIVITY).idle,
            Duration::from_secs(600)
        );
        assert_eq!(ProgressDeadline::new(LONG_CALL_INACTIVITY).max_total, None);
    }
}
