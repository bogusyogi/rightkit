//! The vault as a local Right Suite service (feature `broker`, RightPass work order W1-04).
//!
//! One process per signed-in desktop user holds the decrypted keys: the app's engine. [`Broker`] hosts its
//! [`VaultCommands`] on the `rightkit-daemon` local transport, so the window and the CLI are thin clients:
//!
//! * **Transport.** Owner-only socket or named pipe, the peer's uid or SID checked on every accept (rightkit-daemon).
//! * **Who may call.** Every call checks that the process on the other end is signed by the identity
//!   [`BrokerConfig::signer`] names (macOS team identifier, Windows Authenticode signer), pinned to that
//!   connection. The `hello` app label only selects the method list; it is not trusted on its own.
//! * **What each client may call.** The window app gets every `vault.*` method except the agent endpoint's. The CLI
//!   app gets [`CLI_METHODS`]: status, lock, list, match and generate. It can never unlock, save or delete, and gets a
//!   secret only through [`OWNER_LINE_METHODS`], once, after the window approved that request.
//! * **Stdio owner profile.** Hosts with a private window channel use `BrokerConfig::stdio_owner`. No socket
//!   label can take the window role or request, poll or cancel returned plaintext. The extension must also be the
//!   installed sibling executable. The host still owns the trust boundary of its window channel.
//! * **The agent endpoint** ([`BrokerConfig::agent_app`]) gets [`AGENT_METHODS`] and nothing else; it can never decide,
//!   pair, revoke, list approvals or read receipts of other principals.
//! * **The browser extension** ([`BrokerConfig::extension_app`]) gets [`EXTENSION_METHODS`] and nothing else: status,
//!   matches, a reveal that the engine limits to the password of a login the page matches exactly, the capture queue, a
//!   generated password, and the form fields of a card or identity the person picked. It can never list, save, delete, lock, unlock, reach an agent method or take the queued captures.
//! * **Locking.** The window and the extension lock apart, and the keys are dropped when both are locked. The window
//!   locks after [`BrokerConfig::idle_lock`] without a call of its own (30 minutes by default). An extension session
//!   has no timer and ends when it stops asking ([`crate::engine::SESSION_LEASE`]). The host calls
//!   [`Broker::lock_for_sleep`] when the computer locks or sleeps, which spares a surface kept unlocked, and
//!   [`Broker::lock_now`] on sign-out, which spares none. A stopping broker locks everything.
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rightkit_daemon::contract::{MethodPolicy, MethodTable};
use rightkit_daemon::stop::{StopCause, StopSource};
use rightkit_daemon::ticker::spawn_ticker;
use rightkit_daemon::{
    Allowlist, BuildError, CallContext, Emit, Handler, HostExpectation, HostOptions, PeerPolicy,
    Service, ServiceConfig, ServiceError, Suite, ERROR_FORBIDDEN,
};
use serde_json::{json, Value};

pub use crate::engine::EXTENSION_METHODS;
use crate::engine::{
    Caller, Channel, JobError, PeerCheck, VaultCommands, AGENT_METHODS, EXTENSION_ONLY_METHODS,
    METHODS, OWNER_LINE_METHODS,
};

/// Methods of one label only, which neither the window nor the CLI's plain list has.
fn of_one_label(method: &str) -> bool {
    AGENT_METHODS.contains(&method)
        || EXTENSION_ONLY_METHODS.contains(&method)
        || OWNER_LINE_METHODS.contains(&method)
}

/// What the CLI may call at any time. No method here returns a secret or changes the vault's contents. Beside them it has
/// [`OWNER_LINE_METHODS`], which give a value only after the window approved that request.
pub const CLI_METHODS: &[&str] = &[
    "vault.status",
    "vault.lock",
    "vault.list",
    "vault.matches",
    "vault.generate",
];

/// The direct-window profile exposes no stored fields or private metadata to the command line.
const STDIO_OWNER_CLI_METHODS: &[&str] = &["vault.status", "vault.lock", "vault.generate"];

/// The default idle lock of the window: 30 minutes without a call of its own.
pub const DEFAULT_IDLE_LOCK: Duration = Duration::from_secs(30 * 60);

