//! The vault as a local Right Suite service (feature `broker`, RightPass work order W1-04).
//!
//! One process per signed-in desktop user holds the decrypted keys: the app's engine. [`Broker`] hosts its
//! [`VaultCommands`] on the `rightkit-daemon` local transport, so the window and the CLI are thin clients:
//!
//! * **Transport.** Owner-only socket or named pipe, the peer's uid or SID checked on every accept (rightkit-daemon).
//! * **Who may call.** Every call checks that the process on the other end is signed by the identity
//!   [`BrokerConfig::signer`] names (macOS team identifier, Windows Authenticode signer), pinned to that
//!   connection. The `hello` app label only selects the method list; it is not trusted on its own.
//! * **What each client may call.** The window app gets every `vault.*` method. The CLI app gets [`CLI_METHODS`]:
//!   status, lock, list, match and generate. It can never reveal a secret, unlock, save or delete.
//! * **Locking.** The keys are dropped after [`BrokerConfig::idle_lock`] without a call (5 minutes by default), on
//!   [`Broker::lock_now`] (the host calls it on session lock, suspend and user switch), and when the broker stops.
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rightkit_daemon::contract::{MethodPolicy, MethodTable};
use rightkit_daemon::stop::{StopCause, StopSource};
use rightkit_daemon::ticker::spawn_ticker;
use rightkit_daemon::{
    Allowlist, BuildError, CallContext, Emit, Handler, HostOptions, PeerPolicy, Service,
    ServiceConfig, ServiceError, Suite, ERROR_FORBIDDEN,
};
use serde_json::{json, Value};

use crate::engine::{JobError, VaultCommands, METHODS};

/// What the CLI may call. No method here returns a secret or changes the vault's contents.
pub const CLI_METHODS: &[&str] = &[
    "vault.status",
    "vault.lock",
    "vault.list",
    "vault.matches",
    "vault.generate",
];

/// The default idle lock: five minutes without a call (`02_Architecture.md`, memory hygiene).
pub const DEFAULT_IDLE_LOCK: Duration = Duration::from_secs(5 * 60);

/// How often the idle lock looks at the clock. A lock happens at most this long after the idle limit.
const IDLE_CHECK: Duration = Duration::from_secs(5);

/// How the broker is hosted.
pub struct BrokerConfig {
    /// The service name clients discover (for example `rightpass-vault`).
    pub service: String,
    /// The host's version, published in the service record.
    pub version: String,
    /// The `hello` app label of the window, which may call every `vault.*` method.
    pub window_app: String,
    /// The `hello` app label of the CLI, which may call [`CLI_METHODS`] only.
    pub cli_app: String,
    /// The code-signing identity every caller must carry.
    pub signer: PeerPolicy,
    /// Lock after this long without a call.
    pub idle_lock: Duration,
}

impl BrokerConfig {
    pub fn new(
        service: &str,
        version: &str,
        window_app: &str,
        cli_app: &str,
        signer: PeerPolicy,
    ) -> Self {
        BrokerConfig {
            service: service.to_string(),
            version: version.to_string(),
            window_app: window_app.to_string(),
            cli_app: cli_app.to_string(),
            signer,
            idle_lock: DEFAULT_IDLE_LOCK,
        }
    }

    pub fn idle_lock(mut self, idle: Duration) -> Self {
        self.idle_lock = idle;
        self
    }

    fn method_table(&self) -> MethodTable {
        METHODS.iter().fold(MethodTable::new(), |table, method| {
            let apps = if CLI_METHODS.contains(method) {
                vec![self.window_app.clone(), self.cli_app.clone()]
            } else {
                vec![self.window_app.clone()]
            };
            table.method(*method, MethodPolicy::local(apps))
        })
    }

    fn allowlist(&self) -> Allowlist {
        Allowlist::new()
            .allow(&self.window_app, METHODS.iter().copied())
            .allow(&self.cli_app, CLI_METHODS.iter().copied())
    }
}

struct Idle {
    last_call: Instant,
    /// A call has run since the last lock, so the keys may be held.
    armed: bool,
}

struct VaultHandler {
    commands: Arc<VaultCommands>,
    signer: PeerPolicy,
    idle: Arc<Mutex<Idle>>,
}

fn service_error(e: JobError) -> ServiceError {
    if e.retryable {
        ServiceError::retryable(e.code, e.message)
    } else {
        ServiceError::new(e.code, e.message)
    }
}

fn lock(commands: &VaultCommands, idle: &Mutex<Idle>) -> Result<(), ServiceError> {
    commands
        .dispatch("vault.lock", &Value::Null)
        .map_err(service_error)?;
    if let Ok(mut idle) = idle.lock() {
        idle.armed = false;
    }
    Ok(())
}

