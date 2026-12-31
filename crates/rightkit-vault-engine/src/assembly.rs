//! The whole engine process of an app that hosts the vault (feature `assembly`): the sidecar over stdio and the
//! one-shot command line, over one command table.
//!
//! - `<engine> [--stdio]` serves `rightkit-job-queue` frames. This is the one process that holds vault keys: the
//!   per-user broker hosts the vault, the window's stdio calls go through the same vault (and its idle clock), and
//!   the OS session events lock it.
//! - `<engine> <words> [--input <json>]` runs once with no vault: a second process that opened it would be a second
//!   key holder, so vault access outside the window goes through the broker.
//! - `<engine> contract`, `--version` and `--help` open no store.
//!
//! A failure before the dispatcher is `{"error":{"code","message"}}` on stdout. Exit codes: 0 ok, 1 state not
//! reached, 2 refused or bad usage (an unknown command included), 3 no result known.
//!
//! The app gives every name, the file layout, the signers and the words ([`EngineConfig`], [`VaultConfig`]).

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64ct::{Base64, Encoding};
use rightkit_agent_tools::app_contract::AppContract;
use rightkit_agent_tools::contract_entry::handle_read_only_entry;
use rightkit_crash::{install_process_hook, CrashConfig, ProcessKind};
use rightkit_credentials::{Config, Namespace, Store};
use rightkit_daemon::{verify_parent_signed, PeerPolicy, Service, Suite};
use rightkit_job_queue::{
    exit_with_error, read_only_reply, run_cli_delivered, serve, CommandSet, Dispatcher,
    CONTRACT_VERSION,
};
use rightkit_password_vault::broker::{Broker, BrokerConfig};
use rightkit_password_vault::engine::{
    AgentHook, DeviceKeyStore, OsKeyStore, VaultCommands, AGENT_METHODS, EXTENSION_ONLY_METHODS,
    METHODS, OWNER_LINE_METHODS,
};
use rightkit_password_vault::KdfParams;
use rightkit_vault_agent::{AgentConfig, AgentEngine};
use rightkit_vault_connectors::HttpTransport;
use rightkit_vault_native_host::commands::{BrowserCommands, INSTALL, REMOVE, STATUS};
use rightkit_vault_sync::driver::{https, DriverConfig, SyncHost, SYNC_METHODS};
use rightkit_vault_workload::owner::{WorkloadHost, WORKLOAD_METHODS};
use serde_json::json;

use crate::account::{AccountCommands, ServiceTransport};
use crate::alias::AliasHost;
#[cfg(target_os = "macos")]
use crate::autofill_copy::Presence;
use crate::autofill_copy::{group_container_file, AutofillCopy, AutofillKeySync};
use crate::browser::BrowserGuard;
use crate::fill_queue::BrowserFillQueue;
use crate::grants::GrantHost;
use crate::health::HealthHost;
use crate::import::ImportHost;
use crate::pairing::{BrowserPairing, PairingStore};
use crate::passkey::PasskeyHost;
use crate::passkey_sync::{run_program, PasskeySync};
use crate::popup::{PopupVault, CLEAR_AFTER};
use crate::session::watch_session;
use crate::ssh::SshHost;
use crate::{agent_ssh, commands, hook, host, Changed, SiblingService};

/// What the app's engine executable is.
#[derive(Debug, Clone, Copy)]
pub struct EngineConfig {
    /// The engine's name: in the `hello` frame, in `doctor` and on stderr.
    pub name: &'static str,
    pub version: &'static str,
    /// The text of `--help`.
    pub usage: &'static str,
    /// The app's command-line contract for agents. It must not open a store.
    pub contract: fn() -> Result<AppContract, String>,
    /// The app's private data root. It is asked after the answers that need no store, and before any store opens.
    pub data_root: fn() -> Result<PathBuf, String>,
    /// Which copy of the app this is, for `doctor`.
    pub identity: fn() -> &'static str,
    /// `browser.*` over the data root; the flag says whether the window asks, which alone may change anything.
    pub browsers: fn(&Path, bool) -> BrowserCommands,
    /// The vault's names. Asked only by the process that serves over stdio.
    pub vault: fn() -> Result<VaultConfig, String>,
    /// Told what sync could not save when no caller was waiting. Never a secret.
    pub notice: fn(&str),
}

/// Where the vault and its features keep their files, under the app data root.
#[derive(Debug, Clone, Copy)]
pub struct VaultFiles {
    pub vault_dir: &'static str,
    /// The vault file, in `vault_dir`. Client sync keeps its state file beside it.
    pub vault_file: &'static str,
    /// The halt marker, in `vault_dir`: it exists while the owner has stopped every agent.
    pub halt_file: &'static str,
    pub sync_dir: &'static str,
    pub workload_dir: &'static str,
    pub ssh_dir: &'static str,
    /// The sites the browser is never to ask about, in `vault_dir`.
    pub never_file: &'static str,
    /// The ids last used from the browser, in `vault_dir`.
    pub recent_file: &'static str,
}

impl VaultFiles {
    /// The layout an installed vault has: its file and field names are RightKit's (`rightkit_password_vault::names`), the
    /// feature folders sit beside it.
    pub const STANDARD: Self = Self {
        vault_dir: rightkit_password_vault::names::VAULT_DIR,
        vault_file: rightkit_password_vault::names::VAULT_FILE,
        halt_file: "agents-stopped",
        sync_dir: "sync",
        workload_dir: "workload",
        ssh_dir: "ssh",
        never_file: "never-ask.json",
        recent_file: "recent.json",
    };
}

/// The credential store namespaces of the vault and its features.
#[derive(Debug, Clone)]
pub struct VaultCredentials {
    /// Holds this device's own vault key, under `key_account`.
    pub vault: String,
    pub key_account: &'static str,
    pub sync: String,
    pub workload: String,
    /// Holds the browsers the owner paired and each one's request counter.
    pub browser: String,
}