/// Methods a program repeats by itself: the window's polls and a command line waiting for its answer. They say nothing
/// about whether the owner is there, so they never delay the idle lock.
const PASSIVE_METHODS: &[&str] = &[
    "vault.status",
    "vault.owner.pending",
    "vault.agent.approvals",
    "vault.capture.take",
    "vault.conflicts",
    // The window asks for the next code when the one it shows runs out.
    "vault.totp",
    "vault.keep_unlocked",
    // Turning it off must put the idle limit in force at once.
    "vault.keep_unlocked.set",
];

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
    /// The `hello` app label of the agent endpoint (the MCP server), which may call [`AGENT_METHODS`] only. `None`
    /// means there is no agent endpoint.
    pub agent_app: Option<String>,
    /// The `hello` app label of the browser extension's host, which may call [`EXTENSION_METHODS`] only. `None` means
    /// there is no extension endpoint.
    pub extension_app: Option<String>,
    /// The code-signing identity every caller must carry.
    pub signer: PeerPolicy,
    /// Lock after this long without a call.
    pub idle_lock: Duration,
    /// When present, only the window's direct command channel receives owner methods; this names the installed
    /// extension sibling, including its platform suffix. Set with [`Self::stdio_owner`].
    pub stdio_owner_extension: Option<String>,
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
            agent_app: None,
            extension_app: None,
            signer,
            idle_lock: DEFAULT_IDLE_LOCK,
            stdio_owner_extension: None,
        }
    }

    pub fn idle_lock(mut self, idle: Duration) -> Self {
        self.idle_lock = idle;
        self
    }

    /// The `hello` app label of the agent endpoint (the MCP server). It may call [`AGENT_METHODS`] only. Unset,
    /// there is no agent endpoint. A label equal to the window's or the CLI's is ignored (fail closed), and so is an
    /// empty label or `*`, which the daemon's allowlist reads as "every app with no entry of its own".
    pub fn agent_app(mut self, label: &str) -> Self {
        self.agent_app = Some(label.to_string());
        self
    }

    /// The `hello` app label of the browser extension's host (`rightkit-vault-native-host`). It may call
    /// [`EXTENSION_METHODS`] only. Unset, there is no extension endpoint. A label equal to the window's, the CLI's or
    /// the agent endpoint's is ignored (fail closed, and the agent endpoint is dropped too, whichever was set first),
    /// and so is an empty label or `*`.
    pub fn extension_app(mut self, label: &str) -> Self {
        self.extension_app = Some(label.to_string());
        self
    }

    fn agent_label(&self) -> Option<&str> {
        self.agent_app
            .as_deref()
            .filter(|a| !a.is_empty() && *a != "*")
            .filter(|a| *a != self.window_app && *a != self.cli_app)
            .filter(|a| self.extension_app.as_deref() != Some(*a))
    }

    fn extension_label(&self) -> Option<&str> {
        self.extension_app
            .as_deref()
            .filter(|a| !a.is_empty() && *a != "*")
            .filter(|a| *a != self.window_app && *a != self.cli_app)
            .filter(|a| self.agent_app.as_deref() != Some(*a))
    }

    /// Keep owner actions on the host's direct window command channel. This removes the socket's window role
    /// and plaintext CLI methods. The extension role additionally requires the installed sibling executable.
    /// This is not caller authentication for the direct window channel; the application must provide that.
    pub fn stdio_owner(mut self, extension_executable: String) -> Self {
        self.stdio_owner_extension = Some(extension_executable);
        self
    }

    fn apps_for(&self, method: &str) -> Vec<&str> {
        if AGENT_METHODS.contains(&method) {
            return self.agent_label().into_iter().collect();
        }
        if EXTENSION_ONLY_METHODS.contains(&method) {
            return self.extension_label().into_iter().collect();
        }
        let stdio_owner = self.stdio_owner_extension.is_some();
        if OWNER_LINE_METHODS.contains(&method) {
            return if stdio_owner {
                Vec::new()
            } else {
                vec![self.cli_app.as_str()]
            };
        }
        let mut apps = Vec::new();
        if !stdio_owner {
            apps.push(self.window_app.as_str());
        }
        let cli_methods = if stdio_owner {
            STDIO_OWNER_CLI_METHODS
        } else {
            CLI_METHODS
        };
        if cli_methods.contains(&method) {
            apps.push(self.cli_app.as_str());
        }
        if EXTENSION_METHODS.contains(&method) {
            apps.extend(self.extension_label());
        }
        apps.retain(|app| !app.is_empty() && *app != "*");
        apps
    }

    fn method_table(&self) -> MethodTable {
        METHODS.iter().fold(MethodTable::new(), |table, method| {
            let apps: Vec<String> = self
                .apps_for(method)
                .into_iter()
                .map(str::to_string)
                .collect();
            if apps.is_empty() {
                table
            } else {
                table.method(*method, MethodPolicy::local(apps))
            }
        })
    }

    fn allowlist(&self) -> Allowlist {
        let mut list = Allowlist::new();
        for app in [
            Some(self.window_app.as_str()),
            Some(self.cli_app.as_str()),
            self.agent_label(),
            self.extension_label(),
        ]
        .into_iter()
        .flatten()
        {
            let methods: Vec<&str> = METHODS
                .iter()
                .copied()
                .filter(|method| self.apps_for(method).contains(&app))
                .collect();
            if !methods.is_empty() {
                list = list.allow(app, methods);
            }
        }
        list
    }
}