impl Handler for VaultHandler {
    fn call(
        &self,
        cx: &CallContext,
        method: &str,
        params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        if cx.verify_peer_signed(&self.signer).is_err() {
            return Err(ServiceError::new(
                ERROR_FORBIDDEN,
                "the caller is not signed by the vault's owner",
            ));
        }
        let result = self
            .commands
            .dispatch(method, params)
            .map_err(service_error);
        if let Ok(mut idle) = self.idle.lock() {
            idle.last_call = Instant::now();
            idle.armed = method != "vault.lock";
        }
        result
    }
}

/// The broker's vault as a `rightkit-job-queue` command set, for the window's own channel to the engine (stdio). It
/// is the same vault the service serves, and every call through it counts as activity for the idle lock, so a vault
/// unlocked from the window still locks when the window goes quiet. The window is the engine's own parent, so no
/// signature check applies here.
struct WindowCommands {
    commands: Arc<VaultCommands>,
    idle: Arc<Mutex<Idle>>,
}

impl crate::engine::CommandSet for WindowCommands {
    fn methods(&self) -> Vec<String> {
        METHODS.iter().map(|m| (*m).to_string()).collect()
    }

    fn call(
        &self,
        method: &str,
        params: &Value,
        dry_run: bool,
        _emit: &crate::engine::Sink,
    ) -> crate::engine::JobResult<Value> {
        if dry_run {
            return Ok(json!({ "dry_run": true, "method": method }));
        }
        let result = self.commands.dispatch(method, params);
        if let Ok(mut idle) = self.idle.lock() {
            idle.last_call = Instant::now();
            idle.armed = method != "vault.lock";
        }
        result
    }

    fn shutdown(&self) {
        let _locked = lock_commands(&self.commands, &self.idle).is_ok();
    }
}

fn lock_commands(commands: &VaultCommands, idle: &Mutex<Idle>) -> Result<(), JobError> {
    commands.dispatch("vault.lock", &Value::Null)?;
    if let Ok(mut idle) = idle.lock() {
        idle.armed = false;
    }
    Ok(())
}

/// A running broker. Dropping it stops the idle lock and the service and locks the vault.
pub struct Broker {
    service: Service,
    commands: Arc<VaultCommands>,
    idle: Arc<Mutex<Idle>>,
    stop: StopSource,
    ticker: Option<JoinHandle<()>>,
}

impl Broker {
    /// Host `commands` under `suite` as `cfg.service`.
    pub fn start(
        suite: &Suite,
        commands: VaultCommands,
        cfg: BrokerConfig,
    ) -> Result<Broker, BuildError> {
        let commands = Arc::new(commands);
        let idle = Arc::new(Mutex::new(Idle {
            last_call: Instant::now(),
            armed: false,
        }));
        let handler = Arc::new(VaultHandler {
            commands: commands.clone(),
            signer: cfg.signer.clone(),
            idle: idle.clone(),
        });
        let service = Service::builder()
            .methods(cfg.method_table())
            .handler(handler)
            .local(
                suite,
                ServiceConfig::new(&cfg.service, "vault", 1, &cfg.version, cfg.allowlist()),
                HostOptions::new(),
            )
            .start()?;
        let stop = StopSource::new();
        let limit = cfg.idle_lock;
        let (tick_commands, tick_idle) = (commands.clone(), idle.clone());
        let ticker = spawn_ticker(IDLE_CHECK, stop.token(), move || {
            let due = tick_idle
                .lock()
                .map(|idle| idle.armed && idle.last_call.elapsed() >= limit)
                .unwrap_or(true);
            if due {
                let _locked = lock(&tick_commands, &tick_idle).is_ok();
            }
        })
        .ok();
        Ok(Broker {
            service,
            commands,
            idle,
            stop,
            ticker,
        })
    }

    /// Drop the keys now. The host calls it on session lock, suspend and user switch.
    pub fn lock_now(&self) -> Result<(), ServiceError> {
        lock(&self.commands, &self.idle)
    }

    /// The same vault as a command set for the window's own channel to the engine. Calls through it keep the idle
    /// lock's clock, as service calls do; it needs no signature check because only the engine's parent holds it.
    pub fn command_set(&self) -> Arc<dyn crate::engine::CommandSet> {
        Arc::new(WindowCommands {
            commands: self.commands.clone(),
            idle: self.idle.clone(),
        })
    }

    /// Whether the idle lock is running. It is not when its thread could not start; the host should then
    /// refuse to unlock.
    pub fn idle_lock_running(&self) -> bool {
        self.ticker.is_some()
    }

    /// The broker's state for a status line: whether keys may be held and the idle limit's progress.
    pub fn idle_state(&self) -> Value {
        match self.idle.lock() {
            Ok(idle) => {
                json!({ "armed": idle.armed, "idle_ms": idle.last_call.elapsed().as_millis() as u64 })
            }
            Err(_) => json!({ "armed": true, "idle_ms": null }),
        }
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.stop.trigger(StopCause::Requested);
        if let Some(ticker) = self.ticker.take() {
            let _joined = ticker.join().is_ok();
        }
        self.service.shutdown();
        let _locked = lock(&self.commands, &self.idle).is_ok();
    }
}