/// The broker's service name and the `hello` app labels it tells apart.
#[derive(Debug, Clone)]
pub struct BrokerNames {
    pub service: String,
    pub window_app: &'static str,
    pub cli_app: &'static str,
    pub agent_app: &'static str,
    pub extension_app: &'static str,
}

/// A service of the engine for one program of the app.
#[derive(Debug, Clone)]
pub struct SiblingNames {
    pub service: String,
    /// The app label its caller connects with.
    pub app: &'static str,
    /// The caller's program name, without `.exe`.
    pub program: &'static str,
}

/// Shared macOS Data Protection Keychain coordinates for syncing the AutoFill extension's root key (ISS-14).
#[derive(Debug, Clone, Copy)]
pub struct AutofillKeychain {
    pub access_group: &'static str,
    pub service: &'static str,
    pub account: &'static str,
}

/// Everything the app decides about the vault.
#[derive(Debug, Clone)]
pub struct VaultConfig {
    /// The per-user suite the local services live under.
    pub suite: Suite,
    pub files: VaultFiles,
    pub credentials: VaultCredentials,
    pub broker: BrokerNames,
    /// The browser's native messaging host, the one program that may ask whether an agent is at work.
    pub browser: SiblingNames,
    /// The passkey provider, the one program that may make or use a passkey.
    pub passkeys: SiblingNames,
    /// The passkey provider program beside the engine that is run with `--sync` on Windows after an unlock or a change of
    /// passkeys. `None`, and on every other system, nothing is run.
    pub passkey_sync: Option<&'static str>,
    /// Who may call the broker and the two services.
    pub signers: PeerPolicy,
    /// When set, `--stdio` also requires its parent process to carry a matching OS code signature
    /// (macOS Team ID / Developer ID, Windows Authenticode; Contract C7 v1.1 / S14) in addition to
    /// [`LAUNCH_SECRET_ENV`]. Installed signed apps set this to their release [`PeerPolicy`].
    pub parent_signers: Option<PeerPolicy>,
    /// The App Group the macOS AutoFill extension reads the vault copy from, and the copy's file name. `None`, and on
    /// every other system, no copy is written.
    pub autofill_copy: Option<(&'static str, &'static str)>,
    /// Optional macOS Data Protection Keychain group coordinates where the engine syncs the vault root key
    /// alongside [`Self::autofill_copy`] behind biometry (`RightKitRootKeyStore` compatible).
    pub autofill_keychain: Option<AutofillKeychain>,
    /// The start of an agent's SSH pipe name on Windows.
    pub ssh_pipe_prefix: &'static str,
    /// The name an open or sealed export carries.
    pub exporter: &'static str,
    /// The app's name in its sync, recovery and backup file formats.
    pub format_prefix: &'static str,
}

/// Every method the window may call over this engine: the engine's `doctor`, `browser.*`, and the vault's own
/// methods and features without those of the command line, the browser extension and the agent endpoint. A shell's
/// allowlist takes this list.
pub fn window_methods() -> Vec<&'static str> {
    let vault = METHODS.iter().copied().filter(|method| {
        !AGENT_METHODS.contains(method)
            && !EXTENSION_ONLY_METHODS.contains(method)
            && !OWNER_LINE_METHODS.contains(method)
    });
    ["doctor", STATUS, INSTALL, REMOVE]
        .into_iter()
        .chain(vault)
        .chain(crate::import::METHODS.iter().copied())
        .chain(crate::health::METHODS.iter().copied())
        .chain(crate::account::METHODS.iter().copied())
        .chain(crate::alias::METHODS.iter().copied())
        .chain(crate::pairing::METHODS.iter().copied())
        .chain(crate::grants::WINDOW_GRANT_METHODS.iter().copied())
        .chain(crate::agent_ssh::SYSTEM_SSH_METHODS.iter().copied())
        .chain(SYNC_METHODS.iter().copied())
        .chain(WORKLOAD_METHODS.iter().copied())
        .fold(Vec::new(), |mut all, method| {
            if !all.contains(&method) {
                all.push(method);
            }
            all
        })
}

/// The environment variable a parent hands the engine its launch secret in.
pub const LAUNCH_SECRET_ENV: &str = "RIGHTKIT_ENGINE_LAUNCH";
const LAUNCH_SECRET_BYTES: usize = 32;

/// A launch secret for one engine process. The app that starts `<engine> --stdio` makes a new one for every start and
/// sets [`LAUNCH_SECRET_ENV`] on the child.
pub fn new_launch_secret() -> Result<String, String> {
    let mut random = [0u8; LAUNCH_SECRET_BYTES];
    getrandom::fill(&mut random).map_err(|_| "no random numbers are available".to_string())?;
    Ok(Base64::encode_string(&random))
}

/// Contract C7: `--stdio` serves the window's owner methods, so it refuses to start without its parent's secret.
/// The check stops a bare launch of the engine. It cannot tell which program made the secret up: the parent is not
/// authenticated by this.
fn require_launch_secret(found: Option<String>) -> Result<(), &'static str> {
    let well_formed = found
        .and_then(|text| Base64::decode_vec(&text).ok())
        .is_some_and(|bytes| bytes.len() == LAUNCH_SECRET_BYTES);
    if well_formed {
        Ok(())
    } else {
        Err("the engine serves only the app that starts it")
    }
}

/// Reads the launch secret and takes it out of the environment, so no program this engine starts inherits it.
fn take_launch_secret() -> Option<String> {
    let found = std::env::var(LAUNCH_SECRET_ENV).ok();
    std::env::remove_var(LAUNCH_SECRET_ENV);
    found
}