struct Idle {
    last_call: Instant,
    /// A call has run since the last lock, so the keys may be held.
    armed: bool,
}

/// Only the owner's own window keeps the vault unlocked. An agent or a command line may run unattended, and any page can make
/// the extension call by itself. A lock counts from anywhere.
fn delays_idle_lock(channel: Channel, method: &str) -> bool {
    channel == Channel::Window || method == "vault.lock"
}

/// Records that the owner did something. A passive method changes nothing here.
fn touch(idle: &Mutex<Idle>, method: &str) {
    if PASSIVE_METHODS.contains(&method) || OWNER_LINE_METHODS.contains(&method) {
        return;
    }
    if let Ok(mut idle) = idle.lock() {
        idle.last_call = Instant::now();
        idle.armed = method != "vault.lock";
    }
}

struct VaultHandler {
    commands: Arc<VaultCommands>,
    signer: PeerPolicy,
    idle: Arc<Mutex<Idle>>,
    window_app: String,
    agent_label: Option<String>,
    extension_label: Option<String>,
    stdio_owner_extension: Option<String>,
}

fn service_error(e: JobError) -> ServiceError {
    if e.retryable {
        ServiceError::retryable(e.code, e.message)
    } else {
        ServiceError::new(e.code, e.message)
    }
}

/// An explicit projection, so adding a field to the owner's status cannot disclose it through the CLI.
fn cli_state(value: Value) -> Result<Value, ServiceError> {
    match (value["exists"].as_bool(), value["unlocked"].as_bool()) {
        (Some(exists), Some(unlocked)) => Ok(json!({ "exists": exists, "unlocked": unlocked })),
        _ => Err(ServiceError::new(
            "invalid_status",
            "vault state is unavailable",
        )),
    }
}

/// Both surfaces, whatever is kept.
fn lock(commands: &VaultCommands, idle: &Mutex<Idle>) -> Result<(), ServiceError> {
    commands.lock_all().map_err(service_error)?;
    if let Ok(mut idle) = idle.lock() {
        idle.armed = false;
    }
    Ok(())
}

/// What the OS verified about the caller's process, for the agent module's pairing check.
struct DaemonPeer<'a>(&'a CallContext);

impl PeerCheck for DaemonPeer<'_> {
    fn is(&self, executable: &str, user: Option<&str>) -> bool {
        if self
            .0
            .verify_peer_executable(&HostExpectation::executable(executable))
            .is_err()
        {
            return false;
        }
        match user {
            None => true,
            Some(want) => self.0.peer().is_some_and(|p| {
                p.sid.as_deref() == Some(want) || p.uid.is_some_and(|uid| uid.to_string() == want)
            }),
        }
    }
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
        // The channel comes from the connection's `hello` label, which the daemon fixed at connect time and
        // checked against the allowlist; it is never a parameter.
        let channel = if cx.app() == self.window_app && self.stdio_owner_extension.is_none() {
            Channel::Window
        } else if self.agent_label.as_deref() == Some(cx.app()) {
            Channel::Agent
        } else if self.extension_label.as_deref() == Some(cx.app()) {
            if let Some(program) = &self.stdio_owner_extension {
                let admitted = HostExpectation::sibling_executable(program)
                    .is_ok_and(|expected| cx.verify_peer_executable(&expected).is_ok());
                if !admitted {
                    return Err(ServiceError::new(
                        ERROR_FORBIDDEN,
                        "the caller is not the installed extension host",
                    ));
                }
            }
            Channel::Extension
        } else {
            Channel::Other
        };
        let peer = DaemonPeer(cx);
        let caller = Caller {
            channel,
            conn: cx.conn_id(),
            peer: &peer,
        };
        let mut result = self
            .commands
            .dispatch_as(&caller, method, params)
            .map_err(service_error);
        if self.stdio_owner_extension.is_some()
            && channel == Channel::Other
            && matches!(method, "vault.status" | "vault.lock")
        {
            result = result
                .map_err(|e| ServiceError::new(e.code, "vault state is unavailable"))
                .and_then(cli_state);
        }
        if delays_idle_lock(channel, method) {
            touch(&self.idle, method);
        }
        // The peer may have gone while this call ran, after its close was handled: leave nothing waiting for it.
        if cx.peer_closed() {
            self.commands.owner_connection_closed(cx.conn_id());
        }
        result
    }

    fn connection_closed(&self, conn: u64) {
        self.commands.agent_connection_closed(conn);
    }
}