/// Contract C7 v1.1 (S14): when the app configures `parent_signers`, `--stdio` refuses to serve
/// unless the launching parent process carries a matching OS code signature on macOS and Windows.
fn require_parent_signed(policy: Option<&PeerPolicy>) -> Result<(), String> {
    let Some(policy) = policy else {
        return Ok(());
    };
    match verify_parent_signed(policy) {
        Ok(()) => Ok(()),
        // Linux has no OS process code-signing identity; the launch secret remains enforced.
        #[cfg(not(any(target_os = "macos", windows)))]
        Err(rightkit_daemon::SignatureError::Unsupported(_)) => Ok(()),
        Err(err) => Err(format!(
            "the parent process is not signed by the app: {err}"
        )),
    }
}

/// The whole program: the arguments decide between the sidecar and the one-shot command line. Ends the process.
/// Fresh vaults always use the native SQLite record store; portable backups and existing files remain readable
/// without automatic on-device migration.
pub fn run(args: Vec<String>, config: &EngineConfig) -> ! {
    // Before anything starts a thread or a child.
    let launch = take_launch_secret();
    if let Some(code) = without_a_store(&args, config, &mut io::stdout().lock(), &mut io::stderr())
    {
        std::process::exit(code);
    }
    let serving = args.first().is_none_or(|first| first == "--stdio");
    if serving {
        require_launch_secret(launch).unwrap_or_else(|e| exit_with_error("launch_refused", e, 2));
    }
    // The app makes its release-or-test decision here, before any store opens.
    let data = (config.data_root)().unwrap_or_else(|e| exit_with_error("data_root", &e, 1));
    install_process_hook(
        ProcessKind::Engine,
        CrashConfig::new(config.name, config.version, data.join("crashes")),
    );

    if serving {
        let vault_cfg = (config.vault)().unwrap_or_else(|e| exit_with_error("vault_start", &e, 1));
        require_parent_signed(vault_cfg.parent_signers.as_ref())
            .unwrap_or_else(|e| exit_with_error("launch_refused", &e, 2));
        let vault = start_vault(config, &vault_cfg, &data)
            .unwrap_or_else(|e| exit_with_error("vault_start", &e, 1));
        watch_session(Arc::clone(&vault.broker), config.name)
            .unwrap_or_else(|e| exit_with_error("session_watch", &e, 1));
        let served = serve(
            Arc::new(dispatcher(config, &data, Some(vault.window))),
            io::BufReader::new(io::stdin()),
            io::stdout(),
            false,
        );
        std::process::exit(host::end_host(
            served.is_ok(),
            &vault.broker,
            &vault.ssh,
            &vault.siblings,
        ));
    }

    let code = run_cli_delivered(
        &dispatcher(config, &data, None),
        args.into_iter(),
        &mut io::stdin(),
        &mut io::stdout(),
        &mut io::stderr(),
    );
    std::process::exit(code);
}

/// The contract, the version and the help: an agent may read them before the app ever ran.
fn without_a_store(
    args: &[String],
    config: &EngineConfig,
    out: &mut dyn Write,
    usage_out: &mut dyn Write,
) -> Option<i32> {
    if let Some(written) = handle_read_only_entry(args, config.contract, out) {
        return Some(written.unwrap_or(1));
    }
    read_only_reply(args, config.version, config.usage, out, usage_out)
}

/// The part of the OS credential store named `namespace`.
fn store(namespace: &str) -> Result<Store, String> {
    let namespace = Namespace::new(namespace).map_err(|e| e.to_string())?;
    Ok(Store::open(Config::new(namespace)))
}

/// Where this device's own vault key is kept.
fn vault_key(config: &VaultConfig) -> Result<OsKeyStore, String> {
    Ok(OsKeyStore::new(
        store(&config.credentials.vault)?,
        config.credentials.key_account,
    ))
}

fn vault_file(files: &VaultFiles, data: &Path) -> PathBuf {
    data.join(files.vault_dir).join(files.vault_file)
}

/// The paired browsers in the OS credential store.
struct StoredPairings(Store);

/// The account the pairing record is kept under.
const PAIRINGS_ACCOUNT: &str = "paired-browsers";

impl PairingStore for StoredPairings {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        self.0
            .get(PAIRINGS_ACCOUNT)
            .map(|found| found.map(|secret| secret.expose_bytes().to_vec()))
            .map_err(|e| e.to_string())
    }

    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        let secret = rightkit_credentials::Secret::from_bytes(bytes.to_vec());
        self.0
            .set(PAIRINGS_ACCOUNT, &secret)
            .map_err(|e| e.to_string())
    }
}

/// A small private file, replaced whole.
struct StoredFile(PathBuf);

impl PairingStore for StoredFile {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(&self.0) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        rightkit_fs::atomic_write_private(&self.0, bytes).map_err(|e| e.to_string())
    }
}

/// The passkey list teller, on Windows, for an app that names a provider program.
fn passkey_sync(config: &VaultConfig) -> Result<Option<Arc<PasskeySync>>, String> {
    let Some(program) = config.passkey_sync.filter(|_| cfg!(windows)) else {
        return Ok(None);
    };
    let engine = std::env::current_exe().map_err(|e| e.to_string())?;
    let folder = engine.parent().ok_or("the engine has no folder")?;
    Ok(Some(PasskeySync::new(run_program(folder.join(program)))))
}

#[cfg(target_os = "macos")]
struct MacosAutofillKeySync(AutofillKeychain);

#[cfg(target_os = "macos")]
impl AutofillKeySync for MacosAutofillKeySync {
    fn enrolled(&self, vault_file: &Path, account: &str) -> Option<Presence> {
        use rightkit_password_vault::device::{enrolled_method, Method};
        match enrolled_method(vault_file, account)? {
            Method::TouchId => Some(Presence::Fingerprint),
            Method::MacPassword => Some(Presence::LoginPassword),
            Method::Hello | Method::None => None,
        }
    }

    fn store_root_key(&self, key: &[u8; 32]) -> Result<(), String> {
        self.store_root_key_for(key, Presence::Fingerprint)
    }

    fn store_root_key_for(&self, key: &[u8; 32], presence: Presence) -> Result<(), String> {
        use rightkit_credentials::macos::{set_group_secret, GroupPresence};
        set_group_secret(
            self.0.access_group,
            self.0.service,
            self.0.account,
            key,
            match presence {
                Presence::Fingerprint => GroupPresence::BiometryCurrentSet,
                Presence::LoginPassword => GroupPresence::UserPresence,
            },
        )
        .map_err(|e| e.to_string())
    }

    fn remove_root_key(&self) -> Result<(), String> {
        rightkit_credentials::macos::delete_group_secret(
            self.0.access_group,
            self.0.service,
            self.0.account,
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    }
}

/// The AutoFill copy, on macOS, for an app that names a group.
fn autofill_copy(config: &VaultConfig, data: &Path) -> Option<Arc<AutofillCopy>> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let (group, file) = config.autofill_copy?;
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    #[cfg(target_os = "macos")]
    let key_sync: Option<Arc<dyn AutofillKeySync>> = config
        .autofill_keychain
        .map(|kc| Arc::new(MacosAutofillKeySync(kc)) as Arc<dyn AutofillKeySync>);
    #[cfg(not(target_os = "macos"))]
    let key_sync: Option<Arc<dyn AutofillKeySync>> = None;
    Some(AutofillCopy::new_with_key_sync(
        vault_file(&config.files, data),
        group_container_file(&home, group, file),
        key_sync,
    ))
}

/// The vault command set over the vault file under the app data root, this device's own key in the OS credential
/// store. Fresh vaults always use the native SQLite record store.
fn vault_commands(
    config: &VaultConfig,
    data: &Path,
    hook: Arc<dyn AgentHook>,
) -> Result<VaultCommands, String> {
    vault_commands_with_store(
        &config.files,
        data,
        KdfParams::recommended(),
        Box::new(vault_key(config)?),
        hook,
    )
}

fn vault_commands_with_store(
    files: &VaultFiles,
    data: &Path,
    kdf: KdfParams,
    key_store: Box<dyn DeviceKeyStore>,
    hook: Arc<dyn AgentHook>,
) -> Result<VaultCommands, String> {
    rightkit_fs::ensure_private_dir(&data.join(files.vault_dir)).map_err(|e| e.to_string())?;
    Ok(VaultCommands::new(vault_file(files, data), kdf, key_store)
        .with_record_store()
        .with_agent(hook))
}

/// Hosts the vault as the per-user local service on the app's suite. Every caller must carry the app's signing
/// identity.
fn start_broker(
    engine: &EngineConfig,
    config: &VaultConfig,
    data: &Path,
    hook: Arc<dyn AgentHook>,
) -> Result<Arc<Broker>, String> {
    let names = &config.broker;
    // The third label: the agent endpoint may call the agent methods only (never decide, pair or reveal).
    let broker = BrokerConfig::new(
        &names.service,
        engine.version,
        names.window_app,
        names.cli_app,
        config.signers.clone(),
    )
    .agent_app(names.agent_app)
    // The fourth: the browser native messaging host, `EXTENSION_METHODS` only.
    .extension_app(names.extension_app)
    // The real window uses the private sidecar channel, never a claimed local service label. Plaintext CLI
    // request/result is deliberately not served by this assembly; agents use the typed connector endpoint.
    .stdio_owner(crate::sibling::sibling_file(config.browser.program));
    host::start_broker(&config.suite, vault_commands(config, data, hook)?, broker)
}

fn sibling(engine: &EngineConfig, names: &SiblingNames, signers: &PeerPolicy) -> SiblingService {
    SiblingService {
        service: names.service.clone(),
        app: names.app.to_string(),
        program: names.program.to_string(),
        version: engine.version.to_string(),
        signers: signers.clone(),
    }
}

/// What runs beside the vault for as long as the engine does.
struct Vault {
    broker: Arc<Broker>,
    /// The window's command set: the vault's own methods and those of every feature.
    window: Arc<dyn CommandSet>,
    ssh: SshHost,
    /// The endpoints of the passkey provider and the browser host.
    siblings: Vec<Service>,
}