/// The broker's vault as a `rightkit-job-queue` command set, for the window's own channel to the engine (stdio). It
/// is the same vault the service serves, and every call the owner makes through it counts as activity for the idle lock (a poll does not), so a vault
/// unlocked from the window still locks when the window goes quiet. The window is the engine's own parent, so no
/// signature check applies here.
struct WindowCommands {
    commands: Arc<VaultCommands>,
    idle: Arc<Mutex<Idle>>,
}

impl crate::engine::CommandSet for WindowCommands {
    /// The window's stdio channel has no agent or extension endpoint: it lists every method except [`AGENT_METHODS`]
    /// and [`EXTENSION_ONLY_METHODS`].
    fn methods(&self) -> Vec<String> {
        METHODS
            .iter()
            .filter(|m| !of_one_label(m))
            .map(|m| (*m).to_string())
            .collect()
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
        // The pop-up reaches the vault through these commands too, and is not the window.
        if !self.commands.serving_extension() {
            touch(&self.idle, method);
        }
        result
    }

    fn shutdown(&self) {
        let _locked = lock_commands(&self.commands, &self.idle).is_ok();
    }
}

fn lock_commands(commands: &VaultCommands, idle: &Mutex<Idle>) -> Result<(), JobError> {
    commands.lock_all()?;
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
            window_app: cfg.window_app.clone(),
            agent_label: cfg.agent_label().map(str::to_string),
            extension_label: cfg.extension_label().map(str::to_string),
            stdio_owner_extension: cfg.stdio_owner_extension.clone(),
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
            let last_use = tick_idle.lock().map(|idle| idle.last_call).ok();
            match last_use {
                Some(last_use) => {
                    let _ticked = tick_commands.tick(Instant::now(), limit, last_use).is_ok();
                }
                None => {
                    let _locked = lock(&tick_commands, &tick_idle).is_ok();
                }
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

    /// Drop the keys now, on both surfaces. The host calls it on sign-out and user switch.
    pub fn lock_now(&self) -> Result<(), ServiceError> {
        lock(&self.commands, &self.idle)
    }

    /// The computer locked or went to sleep: each surface locks unless it is kept unlocked.
    pub fn lock_for_sleep(&self) -> Result<(), ServiceError> {
        self.commands.lock_for_sleep().map_err(service_error)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdio_owner_cannot_be_selected_by_socket_label() {
        let cfg = BrokerConfig::new("vault", "1", "window", "cli", PeerPolicy::default())
            .agent_app("agent")
            .extension_app("extension")
            .stdio_owner("vault-extension".to_owned());

        let policy = cfg.allowlist();
        assert!(!policy.app_known("window"));
        for method in METHODS {
            assert!(!policy.permits("window", method), "{method}");
            assert_eq!(
                policy.permits("agent", method),
                AGENT_METHODS.contains(method),
                "{method}"
            );
        }
        for method in OWNER_LINE_METHODS.iter().copied().chain([
            "vault.owner.pending",
            "vault.owner.decide",
            "vault.unlock",
        ]) {
            for app in ["window", "cli", "agent", "extension"] {
                assert!(!policy.permits(app, method), "{app}: {method}");
            }
        }
        for method in ["vault.list", "vault.matches"] {
            assert!(!policy.permits("cli", method));
            assert!(!policy.permits("agent", method));
        }
        assert_eq!(cfg.apps_for("vault.status"), vec!["cli", "extension"]);
        assert_eq!(cfg.apps_for("vault.reveal"), vec!["extension"]);
        assert_eq!(cfg.apps_for("vault.agent.call"), vec!["agent"]);
    }

    #[test]
    fn cli_status_and_lock_projection_exclude_all_owner_details() -> Result<(), ServiceError> {
        let public = cli_state(json!({
            "exists": true,
            "unlocked": false,
            "account": "owner-fixture",
            "device_unlock": { "enrolled": true },
            "future_private_field": "new metadata"
        }))?;
        assert_eq!(public, json!({ "exists": true, "unlocked": false }));
        assert!(cli_state(json!({ "exists": true })).is_err());
        Ok(())
    }

    #[test]
    fn direct_window_commands_still_read_a_synthetic_owner_value() -> crate::engine::JobResult<()> {
        use crate::engine::{CommandSet, DeviceKeyStore, Sink};
        use crate::KdfParams;
        use zeroize::Zeroizing;

        #[derive(Default)]
        struct TestKey(Mutex<Option<Zeroizing<Vec<u8>>>>);
        impl DeviceKeyStore for TestKey {
            fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
                self.0
                    .lock()
                    .map(|key| key.clone())
                    .map_err(|e| e.to_string())
            }
            fn save(&self, key: &[u8]) -> Result<(), String> {
                self.0
                    .lock()
                    .map(|mut slot| *slot = Some(Zeroizing::new(key.to_vec())))
                    .map_err(|e| e.to_string())
            }
        }

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("rk-owner-lane-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir)
            .map_err(|e| crate::engine::JobError::new("io", e.to_string()))?;
        let path = dir.join("vault.rkpv");
        let commands = WindowCommands {
            commands: Arc::new(VaultCommands::new(
                path.clone(),
                KdfParams::minimum(),
                Box::<TestKey>::default(),
            )),
            idle: Arc::new(Mutex::new(Idle {
                last_call: Instant::now(),
                armed: false,
            })),
        };
        let sink: Sink = Arc::new(|_| {});
        let call = |method, params: Value| commands.call(method, &params, false, &sink);
        let result = (|| {
            call(
                "vault.create",
                json!({ "account_id": "acct_synthetic", "password": "owner fixture only lorem ipsum" }),
            )?;
            let cols = call("vault.collections", json!({}))?;
            let item = call(
                "vault.save",
                json!({
                    "collection": cols["collections"][0]["id"],
                    "kind": "login",
                    "title": "Owner fixture",
                    "origins": ["https://owner.example"],
                    "secrets": { "password": "synthetic-window-value" }
                }),
            )?;
            assert_eq!(
                call(
                    "vault.reveal",
                    json!({ "id": item["id"], "field": "password" })
                )?["value"],
                "synthetic-window-value"
            );
            Ok(())
        })();
        commands.shutdown();
        let _removed = std::fs::remove_dir_all(&dir).is_ok();
        result
    }

    #[test]
    fn only_the_window_delays_the_idle_lock() {
        assert!(delays_idle_lock(Channel::Window, "vault.list"));
        for channel in [Channel::Extension, Channel::Agent, Channel::Other] {
            for method in ["vault.generate", "vault.fill.reveal", "vault.reveal"] {
                assert!(!delays_idle_lock(channel, method));
            }
            assert!(delays_idle_lock(channel, "vault.lock"));
        }
    }

    #[test]
    fn a_poll_never_delays_the_idle_lock() {
        let long_ago = Instant::now()
            .checked_sub(Duration::from_secs(60))
            .unwrap_or_else(Instant::now);
        let idle = Mutex::new(Idle {
            last_call: long_ago,
            armed: true,
        });
        let seen = || idle.lock().map(|i| (i.last_call, i.armed)).ok();
        for method in PASSIVE_METHODS.iter().chain(OWNER_LINE_METHODS) {
            assert!(METHODS.contains(method), "{method}");
            touch(&idle, method);
            assert_eq!(seen(), Some((long_ago, true)), "{method}");
        }
        touch(&idle, "vault.list");
        assert!(seen().is_some_and(|(at, armed)| at > long_ago && armed));
        touch(&idle, "vault.lock");
        assert!(seen().is_some_and(|(_, armed)| !armed));
    }
}