/// Puts the engine together. Each feature gets the vault through the hook and adds its methods to the window's
/// command set alone; what an agent, the command line or the browser may call is the broker's own list.
fn start_vault(engine: &EngineConfig, config: &VaultConfig, data: &Path) -> Result<Vault, String> {
    let files = &config.files;
    // The standard connectors over the system HTTP transport. No custom connector definitions yet: the owner's
    // trusted store for them does not exist, so the list is empty rather than read from anywhere else.
    let fill_queue = Arc::new(BrowserFillQueue::new());
    let agent = AgentEngine::new(AgentConfig {
        transport: Arc::new(HttpTransport::new()),
        custom_connectors: Vec::new(),
        clock: None,
        halt_marker: Some(data.join(files.vault_dir).join(files.halt_file)),
    })
    .map_err(|e| format!("agent engine: {e}"))?
    .with_fill_sink(Arc::clone(&fill_queue) as Arc<dyn rightkit_vault_agent::FillSink>);
    let agent = Arc::new(agent);
    let ssh = SshHost::start(
        agent_ssh::ssh_directory(Arc::clone(&agent)),
        data.join(files.ssh_dir),
        config.ssh_pipe_prefix,
    )?;
    let sync_config = DriverConfig {
        vault_file: vault_file(files, data),
        settings_dir: data.join(files.sync_dir),
        store: store(&config.credentials.sync)?,
        device_key: Arc::new(vault_key(config)?),
        format_prefix: config.format_prefix.to_string(),
        notice: engine.notice,
        connect: https(),
    };
    let sync = SyncHost::new_record_store(sync_config);
    let workload = WorkloadHost::new(
        data.join(files.workload_dir),
        store(&config.credentials.workload)?,
    )?;
    // An import or a passkey writes the vault without the window's own save, so sync is told.
    let changed: Changed = {
        let sync = Arc::clone(&sync);
        Arc::new(move || sync.changed())
    };
    let import = ImportHost::new(data, config.exporter, Arc::clone(&changed));
    let health = HealthHost::new();
    let passkeys = PasskeyHost::new(changed);
    let browser = BrowserGuard::new();
    let pairing = BrowserPairing::new(Box::new(StoredPairings(store(
        &config.credentials.browser,
    )?)));

    let mut inner = agent_ssh::notifying_hook(agent, ssh.wake());
    inner = workload.hook(sync.hook(inner));
    inner = hook(health.clone(), hook(import.clone(), inner));
    let aliases = AliasHost::new();
    // The window's grant calls go to the hook as it stands here; the layers added below watch agents only.
    let grants = GrantHost::new(Arc::clone(&inner));
    inner = hook(aliases.clone(), hook(grants.clone(), inner));
    inner = hook(pairing.clone(), inner);
    if let Some(copy) = autofill_copy(config, data) {
        copy.serve_backup_state({
            let sync = Arc::clone(&sync);
            Arc::new(move || sync.is_backed_up())
        });
        copy.keep_current(engine.notice)?;
        // A vault set aside takes its copy and key with it at once, not at the next look.
        sync.on_vault_gone({
            let copy = Arc::clone(&copy);
            let notice = engine.notice;
            Arc::new(move || {
                if copy.refresh().is_err() {
                    notice("the AutoFill copy of the old vault could not be removed");
                }
            })
        });
        inner = hook(copy, inner);
    }
    if let Some(sync) = passkey_sync(config)? {
        sync.keep_told(engine.notice)?;
        inner = hook(sync, inner);
    }
    // Outermost: it sees every agent call, to tell the browser extension whether an agent is at work.
    inner = browser.hook(hook(passkeys.clone(), inner));

    let broker = start_broker(engine, config, data, inner)?;
    passkeys.serve_unlock(broker.command_set());
    passkeys.serve_backup_state({
        let sync = Arc::clone(&sync);
        Arc::new(move || sync.is_backed_up())
    });
    let watching = Arc::clone(&browser);
    pairing.serve_popup(PopupVault {
        // Through sync, so it runs while only the extension is open and sends what the pop-up writes.
        commands: sync.commands(broker.command_set()),
        never: Box::new(StoredFile(
            data.join(files.vault_dir).join(files.never_file),
        )),
        agent_at_work: Arc::new(move || watching.busy()),
        recent: Box::new(StoredFile(
            data.join(files.vault_dir).join(files.recent_file),
        )),
        copy: Arc::new(|value| {
            rightkit_clipboard::copy_secret(value, CLEAR_AFTER)
                .map(|_| ())
                .map_err(|e| e.to_string())
        }),
        fill_queue: Some(fill_queue),
    });
    let siblings = vec![
        browser.start(
            &config.suite,
            &sibling(engine, &config.browser, &config.signers),
            pairing.clone(),
        )?,
        passkeys.start(
            &config.suite,
            &sibling(engine, &config.passkeys, &config.signers),
        )?,
    ];
    let window = agent_ssh::system_ssh_commands(broker.command_set());
    let window = workload.commands(sync.commands(window));
    let window = commands(aliases, commands(grants, commands(pairing, window)));
    let window: Arc<dyn CommandSet> = Arc::new(AccountCommands::new(
        commands(health, commands(import, window)),
        ServiceTransport,
    ));
    Ok(Vault {
        window,
        broker,
        ssh,
        siblings,
    })
}

/// The one dispatcher behind both surfaces. `vault` is the vault command set the broker shares with the window
/// (stdio only); the one-shot command line has none.
fn dispatcher(
    config: &EngineConfig,
    data: &Path,
    vault: Option<Arc<dyn CommandSet>>,
) -> Dispatcher {
    let root = data.display().to_string();
    let (name, version, identity) = (config.name, config.version, config.identity);
    let dispatcher = Dispatcher::new(name, version).with_doctor(Arc::new(
        move |dry_run: bool, methods: &[String]| {
            json!({
                "ok": true,
                "engine": name,
                "identity": identity(),
                "version": version,
                "contract_version": CONTRACT_VERSION,
                "app_data": root,
                "dry_run": dry_run,
                "methods": methods,
            })
        },
    ));
    let dispatcher = dispatcher.with(Arc::new((config.browsers)(data, vault.is_some())));
    match vault {
        Some(vault) => dispatcher.with(vault),
        None => dispatcher,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> EngineConfig {
        EngineConfig {
            name: "sample-engine",
            version: "1.2.3",
            usage: "usage: sample-engine",
            contract: || Err("no contract".to_string()),
            data_root: || Err("no store may open here".to_string()),
            identity: || "sample",
            browsers: |data, window| {
                BrowserCommands::new(
                    "com.example.vault",
                    "sample-host",
                    data.join("hosts"),
                    false,
                    "refused",
                )
                .serve_changes(window)
            },
            vault: || Err("no vault may open here".to_string()),
            notice: |_| {},
        }
    }

    // `pairing` builds without the host crate, so the two spell the gate's methods apart.
    #[test]
    fn the_host_and_the_engine_name_the_pairing_checks_alike() {
        assert_eq!(
            crate::pairing::AUTHORIZE,
            rightkit_vault_native_host::upstream::AUTHORIZE
        );
        assert_eq!(
            crate::pairing::PAIR,
            rightkit_vault_native_host::upstream::PAIR
        );
    }

    #[test]
    fn the_window_may_call_exactly_these_methods() {
        let mut listed = window_methods();
        listed.sort_unstable();
        let mut expected = vec![
            "doctor",
            "browser.status",
            "browser.install",
            "browser.remove",
            "vault.status",
            "vault.create",
            "vault.account.create",
            "vault.account.sign_in",
            "vault.account.browser_begin",
            "vault.account.browser_finish",
            "vault.account.browser_open",
            "vault.account.browser_cancel",
            "vault.account.reset_page",
            "vault.unlock",
            "vault.unlock_device",
            "vault.enroll_device",
            "vault.unenroll_device",
            "vault.lock",
            "vault.change_password",
            "vault.collections",
            "vault.collection.add",
            "vault.list",
            "vault.get",
            "vault.matches",
            "vault.reveal",
            "vault.totp",
            "vault.capture.take",
            "vault.save",
            "vault.delete",
            "vault.generate",
            "vault.conflicts",
            "vault.resolve",
            "vault.import.preview",
            "vault.import.commit",
            "vault.export.sealed",
            "vault.health.report",
            "vault.health.breach_check",
            "vault.sync.status",
            "vault.sync.now",
            "vault.sync.devices",
            "vault.sync.pair_begin",
            "vault.sync.pair_confirm",
            "vault.sync.revoke",
            "vault.sync.configure",
            "vault.sync.set_token",
            "vault.sync.join_begin",
            "vault.sync.join_offer",
            "vault.sync.join_confirm",
            "vault.sync.join_countersign",
            "vault.sync.join_finish",
            "vault.sync.sign_in",
            "vault.sync.sign_in_begin",
            "vault.sync.sign_in_finish",
            "vault.sync.take_header",
            "vault.sync.set_aside",
            "vault.recovery.kit",
            "vault.recovery.status",
            "vault.recovery.setup",
            "vault.recovery.rotate",
            "vault.recovery.reset",
            "vault.recovery.passkey",
            "vault.backup.export",
            "vault.backup.restore",
            "vault.agent.approvals",
            "vault.agent.decide",
            "vault.agent.principals",
            "vault.agent.pair",
            "vault.agent.revoke",
            "vault.agent.receipts",
            "vault.workload.catalog",
            "vault.workload.list",
            "vault.workload.begin",
            "vault.workload.reveal",
            "vault.workload.issue",
            "vault.workload.revoke",
            "vault.workload.revocations",
            "vault.agent.grants",
            "vault.agent.halt",
            "vault.agent.resume",
            "vault.attachment.add",
            "vault.attachment.remove",
            "vault.attachment.save",
            "vault.attachments",
            "vault.backup.configure",
            "vault.backup.drill",
            "vault.backup.run",
            "vault.backup.status",
            "vault.defaults.get",
            "vault.defaults.set",
            "vault.edit",
            "vault.events",
            "vault.export.open",
            "vault.form",
            "vault.forms",
            "vault.generate.passphrase",
            "vault.generate.pin",
            "vault.generate.username",
            "vault.generated.clear",
            "vault.generated.forget",
            "vault.generated.keep",
            "vault.generated.list",
            "vault.generated.reveal",
            "vault.health.dev_files",
            "vault.browser.pairings",
            "vault.browser.pair_decide",
            "vault.browser.unpair",
            "vault.browser.never_list",
            "vault.browser.never_remove",
            "vault.alias.providers",
            "vault.alias.create",
            "vault.grant.list",
            "vault.grant.show",
            "vault.grant.revoke",
            "vault.grant.log",
            "vault.agent.ssh_system",
            "vault.agent.ssh_system.set",
            "vault.hotp",
            "vault.item_type.new",
            "vault.owner.decide",
            "vault.owner.pending",
            "vault.recovery_code.replace",
            "vault.recovery_code.status",
            "vault.recovery_code.take",
            "vault.search",
            "vault.templates",
            "vault.trash",
            "vault.trash.list",
            "vault.trash.purge",
            "vault.trash.restore",
            "vault.travel.leave",
            "vault.travel.return",
            "vault.travel.status",
            "vault.validate",
            "vault.version.restore",
            "vault.version.reveal",
            "vault.versions",
            "vault.versions.clear",
            "vault.extension.decide",
            "vault.extension.refuse",
            "vault.extension.unlock",
            "vault.keep_unlocked",
            "vault.keep_unlocked.set",
        ];
        expected.sort_unstable();
        assert_eq!(listed, expected);
    }

    #[test]
    fn the_one_shot_command_line_has_no_vault_and_changes_no_browser() {
        let methods = dispatcher(&config(), Path::new("data"), None).methods();
        assert!(!methods.iter().any(|method| method.starts_with("vault.")));
        assert!(methods.iter().any(|method| method == STATUS));
        assert!(!methods
            .iter()
            .any(|method| method == INSTALL || method == REMOVE));
    }

    #[test]
    fn the_engine_serves_only_with_a_launch_secret_of_its_parents() {
        let fresh = new_launch_secret().ok();
        assert_ne!(fresh, new_launch_secret().ok());
        assert!(require_launch_secret(fresh).is_ok());
        for bad in [
            None,
            Some(""),
            Some("1"),
            Some("c2hvcnQ="),
            Some("not base64 !"),
        ] {
            assert!(
                require_launch_secret(bad.map(str::to_string)).is_err(),
                "{bad:?}"
            );
        }
        assert!(require_parent_signed(None).is_ok());
        #[cfg(any(target_os = "macos", windows))]
        {
            use rightkit_daemon::SigningIdentity::{MacTeamId, WindowsCommonName};
            // Gate, which starts these tests, is signed by the suite itself: these are signers of nothing.
            let policy = PeerPolicy::signed_by(MacTeamId("ABC1234567".to_string()))
                .or_signed_by(WindowsCommonName("Example Signer LLC".to_string()));
            assert!(require_parent_signed(Some(&policy)).is_err());
        }
    }

    #[test]
    fn version_help_and_contract_are_answered_without_a_store() {
        let answer = |words: &[&str]| {
            let args: Vec<String> = words.iter().map(|word| word.to_string()).collect();
            let (mut out, mut usage) = (Vec::new(), Vec::new());
            without_a_store(&args, &config(), &mut out, &mut usage).map(|code| (code, out, usage))
        };
        assert!(matches!(answer(&["--version"]), Some((0, out, _)) if !out.is_empty()));
        assert!(matches!(answer(&["--help"]), Some((0, _, usage)) if !usage.is_empty()));
        assert!(answer(&["contract"]).is_some());
        assert!(answer(&["doctor"]).is_none());
        assert!(answer(&["--stdio"]).is_none());
        assert!(answer(&[]).is_none());
    }

    #[derive(Default, Clone)]
    struct MemKeyStore(Arc<std::sync::Mutex<Option<Vec<u8>>>>);

    impl DeviceKeyStore for MemKeyStore {
        fn load(&self) -> Result<Option<zeroize::Zeroizing<Vec<u8>>>, String> {
            Ok(self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
                .map(zeroize::Zeroizing::new))
        }

        fn save(&self, key: &[u8]) -> Result<(), String> {
            *self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(key.to_vec());
            Ok(())
        }

        fn clear(&self) -> Result<(), String> {
            *self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            Ok(())
        }
    }

    #[derive(Default)]
    struct MemCredBackend(std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>);

    impl rightkit_credentials::Backend for MemCredBackend {
        fn name(&self) -> &'static str {
            "memory"
        }

        fn get(
            &self,
            _: &Namespace,
            account: &str,
            _: rightkit_credentials::Interaction,
        ) -> rightkit_credentials::Result<Option<rightkit_credentials::Secret>> {
            Ok(self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(account)
                .cloned()
                .map(rightkit_credentials::Secret::from_bytes))
        }

        fn exists(
            &self,
            _: &Namespace,
            account: &str,
            _: rightkit_credentials::Interaction,
        ) -> rightkit_credentials::Result<bool> {
            Ok(self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_key(account))
        }

        fn set(
            &self,
            _: &Namespace,
            account: &str,
            secret: &rightkit_credentials::Secret,
            _: rightkit_credentials::Interaction,
        ) -> rightkit_credentials::Result<()> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(account.to_string(), secret.expose_bytes().to_vec());
            Ok(())
        }

        fn add_if_absent(
            &self,
            ns: &Namespace,
            account: &str,
            secret: &rightkit_credentials::Secret,
            mode: rightkit_credentials::Interaction,
        ) -> rightkit_credentials::Result<bool> {
            if self.exists(ns, account, mode)? {
                return Ok(false);
            }
            self.set(ns, account, secret, mode)?;
            Ok(true)
        }

        fn delete(
            &self,
            _: &Namespace,
            account: &str,
            _: rightkit_credentials::Interaction,
        ) -> rightkit_credentials::Result<bool> {
            Ok(self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(account)
                .is_some())
        }
    }

    struct NoAgent;

    impl AgentHook for NoAgent {
        fn call(
            &self,
            _: &rightkit_password_vault::engine::Caller<'_>,
            _: &str,
            _: &serde_json::Value,
            _: &rightkit_password_vault::engine::VaultAccess<'_>,
        ) -> rightkit_password_vault::engine::JobResult<serde_json::Value> {
            Err(rightkit_password_vault::engine::JobError::new(
                "unknown_method",
                "no agent",
            ))
        }
    }

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn create(tag: &str) -> Result<Self, Box<dyn std::error::Error>> {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "rk-vault-engine-{tag}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir)?;
            Ok(Self(dir))
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // rk-test: contract
    #[test]
    fn fresh_assembly_vault_defaults_to_native_record_store(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = TempRoot::create("default-rs")?;
        let keys = MemKeyStore::default();
        let cmds = vault_commands_with_store(
            &VaultFiles::STANDARD,
            &root.0,
            KdfParams::minimum(),
            Box::new(keys.clone()),
            Arc::new(NoAgent),
        )?;
        let sink: rightkit_password_vault::engine::Sink = Arc::new(|_| {});
        cmds.call(
            "vault.create",
            &json!({ "account_id": "made-up-account", "password": "synthetic default record store" }),
            false,
            &sink,
        )?;
        let path = vault_file(&VaultFiles::STANDARD, &root.0);
        let raw = std::fs::read(&path)?;
        assert!(
            raw.starts_with(b"SQLite format 3\0"),
            "assembly default fresh vault must be SQLite record store"
        );

        let cols = cmds.call("vault.collections", &json!({}), false, &sink)?;
        let col = cols["collections"][0]["id"]
            .as_str()
            .ok_or("missing collection id")?;
        let saved = cmds.call(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Default SQLite Login",
                "origins": ["https://default.example.test"],
                "fields": {},
                "secrets": { "password": "synthetic-default-pw" },
            }),
            false,
            &sink,
        )?;
        let id = saved["id"].as_str().ok_or("missing item id")?;

        // Reopen through a fresh command set using the same default assembly path.
        let reopened = vault_commands_with_store(
            &VaultFiles::STANDARD,
            &root.0,
            KdfParams::minimum(),
            Box::new(keys),
            Arc::new(NoAgent),
        )?;
        reopened.call(
            "vault.unlock",
            &json!({ "password": "synthetic default record store" }),
            false,
            &sink,
        )?;
        let got = reopened.call("vault.get", &json!({ "id": id }), false, &sink)?;
        assert_eq!(got["title"], "Default SQLite Login");
        Ok(())
    }

    // rk-test: contract
    #[test]
    fn existing_portable_vault_opens_without_on_device_migration(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = TempRoot::create("no-migrate")?;
        let path = vault_file(&VaultFiles::STANDARD, &root.0);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut legacy = rightkit_password_vault::Vault::create(
            &path,
            "synthetic portable vault",
            "Personal",
            KdfParams::minimum(),
        )?;
        let col = legacy.collections()?.remove(0).id;
        legacy.save(
            rightkit_password_vault::ItemDraft {
                id: None,
                collection: col,
                kind: rightkit_password_vault::ItemKind::Login,
                title: "Portable Entry".into(),
                username: None,
                origins: vec!["https://portable.example.test".into()],
                fields: Default::default(),
                secrets: std::collections::BTreeMap::from([(
                    "password".into(),
                    rightkit_password_vault::SecretString::new("synthetic-portable-pw".into()),
                )]),
                meta: None,
                keep_history: true,
            },
            1,
        )?;
        drop(legacy);

        let keys = MemKeyStore::default();
        let cmds = vault_commands_with_store(
            &VaultFiles::STANDARD,
            &root.0,
            KdfParams::minimum(),
            Box::new(keys),
            Arc::new(NoAgent),
        )?;
        let sink: rightkit_password_vault::engine::Sink = Arc::new(|_| {});
        cmds.call(
            "vault.unlock",
            &json!({ "password": "synthetic portable vault" }),
            false,
            &sink,
        )?;
        let listed = cmds.call("vault.list", &json!({}), false, &sink)?;
        assert_eq!(listed["items"][0]["title"], "Portable Entry");
        // No on-device legacy migration: file stays portable JSON rather than silently rewritten.
        let bytes = std::fs::read(&path)?;
        assert!(!bytes.starts_with(b"SQLite format 3\0"));
        Ok(())
    }

    // rk-test: contract
    #[test]
    fn assembly_restore_installs_native_record_store_by_default(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let src = TempRoot::create("restore-src")?;
        let dst = TempRoot::create("restore-dst")?;
        let src_vault_path = vault_file(&VaultFiles::STANDARD, &src.0);
        if let Some(parent) = src_vault_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut portable = rightkit_password_vault::Vault::create(
            &src_vault_path,
            "synthetic restore password",
            "Personal",
            KdfParams::minimum(),
        )?;
        let col = portable.collections()?.remove(0).id;
        portable.save(
            rightkit_password_vault::ItemDraft {
                id: None,
                collection: col,
                kind: rightkit_password_vault::ItemKind::Login,
                title: "Restored Into SQLite".into(),
                username: None,
                origins: vec!["https://restore.example.test".into()],
                fields: Default::default(),
                secrets: std::collections::BTreeMap::from([(
                    "password".into(),
                    rightkit_password_vault::SecretString::new("synthetic-restore-pw".into()),
                )]),
                meta: None,
                keep_history: true,
            },
            1,
        )?;
        let expected_bytes = portable.to_bytes()?;
        drop(portable);

        let src_keys = MemKeyStore::default();
        let ns = Namespace::new("app.example.engine-restore-test")?;
        let src_store =
            Store::open(Config::new(ns.clone()).backend(Arc::new(MemCredBackend::default())));
        let src_sync = SyncHost::new_record_store(DriverConfig {
            vault_file: src_vault_path,
            settings_dir: src.0.join(VaultFiles::STANDARD.sync_dir),
            store: src_store,
            device_key: Arc::new(src_keys.clone()),
            format_prefix: "example".into(),
            notice: |_| {},
            connect: https(),
        });
        let src_vault = vault_commands_with_store(
            &VaultFiles::STANDARD,
            &src.0,
            KdfParams::minimum(),
            Box::new(src_keys),
            src_sync.hook(Arc::new(NoAgent)),
        )?;
        let src_cmds = src_sync.commands(Arc::new(src_vault));
        let sink: rightkit_password_vault::engine::Sink = Arc::new(|_| {});
        src_cmds.call(
            "vault.unlock",
            &json!({ "password": "synthetic restore password" }),
            false,
            &sink,
        )?;
        let backup_file = src.0.join("portable.rkbackup");
        src_cmds.call(
            "vault.backup.export",
            &json!({ "path": backup_file }),
            false,
            &sink,
        )?;
        src_cmds.shutdown();

        let dst_keys = MemKeyStore::default();
        let dst_store = Store::open(Config::new(ns).backend(Arc::new(MemCredBackend::default())));
        let dst_vault_path = vault_file(&VaultFiles::STANDARD, &dst.0);
        let dst_sync = SyncHost::new_record_store(DriverConfig {
            vault_file: dst_vault_path.clone(),
            settings_dir: dst.0.join(VaultFiles::STANDARD.sync_dir),
            store: dst_store,
            device_key: Arc::new(dst_keys.clone()),
            format_prefix: "example".into(),
            notice: |_| {},
            connect: https(),
        });
        let dst_vault = vault_commands_with_store(
            &VaultFiles::STANDARD,
            &dst.0,
            KdfParams::minimum(),
            Box::new(dst_keys),
            dst_sync.hook(Arc::new(NoAgent)),
        )?;
        let dst_cmds = dst_sync.commands(Arc::new(dst_vault));
        dst_cmds.call(
            "vault.backup.restore",
            &json!({
                "path": backup_file,
                "password": "synthetic restore password",
            }),
            false,
            &sink,
        )?;
        let restored_raw = std::fs::read(&dst_vault_path)?;
        assert!(restored_raw.starts_with(b"SQLite format 3\0"));
        // `local` is this device's sealed activity log: the unlock and the export above are recorded in it.
        let without_log = |bytes: &[u8]| -> Result<serde_json::Value, serde_json::Error> {
            let mut file: serde_json::Value = serde_json::from_slice(bytes)?;
            if let Some(fields) = file.as_object_mut() {
                fields.remove("local");
                // The vault-wide seal over `manifest`, made afresh when the file is rewritten; the unlock below checks it.
                fields.remove("integrity");
            }
            Ok(file)
        };
        let restored = rightkit_password_vault::Vault::open(&dst_vault_path)?.to_bytes()?;
        assert_eq!(without_log(&restored)?, without_log(&expected_bytes)?);
        dst_cmds.call(
            "vault.unlock",
            &json!({ "password": "synthetic restore password" }),
            false,
            &sink,
        )?;
        let listed = dst_cmds.call("vault.list", &json!({}), false, &sink)?;
        assert_eq!(listed["items"][0]["title"], "Restored Into SQLite");
        dst_cmds.shutdown();
        Ok(())
    }
}
