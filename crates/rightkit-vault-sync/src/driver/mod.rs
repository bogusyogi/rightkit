//! The host of client sync in an app's engine process (feature `driver`): this crate between the unlocked vault and the sync worker.
//!
//! One [`SyncHost`] lives for the engine process. It owns no keys. While the vault is unlocked it runs ONE actor
//! thread that owns the `SyncClient` (device keys, roster, operation log, offline queue) and does all the work:
//! it exports every vault revision as the engine writes it, queues it with `put_revision`, runs a sync pass on a
//! bounded schedule, imports the verified remote revisions into the vault, and answers the window-only
//! `vault.sync.*` methods. When the vault locks (`AgentHook::on_lock`, which runs under the vault lock and so only
//! signals) the actor finishes what it holds, writes its state and exits: no thread exists while locked.
//!
//! Lock order. The actor is the only owner of the client, so there is no client lock. The vault lock is taken by the
//! actor for short pieces only and never while a request waits on the network. Nothing that holds the vault lock
//! (the vault's own dispatch, `on_lock`) ever waits for the actor.
//!
//! Where the pieces come from:
//! * The vault: the `VaultHandle` the vault command set gives its installed hook, passed on by `SyncHook`.
//! * Writes: `SyncCommands` wraps the window's command set. After `vault.save`, `vault.delete` and
//!   `vault.resolve` succeed it exports the revision that was just written (only a head keeps sealed content) and
//!   sends it to the actor. A full reconcile against the vault (at start, on `vault.sync.now` and every tenth pass)
//!   catches any write that did not pass through here.
//! * Settings: `<data>/sync/settings.json`, `{"host": "<bare DNS name>"}`. No file, no sync: status says
//!   `not_configured`. `vault.sync.configure` sets or clears the host; `vault.sync.set_token` stores or clears the
//!   bearer token (write-only: no method returns it). The bearer token is read from the OS credential store on every
//!   request.
//! * Pairing: the approver half is here (`pair_begin`, `pair_confirm`), the joining half is `join` (a device with no
//!   vault yet), the message transport is `relay` and the bundle bytes are [`crate::enroll`]. Either side can carry its
//!   messages through the worker's pairing relay or by copy and paste.
//! * Recovery and backup: `recovery` holds the access recovery code, the Emergency Kit view, the stale-state check
//!   and the encrypted backup, as window-only `vault.recovery.*` and `vault.backup.*` methods.
//! * Automatic backups: `backup`, started when the window learns that the vault is unlocked and one is due.
//! * Attached files: `files` carries the sealed bytes after a pass that finished.
//! * Device keys: 64 random bytes in the OS credential store, never in a file.
//! * State: `<vault file>.sync`, owner-only, written whole with an atomic replace.
//! * Travel: `travel` takes collections and the sync state off the device together and keeps sync off until they return.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::http::{base64_decode, DeviceSession};
use crate::mirror::{
    code_for, encode_state, export_head, load_error as boot_error, Door, Export, Fail, LoadError,
    Mirror,
};
use crate::transport::Live;
use crate::{
    Action, ApproverSession, Config as SyncConfig, DeviceId, DeviceKeys, Error as SyncError,
    FileStore, HttpSyncServer, PairingOffer, PairingRequest, PairingReveal, RosterEntry,
    SyncClient, SyncServer, TokenSource, TransportError, MAX_WRONG_CODES,
};
use rightkit_credentials::Store;
use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, DeviceKeyStore, EngineUse, JobError, JobResult, Sink,
    VaultAccess, VaultHandle, AGENT_COLLECTION,
};
use rightkit_password_vault::{RootKey, Vault};
use serde_json::{json, Value};
use zeroize::Zeroizing;

mod aside;
mod backup;
mod files;
pub use crate::header;
pub use aside::unsent_in;
mod join;
mod recovery;
mod relay;
mod travel;

use crate::header::{hex_array, hex_decode, hex_encode, nonce16, random_array, sha256, Header};
use crate::worker_auth::settle_rotate;
use crate::{recovery_device_keys, seal_bundle, BundleContents, EnrollTranscript};
use relay::{Credential, Invitation, Relay, RelayError, Role};

fn vault_install_error(err: impl std::fmt::Display) -> JobError {
    refuse(
        "state",
        format!("the vault file could not be written: {err}"),
    )
}

/// Failure during final vault publication, distinguishing whether the target file may already
/// have been atomically replaced so callers never wipe keychain/sync state after an uncertain commit.
#[derive(Debug)]
pub(super) struct InstallFailure {
    pub(super) error: JobError,
    pub(super) uncertain_publish: bool,
}

impl InstallFailure {
    fn clean(error: JobError) -> Self {
        Self {
            error,
            uncertain_publish: false,
        }
    }

    fn uncertain(error: JobError) -> Self {
        Self {
            error,
            uncertain_publish: true,
        }
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
struct PreparedNativeVault {
    writer: rightkit_fs::AtomicWriter,
    digest: (String, u64),
}

#[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
impl PreparedNativeVault {
    fn new(target: &Path, bytes: &[u8]) -> JobResult<Self> {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let parent = target
            .parent()
            .ok_or_else(|| vault_install_error("missing vault directory"))?;
        rightkit_fs::ensure_private_dir(parent).map_err(vault_install_error)?;
        let folder =
            parent.join(crate::random_id(".record-restore-").map_err(vault_install_error)?);
        std::fs::create_dir(&folder).map_err(vault_install_error)?;
        let scratch = Scratch(folder);
        rightkit_fs::ensure_private_dir(&scratch.0).map_err(vault_install_error)?;
        let staged = scratch.0.join("records");
        Vault::open_from_bytes(bytes)
            .and_then(|v| v.stage_record_store(&staged))
            .map_err(vault_install_error)?;
        let digest =
            rightkit_fs::digest::sha256_file_with_len(&staged).map_err(vault_install_error)?;
        let mut input = std::fs::File::open(&staged).map_err(vault_install_error)?;
        let mut writer =
            rightkit_fs::AtomicWriter::create_new_private(target).map_err(vault_install_error)?;
        std::io::copy(&mut input, &mut writer.writer()).map_err(vault_install_error)?;
        Ok(Self { writer, digest })
    }

    fn publish(self) -> Result<(), InstallFailure> {
        self.writer
            .commit_checked(|path| {
                if rightkit_fs::digest::sha256_file_with_len(path)? == self.digest {
                    Ok(())
                } else {
                    Err(std::io::Error::other(
                        "native restore candidate did not verify",
                    ))
                }
            })
            .map_err(|err| {
                if err.target_replaced() {
                    InstallFailure::uncertain(vault_install_error(
                        "native vault may already be published; reopen it before retrying",
                    ))
                } else {
                    InstallFailure::clean(vault_install_error(err))
                }
            })
    }
}

#[cfg(not(all(not(target_arch = "wasm32"), feature = "record-store")))]
enum PreparedNativeVault {}

#[cfg(not(all(not(target_arch = "wasm32"), feature = "record-store")))]
impl PreparedNativeVault {
    fn publish(self) -> Result<(), InstallFailure> {
        match self {}
    }
}

/// Window-only methods. They are registered on the window's stdio command set only: the broker lists none of them,
/// so neither the CLI label nor the agent label can reach them.
pub const SYNC_METHODS: &[&str] = &[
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
    "vault.recovery.kit",
    "vault.recovery.status",
    "vault.recovery.setup",
    "vault.recovery.rotate",
    "vault.recovery.reset",
    "vault.recovery.passkey",
    "vault.backup.export",
    "vault.backup.restore",
    "vault.backup.configure",
    "vault.backup.status",
    "vault.backup.run",
    "vault.backup.drill",
    "vault.travel.status",
    "vault.travel.leave",
    "vault.travel.return",
    "vault.sync.sign_in",
    "vault.sync.sign_in_begin",
    "vault.sync.sign_in_finish",
    "vault.sync.take_header",
    "vault.sync.set_aside",
];

/// The part of [`SYNC_METHODS`] a window may ask by itself, on a timer. It does not keep the vault unlocked.
const WATCHING_METHODS: &[&str] = &[
    "vault.sync.status",
    "vault.sync.devices",
    "vault.recovery.status",
    "vault.backup.status",
    "vault.travel.status",
];

/// What a locked window may still ask while the extension holds the keys: what answers without the vault. Every other
/// method of [`SYNC_METHODS`], one added later included, is refused: recovery and joining with `extension_open`, the
/// rest as by a locked vault. `vault.sync.set_aside` is answered before this list: it locks everything itself, and is
/// for somebody who may not be able to unlock. With nothing open, each method answers as it always has, except [`SETTINGS_METHODS`].
const LOCKED_WINDOW_METHODS: &[&str] = &[
    "vault.sync.status",
    "vault.backup.status",
    "vault.travel.status",
];

/// These change the server, the backup folder or what is on this device. Where there is a vault they need the window
/// open, also when nothing at all is open: a locked vault used to answer them and now refuses with `locked`.
const SETTINGS_METHODS: &[&str] = &[
    "vault.sync.configure",
    "vault.sync.set_token",
    "vault.backup.configure",
    "vault.travel.leave",
    "vault.travel.return",
];

/// How often a recovery code's device is put on the device list again after another device changed the list first.
const RECOVERY_TRIES: usize = 3;

/// The part of [`SYNC_METHODS`] that is the recovery lifecycle and backup (`recovery`). They run with no sync actor.
const RECOVERY_METHODS: &[&str] = &[
    "vault.recovery.kit",
    "vault.recovery.status",
    "vault.recovery.setup",
    "vault.recovery.rotate",
    "vault.recovery.reset",
    "vault.recovery.passkey",
    "vault.backup.export",
    "vault.backup.restore",
    "vault.backup.configure",
    "vault.backup.status",
    "vault.backup.run",
    "vault.backup.drill",
];

/// The part of [`SYNC_METHODS`] that joins this device to an existing account. They run with no vault and no sync actor.
const JOIN_METHODS: &[&str] = &[
    "vault.sync.join_begin",
    "vault.sync.join_offer",
    "vault.sync.join_confirm",
    "vault.sync.join_countersign",
    "vault.sync.join_finish",
    "vault.sync.sign_in",
    "vault.sync.sign_in_begin",
    "vault.sync.sign_in_finish",
    "vault.sync.take_header",
];

/// The longest bearer token `vault.sync.set_token` stores.
const MAX_TOKEN_BYTES: usize = 4096;

/// The accounts in `DriverConfig::store` for this device's sync keys and the sync bearer token.
const DEVICE_KEY_ACCOUNT: &str = "device-keys";
const TOKEN_ACCOUNT: &str = "sync-token";

const SETTINGS_FILE: &str = "settings.json";

/// The vault's own methods that write one item, named by `id`. The revision they wrote is exported right after.
const ITEM_WRITES: &[&str] = &[
    "vault.edit",
    "vault.version.restore",
    "vault.versions.clear",
    "vault.trash",
    "vault.trash.restore",
    "vault.attachment.add",
    "vault.attachment.remove",
    "vault.hotp",
    "vault.recovery_code.take",
    "vault.recovery_code.replace",
];
/// The ones that can write or delete more than one thing: the whole vault is compared again.
const WIDE_WRITES: &[&str] = &["vault.trash.purge", "vault.collection.add"];

/// Longest wait between two sync passes while unlocked.
const TICK: Duration = Duration::from_secs(60);
/// Shortest gap between two passes when a write asks for one: writes that come together go out together.
const MIN_GAP: Duration = Duration::from_millis(50);
/// The gap while there are files left to send or fetch.
const FILE_GAP: Duration = Duration::from_secs(5);
/// The gap when the live line asks for a pass: a server that says so without end does not get one without end.
const LIVE_GAP: Duration = Duration::from_millis(150);
/// A wait that ends sooner than this with nothing new is not one: the server does not hold requests open.
const LIVE_SHORTEST: Duration = Duration::from_secs(5);
/// The gap before the live line is asked again after it failed.
const LIVE_RETRY: Duration = Duration::from_secs(10);
/// Numbers the waits on live lines, so that one of an earlier actor is not taken for this one's.
static LIVE_WAITS: AtomicU64 = AtomicU64::new(0);

/// This actor's place on the server's live line. The waiting itself is on a thread that holds no key and ends with the
/// actor's stop flag.
#[derive(Default)]
struct LiveLine {
    mark: Option<String>,
    waiting: Option<u64>,
    asked: Option<Instant>,
    again: Option<Instant>,
    unserved: bool,
}
/// How long a window call waits for the actor (a pass in flight is bounded by the HTTP client's timeouts).
const REPLY_WAIT: Duration = Duration::from_secs(120);
/// A pairing session that is not finished in this time is dropped.
const PAIRING_TTL: Duration = Duration::from_secs(600);

// ---- small helpers --------------------------------------------------------------------------------------------

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn refuse(code: &str, message: impl Into<String>) -> JobError {
    JobError::new(code, message)
}

fn text<'a>(params: &'a Value, name: &str) -> JobResult<&'a str> {
    params
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| refuse("invalid", format!("missing text parameter `{name}`")))
}

/// The new device's request: the web form (`account`, `signKey`, `encKey`, `commit`, hex keys) or the crate's own
/// (`sign_key`, `enc_key`).
fn parse_request(value: &Value) -> Option<PairingRequest> {
    let key = |camel: &str, snake: &str| -> Option<[u8; 32]> {
        value
            .get(camel)
            .or_else(|| value.get(snake))
            .and_then(Value::as_str)
            .and_then(hex_array::<32>)
    };
    Some(PairingRequest {
        account: value.get("account")?.as_str()?.to_string(),
        sign_key: key("signKey", "sign_key")?,
        enc_key: serde_json::from_value(
            value
                .get("encKey")
                .or_else(|| value.get("enc_key"))?
                .clone(),
        )
        .ok()?,
        commit: value.get("commit")?.as_str()?.to_string(),
    })
}

/// The new device's reveal: `{"nonceNew": hex}` (the web form) or the crate's own `{"nonce_new": [..]}`.
fn parse_reveal(value: &Value) -> Option<PairingReveal> {
    let nonce = value.get("nonceNew").or_else(|| value.get("nonce_new"))?;
    Some(PairingReveal {
        nonce_new: nonce16(nonce)?,
    })
}

/// The offer as the web vault reads it (`OfferWire` in `rightkit-vault-wasm`): camelCase, the nonce as hex.
fn offer_value(offer: &PairingOffer) -> Value {
    json!({
        "approver": offer.approver.as_str(),
        "root": offer.root.as_str(),
        "nonceApprover": hex_encode(&offer.nonce_approver),
    })
}

/// A countersignature: hex (what the web vault and `vault.sync.join_countersign` write) or base64 (what the first
/// pairing screen asked for).
fn decode_signature(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    hex_decode(text).or_else(|| base64_decode(text))
}

fn off_status(configured: bool, code: &str, message: &str) -> Value {
    json!({ "configured": configured, "state": "off", "code": code, "message": message })
}

fn sync_refusal(error: SyncError) -> JobError {
    let code = match &error {
        SyncError::Pairing(_) => "pairing",
        other => code_for(other),
    };
    refuse(code, error.to_string())
}

/// Overwrites a buffer that held key material. Best effort: the compiler is asked not to drop the stores.
fn wipe(buffer: &mut [u8]) {
    for byte in buffer.iter_mut() {
        *byte = 0;
    }
    std::hint::black_box(buffer);
}

impl Door for VaultHandle {
    fn with<R>(&mut self, step: impl FnOnce(&mut Vault) -> Result<R, Fail>) -> Result<R, Fail> {
        with_vault(self, step)
    }
}

impl Fail {
    fn from_job(error: JobError) -> Fail {
        if error.code == "locked" {
            Fail::Locked
        } else {
            Fail::Other(error.message)
        }
    }

    fn text(&self) -> String {
        match self {
            Fail::Locked => "the vault is locked".to_string(),
            Fail::Other(message) => message.clone(),
        }
    }

    fn into_job(self) -> JobError {
        match self {
            Fail::Locked => refuse("locked", "the vault is locked"),
            Fail::Other(message) => refuse("error", message),
        }
    }
}

/// Runs `f` on the vault under the vault lock, for `f` only.
fn with_vault<R>(
    handle: &VaultHandle,
    f: impl FnOnce(&mut Vault) -> Result<R, Fail>,
) -> Result<R, Fail> {
    match handle.access().with(|vault| Ok(f(vault))) {
        Ok(inner) => inner,
        Err(job) => Err(Fail::from_job(job)),
    }
}

// ---- what travels between the engine's threads ----------------------------------------------------------------

enum Cmd {
    /// A revision the vault just wrote.
    Put(Export),
    /// An item the vault just deleted.
    Delete {
        collection: String,
        item: String,
    },
    /// A conflict the user just resolved in the vault: the merge revision, or `None` when the merge is a delete.
    Resolve {
        collection: String,
        item: String,
        export: Option<Export>,
    },
    Window {
        method: String,
        params: Value,
        reply: Sender<JobResult<Value>>,
    },
    /// Make this code the account's recovery code: its device replaces the one before it.
    Recovery {
        code: Zeroizing<String>,
        reply: Sender<Result<(), (JobError, bool)>>,
    },
    /// The server was changed and saved: go to it. The window was judged before the change.
    Move {
        host: String,
        reply: Sender<JobResult<Value>>,
    },
    /// The vault changed somewhere this driver does not watch.
    Reconcile,
    /// The window locked while the keys stay held: what it was doing by hand ends.
    WindowLocked,
    /// What the live line answered to the wait of this number.
    Live(u64, Live),
    Stop,
}

// ---- the host -------------------------------------------------------------------------------------------------

struct Running {
    id: u64,
    tx: Sender<Cmd>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// Opens the sync server at a host name for `account`, signing in with `keys` and falling back to the stored token.
pub type Connect = Arc<
    dyn Fn(&str, &str, DeviceKeys, TokenSource) -> Result<Box<dyn SyncServer>, String>
        + Send
        + Sync,
>;

/// What an app decides about its sync host.
pub struct DriverConfig {
    /// The vault file. The sync and recovery state files sit beside it.
    pub vault_file: PathBuf,
    /// The folder of the sync settings file.
    pub settings_dir: PathBuf,
    /// The credential store namespace of this device's sync keys and the bearer token.
    pub store: Store,
    /// Where the vault command set keeps the device Secret Key; joining and restoring save it there.
    /// The host's store of this device's own key, cleared when an interrupted join or restore is rolled back.
    pub device_key: Arc<dyn DeviceKeyStore>,
    /// The app's name in its file formats: `<prefix>-sync/1`, `<prefix>-recovery-state/1`, `<prefix>-backup/1`.
    pub format_prefix: String,
    /// Told what could not be saved when no caller is waiting for an answer. Never a secret.
    pub notice: fn(&str),
    /// [`https`] in an app.
    pub connect: Connect,
}

/// The sync worker over HTTPS ([`HttpSyncServer::first_party_device`]).
pub fn https() -> Connect {
    Arc::new(|host, account, keys, stored| {
        HttpSyncServer::first_party_device(host, account, keys, stored)
            .map(|server| Box::new(server) as Box<dyn SyncServer>)
            .map_err(|e| e.to_string())
    })
}

/// The sync host as the settings file names it, or why the file could not be used.
struct Settings {
    host: Option<String>,
    error: Option<String>,
}

/// The engine-wide sync state. Cheap and inert while the vault is locked.
pub struct SyncHost {
    snapshot_path: PathBuf,
    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    new_record_store: bool,
    /// The vault file: a join writes it, and refuses to when it exists.
    vault_path: PathBuf,
    settings_path: PathBuf,
    settings: Mutex<Settings>,
    store: Store,
    device_key: Arc<dyn DeviceKeyStore>,
    format_prefix: String,
    notice: fn(&str),
    connect: Connect,
    /// The join in progress on this device, if any (it has no vault, so no actor owns it).
    join: Mutex<Option<join::Join>>,
    signing_in: Mutex<Option<join::SigningIn>>,
    join_seq: AtomicU64,
    handle: Mutex<Option<VaultHandle>>,
    ctl: Mutex<Option<Running>>,
    status: Mutex<Value>,
    runs: AtomicU64,
    /// Held by a run from before it reads the state file until it has written it. A run that is still finishing a request
    /// when the vault is unlocked again would otherwise write its older state over the next run's.
    turn: Mutex<()>,
    /// The actor could not start (unreadable state, bad settings, a fork found on restore): not retried until the
    /// vault locks and unlocks again.
    boot_failed: AtomicBool,
    /// A scheduled backup is being made.
    backing_up: AtomicBool,
    /// Held while the vault is moved aside, and while an interrupted move is finished.
    moving: Mutex<()>,
    /// The vault is leaving: no sync run starts.
    leaving: AtomicBool,
    /// Run once a move aside has taken the vault file.
    gone: OnceLock<Arc<dyn Fn() + Send + Sync>>,
}

impl SyncHost {
    pub fn new(config: DriverConfig) -> Arc<SyncHost> {
        Self::new_with_local_layout(config, false)
    }

    /// Use the record transaction for freshly joined or restored native vaults; does not alter the wire protocol.
    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    pub fn new_record_store(config: DriverConfig) -> Arc<SyncHost> {
        Self::new_with_local_layout(config, true)
    }

    fn new_with_local_layout(config: DriverConfig, _new_record_store: bool) -> Arc<SyncHost> {
        let settings_path = config.settings_dir.join(SETTINGS_FILE);
        let (server_host, config_error) = read_settings(&settings_path);
        let status = match (&server_host, &config_error) {
            (_, Some(message)) => off_status(false, "not_configured", message),
            (None, None) => off_status(false, "not_configured", "no sync server is configured"),
            (Some(_), None) => off_status(true, "locked", "sync runs while the vault is unlocked"),
        };
        let host = Arc::new(SyncHost {
            snapshot_path: config.vault_file.with_extension("rkpv.sync"),
            #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
            new_record_store: _new_record_store,
            vault_path: config.vault_file,
            settings_path,
            settings: Mutex::new(Settings {
                host: server_host,
                error: config_error,
            }),
            store: config.store,
            device_key: config.device_key,
            format_prefix: config.format_prefix,
            notice: config.notice,
            connect: config.connect,
            join: Mutex::new(None),
            signing_in: Mutex::new(None),
            join_seq: AtomicU64::new(0),
            handle: Mutex::new(None),
            ctl: Mutex::new(None),
            status: Mutex::new(status),
            runs: AtomicU64::new(0),
            turn: Mutex::new(()),
            boot_failed: AtomicBool::new(false),
            backing_up: AtomicBool::new(false),
            moving: Mutex::new(()),
            leaving: AtomicBool::new(false),
            gone: OnceLock::new(),
        });
        // A move aside that a crash cut short. It is tried again before anything that would make a vault here.
        if aside::finish_pending(&host).is_err() {
            (host.notice)("moving the old vault aside could not be finished");
        }
        host
    }

    /// What else holds a copy of the vault is told before `vault.sync.set_aside` answers. The first one given stays.
    pub fn on_vault_gone(&self, gone: Arc<dyn Fn() + Send + Sync>) {
        self.gone.get_or_init(|| gone);
    }

    /// Marker written before cross-store mutations during join or restore, and removed once
    /// the vault file is published. If a crash leaves this marker with no vault file, the next
    /// fresh join or restore cleans up partial keychain/sync state before proceeding.
    fn pending_install_path(&self) -> PathBuf {
        let mut os = self.vault_path.as_os_str().to_os_string();
        os.push(".pending-install");
        PathBuf::from(os)
    }

    /// True when sync is configured and this vault has an established sync state file.
    pub fn is_backed_up(&self) -> bool {
        self.settings
            .lock()
            .map(|guard| guard.host.is_some())
            .unwrap_or(false)
            && self.snapshot_path.is_file()
    }

    fn begin_install_intent(&self, kind: &str, account: &str) -> JobResult<()> {
        if let Some(dir) = self.vault_path.parent() {
            rightkit_fs::ensure_private_dir(dir).map_err(|e| refuse("state", e.to_string()))?;
        }
        let body = serde_json::to_vec(&json!({
            "format": "rightkit-install-intent/1",
            "kind": kind,
            "account": account,
        }))
        .map_err(|_| refuse("state", "the install intent marker could not be encoded"))?;
        rightkit_fs::atomic::atomic_write_private(&self.pending_install_path(), &body).map_err(
            |e| {
                refuse(
                    "state",
                    format!("the install intent marker could not be written: {e}"),
                )
            },
        )
    }

    fn clear_install_intent(&self) {
        let _ = std::fs::remove_file(self.pending_install_path());
    }

    /// Preserve an existing sync snapshot aside rather than deleting it.
    fn set_aside_snapshot(&self) -> JobResult<Option<PathBuf>> {
        if !self.snapshot_path.exists() {
            return Ok(None);
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let base = self
            .vault_path
            .with_extension(format!("rkpv.sync-before-{now}"));
        let aside = if !base.exists() {
            base
        } else {
            let suffix = crate::random_id("").map_err(|e| {
                refuse(
                    "state",
                    format!("the old sync state could not be put aside: {e}"),
                )
            })?;
            self.vault_path
                .with_extension(format!("rkpv.sync-before-{now}-{suffix}"))
        };
        std::fs::rename(&self.snapshot_path, &aside).map_err(|e| {
            refuse(
                "state",
                format!("the old sync state could not be put aside: {e}"),
            )
        })?;
        Ok(Some(aside))
    }

    /// Reconcile an interrupted join or restore that crashed before publishing the vault file.
    /// Never touches state when a vault file already exists. For a restore marker (or any
    /// unreadable marker), prior sync state is preserved aside rather than deleted.
    fn reconcile_interrupted_install(&self) -> JobResult<()> {
        aside::finish_pending(self)?;
        if self.vault_path.exists() {
            return Ok(());
        }
        let marker = self.pending_install_path();
        if !marker.exists() {
            return Ok(());
        }
        let is_join = std::fs::read(&marker)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|value| {
                value
                    .get("kind")
                    .and_then(Value::as_str)
                    .map(|kind| kind == "join")
            })
            .unwrap_or(false);
        if is_join {
            if let Err(err) = std::fs::remove_file(&self.snapshot_path) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    return Err(refuse(
                        "state",
                        format!("interrupted sync state could not be cleaned up: {err}"),
                    ));
                }
            }
        } else {
            let _ = self.set_aside_snapshot()?;
        }
        self.store
            .delete(DEVICE_KEY_ACCOUNT)
            .map_err(|e| refuse("key_store", e.to_string()))?;
        let _ = self.device_key.clear();
        if let Err(err) = std::fs::remove_file(&marker) {
            if err.kind() != std::io::ErrorKind::NotFound {
                return Err(refuse(
                    "state",
                    format!("interrupted install marker could not be cleared: {err}"),
                ));
            }
        }
        Ok(())
    }

    // Validate, build and copy a sealed native candidate before OS credential and sync
    // state mutations. This stages only native restores; the portable path is unchanged.
    fn prepare_native_restore(&self, _bytes: &[u8]) -> JobResult<Option<PreparedNativeVault>> {
        #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
        if self.new_record_store {
            return PreparedNativeVault::new(&self.vault_path, _bytes).map(Some);
        }
        Ok(None)
    }

    /// Publish at the empty local vault path, never replacing an existing vault.
    fn install_portable_vault(
        &self,
        bytes: &[u8],
        prepared: Option<PreparedNativeVault>,
    ) -> Result<(), InstallFailure> {
        if let Some(prepared) = prepared {
            return prepared.publish();
        }
        let mut stage = rightkit_fs::AtomicWriter::create_new_private(&self.vault_path)
            .map_err(|e| InstallFailure::clean(vault_install_error(e)))?;
        stage
            .write_all(bytes)
            .map_err(|e| InstallFailure::clean(vault_install_error(e)))?;
        stage.commit().map_err(|err| {
            if err.target_replaced() {
                InstallFailure::uncertain(vault_install_error(
                    "vault may already be published; reopen it before retrying",
                ))
            } else {
                InstallFailure::clean(vault_install_error(err))
            }
        })
    }

    fn state_format(&self) -> String {
        format!("{}-sync/1", self.format_prefix)
    }

    /// The vault was written by something other than the window's command set (an import, a passkey, an agent):
    /// sync compares the vault again. Call it with no vault lock held.
    pub fn changed(&self) {
        self.send(Cmd::Reconcile);
    }

    /// Wraps the hook the vault command set is given, so sync sees the vault handle and every lock.
    pub fn hook(self: &Arc<Self>, inner: Arc<dyn AgentHook>) -> Arc<dyn AgentHook> {
        Arc::new(SyncHook {
            inner,
            host: Arc::clone(self),
        })
    }

    /// Wraps the window's command set: adds the `vault.sync.*` methods and watches the write path.
    pub fn commands(self: &Arc<Self>, inner: Arc<dyn CommandSet>) -> Arc<dyn CommandSet> {
        Arc::new(SyncCommands {
            inner,
            host: Arc::clone(self),
        })
    }

    fn attach(&self, handle: VaultHandle) {
        if let Ok(mut slot) = self.handle.lock() {
            *slot = Some(handle);
        }
    }

    fn vault_handle(&self) -> Option<VaultHandle> {
        match self.handle.lock() {
            Ok(slot) => slot.clone(),
            Err(_) => None,
        }
    }

    /// The configured sync host, if the settings name one.
    fn server_host(&self) -> Option<String> {
        match self.settings.lock() {
            Ok(settings) => settings.host.clone(),
            Err(_) => None,
        }
    }

    /// Why the settings file could not be used, if it could not.
    fn config_error(&self) -> Option<String> {
        match self.settings.lock() {
            Ok(settings) => settings.error.clone(),
            Err(_) => None,
        }
    }

    /// Sets (a bare DNS name, already checked) or clears the sync host: the settings file first, then the copy the
    /// host and the actor read.
    fn apply_host(&self, host: Option<String>) -> JobResult<()> {
        match &host {
            Some(name) => {
                if let Some(dir) = self.settings_path.parent() {
                    rightkit_fs::ensure_private_dir(dir)
                        .map_err(|e| refuse("settings", e.to_string()))?;
                }
                let bytes = serde_json::to_vec(&json!({ "host": name }))
                    .map_err(|_| refuse("settings", "the settings could not be encoded"))?;
                rightkit_fs::atomic::atomic_write_private(&self.settings_path, &bytes).map_err(
                    |e| {
                        refuse(
                            "settings",
                            format!("the settings could not be written: {e}"),
                        )
                    },
                )?;
            }
            None => match std::fs::remove_file(&self.settings_path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(refuse(
                        "settings",
                        format!("the settings could not be cleared: {e}"),
                    ))
                }
            },
        }
        let mut settings = self
            .settings
            .lock()
            .map_err(|_| refuse("settings", "the settings are unavailable"))?;
        settings.host = host;
        settings.error = None;
        Ok(())
    }

    /// `vault.sync.configure {host}`: a bare DNS name sets the sync host, an empty or absent `host` clears it. A running
    /// sync moves to the new host at once (its pins and checkpoints stay, so a different server is checked against
    /// what this device has already verified); clearing the host stops it.
    fn configure(host: &Arc<SyncHost>, params: &Value) -> JobResult<Value> {
        let requested = match params.get("host") {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) => Some(name.trim()).filter(|name| !name.is_empty()),
            Some(_) => return Err(refuse("invalid", "`host` must be text")),
        };
        let checked = match requested {
            Some(name) => Some(relay::checked_host(name).map_err(|m| refuse("invalid", m))?),
            None => None,
        };
        host.apply_host(checked.clone())?;
        match checked {
            Some(name) => {
                if host.running() {
                    let (reply, answer) = mpsc::channel();
                    // The new server is saved, so this is finished and answered even if the window locks now.
                    let cmd = Cmd::Move { host: name, reply };
                    if host.send(cmd) {
                        if let Ok(Err(error)) = answer.recv_timeout(REPLY_WAIT) {
                            return Err(error);
                        }
                    }
                } else {
                    host.boot_failed.store(false, Ordering::SeqCst);
                    SyncHost::ensure_started(host);
                }
            }
            None => {
                host.stop();
                host.publish(off_status(
                    false,
                    "not_configured",
                    "no sync server is configured",
                ));
            }
        }
        Ok(host.status_report())
    }

    /// `vault.sync.set_token {token}`: stores the bearer token in the OS credential store (account `sync-token`), or
    /// clears it when `token` is empty or absent. Write-only: the token is never returned or logged, and the status
    /// says only whether one is stored.
    fn set_token(&self, params: &Value) -> JobResult<Value> {
        let token = match params.get("token") {
            None | Some(Value::Null) => None,
            Some(Value::String(token)) => {
                Some(Zeroizing::new(token.trim().to_string())).filter(|token| !token.is_empty())
            }
            Some(_) => return Err(refuse("invalid", "`token` must be text")),
        };
        match token {
            Some(token) => {
                if token.len() > MAX_TOKEN_BYTES || token.chars().any(char::is_control) {
                    return Err(refuse("invalid", "that is not a sync token"));
                }
                self.store
                    .set_str(TOKEN_ACCOUNT, &token)
                    .map_err(|e| refuse("key_store", e.to_string()))?;
            }
            None => {
                self.store
                    .delete(TOKEN_ACCOUNT)
                    .map_err(|e| refuse("key_store", e.to_string()))?;
            }
        }
        // A sync that was waiting on a token tries again at once.
        self.boot_failed.store(false, Ordering::SeqCst);
        Ok(json!({ "token_present": self.token_present() }))
    }

    fn token_present(&self) -> bool {
        self.store.exists(TOKEN_ACCOUNT).unwrap_or(false)
    }

    /// The status the window reads: the actor's, plus the configured host (also while sync is off) and whether a token
    /// is stored.
    fn status_report(&self) -> Value {
        self.with_settings(self.status_value())
    }

    /// `status` with the configured host and whether a token is stored.
    fn with_settings(&self, mut status: Value) -> Value {
        if let Some(map) = status.as_object_mut() {
            map.insert("token_present".to_string(), json!(self.token_present()));
            // Always the saved one: a status published before the server was changed still names the old one.
            map.insert("host".to_string(), json!(self.server_host()));
        }
        status
    }

    fn publish(&self, status: Value) {
        if let Ok(mut slot) = self.status.lock() {
            *slot = status;
        }
    }

    fn status_value(&self) -> Value {
        match self.status.lock() {
            Ok(slot) => slot.clone(),
            Err(_) => off_status(false, "error", "sync state is unavailable"),
        }
    }

    /// The vault locked. Signals the actor and returns at once: this runs with the vault lock held.
    fn stop(&self) {
        self.boot_failed.store(false, Ordering::SeqCst);
        if let Ok(mut ctl) = self.ctl.lock() {
            if let Some(run) = ctl.take() {
                run.stop.store(true, Ordering::SeqCst);
                let _sent = run.tx.send(Cmd::Stop).is_ok();
            }
        }
        if self.server_host().is_some() {
            self.publish(off_status(
                true,
                "locked",
                "sync runs while the vault is unlocked",
            ));
        }
    }

    /// Stops the actor and waits until it has written its state. Never call it with the vault lock held.
    fn stop_and_wait(&self) -> JobResult<()> {
        let run = match self.ctl.lock() {
            Ok(mut ctl) => ctl.take(),
            Err(_) => return Err(refuse("error", "the sync state is unavailable")),
        };
        if let Some(run) = run {
            run.stop.store(true, Ordering::SeqCst);
            let _sent = run.tx.send(Cmd::Stop).is_ok();
            run.thread
                .join()
                .map_err(|_| refuse("error", "the sync thread failed"))?;
        }
        // A run that a lock ended is not in `ctl` any more and may still be writing.
        drop(self.turn.lock());
        Ok(())
    }

    /// The actor ended: forget it if it is still the current run.
    fn finish(&self, run: u64) {
        if let Ok(mut ctl) = self.ctl.lock() {
            if ctl.as_ref().is_some_and(|r| r.id == run) {
                *ctl = None;
            }
        }
    }

    fn running(&self) -> bool {
        match self.ctl.lock() {
            Ok(ctl) => ctl.is_some(),
            Err(_) => false,
        }
    }

    fn send(&self, cmd: Cmd) -> bool {
        match self.ctl.lock() {
            Ok(ctl) => ctl.as_ref().is_some_and(|run| run.tx.send(cmd).is_ok()),
            Err(_) => false,
        }
    }

    /// Starts the actor if sync is configured, the vault is unlocked and none runs. Call it with no vault lock held.
    fn ensure_started(host: &Arc<SyncHost>) {
        if host.server_host().is_none() {
            let message = host
                .config_error()
                .unwrap_or_else(|| "no sync server is configured".to_string());
            host.publish(off_status(false, "not_configured", &message));
            return;
        }
        if travel::is_away(host) {
            host.publish(off_status(true, "travel", travel::AWAY_MESSAGE));
            return;
        }
        if host.boot_failed.load(Ordering::SeqCst) {
            return;
        }
        let Some(handle) = host.vault_handle() else {
            return;
        };
        // Sync belongs to the keys: it runs whichever surface holds them.
        let held = handle.as_engine(EngineUse::Sync, || {
            matches!(with_vault(&handle, |v| Ok(v.is_unlocked())), Ok(true))
        });
        if !held {
            return;
        }
        // If a prior join or restore crashed right after publishing the vault file, the verified
        // unlock confirms the commit succeeded and the intent marker can now be cleared.
        host.clear_install_intent();
        let Ok(mut ctl) = host.ctl.lock() else {
            return;
        };
        // Read under `ctl`: a vault that is leaving either sees this run and stops it, or no run starts.
        if ctl.is_some() || host.leaving.load(Ordering::SeqCst) {
            return;
        }
        let id = host.runs.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_host = Arc::clone(host);
        let thread_stop = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("vault-sync".into())
            .spawn(move || {
                let own = handle.clone();
                own.as_engine(EngineUse::Sync, || {
                    actor_main(thread_host, id, handle, rx, thread_stop)
                })
            });
        match spawned {
            Ok(thread) => {
                *ctl = Some(Running {
                    id,
                    tx,
                    stop,
                    thread,
                });
                host.publish(json!({
                    "configured": true, "state": "starting", "code": "starting",
                    "message": "sync is starting",
                }));
            }
            Err(e) => host.publish(json!({
                "configured": true, "state": "off", "code": "error",
                "message": format!("the sync thread did not start: {e}"),
            })),
        }
    }

    fn window_open(&self) -> bool {
        self.vault_handle()
            .is_some_and(|handle| handle.window_open())
    }

    fn keys_held(&self) -> bool {
        self.vault_handle()
            .is_some_and(|handle| handle.any_surface_open())
    }

    /// Whether the window may ask `method` now.
    fn admit(&self, method: &str) -> JobResult<()> {
        // For a forgotten password, so only while the window is locked, whatever else is open.
        if method == "vault.sync.take_header" {
            return match self.window_open() {
                true => Err(refuse("unlocked", "the vault is already unlocked")),
                false => Ok(()),
            };
        }
        if self.window_open() || LOCKED_WINDOW_METHODS.contains(&method) {
            return Ok(());
        }
        let held = self.keys_held();
        // A forgotten password is reset or joined afresh only once nothing is open: the person is told what is.
        if held && (method.starts_with("vault.recovery.") || JOIN_METHODS.contains(&method)) {
            return Err(refuse(
                "extension_open",
                "a browser extension is still unlocked: lock it or close its browser, then try again",
            ));
        }
        if held || (SETTINGS_METHODS.contains(&method) && self.vault_path.exists()) {
            return Err(refuse("locked", "the vault is locked"));
        }
        Ok(())
    }

    /// Why a window method cannot run now: locked, or sync is off.
    fn not_running(&self) -> JobError {
        let unlocked = match self.vault_handle() {
            Some(handle) => matches!(with_vault(&handle, |v| Ok(v.is_unlocked())), Ok(true)),
            None => false,
        };
        if !unlocked {
            return refuse("locked", "the vault is locked");
        }
        let status = self.status_value();
        let message = status
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("sync is off");
        refuse("sync_off", message)
    }

    /// One of [`SYNC_METHODS`].
    fn window_call(host: &Arc<SyncHost>, method: &str, params: &Value) -> JobResult<Value> {
        // Judged on the asker's own thread, before anything is handed to another.
        host.admit(method)?;
        if JOIN_METHODS.contains(&method) {
            return join::call(host, method, params);
        }
        if RECOVERY_METHODS.contains(&method) {
            return recovery::call(host, method, params);
        }
        match method {
            "vault.sync.status" if !host.window_open() && host.keys_held() => {
                SyncHost::ensure_started(host);
                let mut locked =
                    off_status(false, "locked", "sync runs while the vault is unlocked");
                locked["configured"] = json!(host.server_host().is_some());
                return Ok(host.with_settings(locked));
            }
            "vault.sync.configure" => return SyncHost::configure(host, params),
            "vault.sync.set_token" => return host.set_token(params),
            "vault.travel.status" => return Ok(travel::status(host)),
            "vault.travel.leave" => return travel::leave(host, params),
            "vault.travel.return" => return travel::come_back(host, params),
            _ => {}
        }
        SyncHost::ensure_started(host);
        if method == "vault.sync.status" {
            return Ok(host.status_report());
        }
        let (reply, answer) = mpsc::channel();
        let cmd = Cmd::Window {
            method: method.to_string(),
            params: params.clone(),
            reply,
        };
        if !host.send(cmd) {
            return Err(host.not_running());
        }
        match answer.recv_timeout(REPLY_WAIT) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err(refuse(
                "sync_busy",
                "sync is still working; try again in a moment",
            )),
            Err(RecvTimeoutError::Disconnected) => Err(host.not_running()),
        }
    }

    /// Hands a new recovery code to the actor. `None` when none runs, so nothing was tried.
    fn enroll_code(
        host: &Arc<SyncHost>,
        code: &Zeroizing<String>,
    ) -> Option<Result<(), (JobError, bool)>> {
        SyncHost::ensure_started(host);
        let (reply, answer) = mpsc::channel();
        let code = code.clone();
        if !host.send(Cmd::Recovery { code, reply }) {
            return None;
        }
        Some(match answer.recv_timeout(REPLY_WAIT) {
            Ok(result) => result,
            // It goes on without an answer: assume an older code was replaced.
            Err(RecvTimeoutError::Timeout) => Err((
                refuse("sync_busy", "sync is still working; try again in a moment"),
                true,
            )),
            Err(RecvTimeoutError::Disconnected) => Err((host.not_running(), true)),
        })
    }

    /// Collection of `item`, read before the vault deletes or merges it. `None` when sync is not running.
    fn collection_of(&self, item: &str) -> Option<String> {
        if !self.running() {
            return None;
        }
        let handle = self.vault_handle()?;
        with_vault(&handle, |v| Ok(v.collection_of(item)?)).ok()
    }

    /// The window just saved `item`: export the revision it wrote and hand it to the actor.
    fn after_save(&self, item: &str) {
        if let Some(export) = self.export_now(item) {
            self.send(Cmd::Put(export));
        }
    }

    fn after_delete(&self, collection: Option<String>, item: &str) {
        if let Some(collection) = collection {
            self.send(Cmd::Delete {
                collection,
                item: item.to_string(),
            });
        }
    }

    fn after_resolve(&self, collection: Option<String>, item: &str, merged_live: bool) {
        let Some(collection) = collection else {
            return;
        };
        let export = if merged_live {
            match self.export_now(item) {
                Some(export) => Some(export),
                // Nothing was exported: do not turn a live merge into a delete. A reconcile picks the head up.
                None => return,
            }
        } else {
            None
        };
        self.send(Cmd::Resolve {
            collection,
            item: item.to_string(),
            export,
        });
    }

    fn export_now(&self, item: &str) -> Option<Export> {
        if !self.running() {
            return None;
        }
        let handle = self.vault_handle()?;
        with_vault(&handle, |v| export_head(v, item, None)).unwrap_or_default()
    }
}

/// `(host, error)` from the settings file. No file is "not configured", not an error.
/// A connection to the configured server on the calling thread, or `None` when none is configured.
fn connect_server(
    host: &SyncHost,
    account: &str,
) -> JobResult<Option<(String, Box<dyn SyncServer>)>> {
    let Some(name) = host.server_host() else {
        return Ok(None);
    };
    let keys = device_keys(&host.store).map_err(|m| refuse("key_store", m))?;
    let server = (host.connect)(&name, account, keys, stored_token(&host.store))
        .map_err(|e| refuse("settings", e))?;
    Ok(Some((name, server)))
}

fn change_unsettled(why: &str) -> JobError {
    refuse(
        "password_change_pending",
        format!("the last password change is not confirmed yet: {why}"),
    )
}

/// Before another change: ask the Worker which password an unconfirmed one left it with. With sync switched off the
/// change stays for the caller to resolve with the password typed.
fn settle_before_change(host: &SyncHost, vault: &mut Vault) -> JobResult<bool> {
    if !vault.password_change_pending() {
        return Ok(false);
    }
    let account = vault.account().to_string();
    let Some((_, server)) = connect_server(host, &account)? else {
        return Ok(false);
    };
    let challenge = server
        .auth_challenge()
        .ok()
        .flatten()
        .ok_or_else(|| change_unsettled("try again when the sync server can be reached"))?;
    match settle_rotate(vault, Some(&challenge), false, now_secs()).map_err(sync_refusal)? {
        Some(changed) => Ok(changed),
        None => Err(change_unsettled("try again in a minute")),
    }
}

/// Replace the Worker proof key before the new password is written (contract C2). The change is recorded in the vault
/// first, so an answer that does not arrive leaves it there to be settled. A server without the proof routes has no
/// key to replace. A server that cannot be reached for the challenge stops the change.
fn rotate_proof(
    host: &SyncHost,
    vault: &mut Vault,
    pending: &rightkit_password_vault::PendingPassword,
) -> JobResult<()> {
    let account = vault.account().to_string();
    let Some((name, server)) = connect_server(host, &account)? else {
        return Ok(());
    };
    let unreachable = |_: crate::transport::TransportError| {
        refuse(
            "offline",
            "the password was not changed: the sync server could not record the new key. Try again when it can be reached",
        )
    };
    let Some(challenge) = server.auth_challenge().map_err(unreachable)? else {
        return Ok(());
    };
    let origin = format!("https://{name}");
    let challenge = crate::worker_auth::Challenge::parse(&challenge).map_err(sync_refusal)?;
    let body = challenge
        .rotate_body(
            pending,
            crate::worker_auth::WorkerTarget {
                account_id: &account,
                origin: &origin,
            },
        )
        .map_err(sync_refusal)?;
    vault
        .record_password_change(pending, now_secs())
        .map_err(|e| refuse("vault", format!("the password was not changed: {e}")))?;
    let answer = server.auth_rotate(&body);
    if matches!(answer, Ok(true)) {
        return Ok(());
    }
    let refused = matches!(answer, Ok(false) | Err(TransportError::Refused { .. }));
    let after = server.auth_challenge().ok().flatten();
    match settle_rotate(vault, after.as_deref(), refused, now_secs()).map_err(sync_refusal)? {
        Some(true) => Ok(()),
        Some(false) => Err(refuse(
            "server_refused",
            "the password was not changed: the sync server did not take the new key",
        )),
        None => Err(refuse(
            "offline",
            "the password change is not confirmed: the sync server did not answer. Both passwords open this vault until it does",
        )),
    }
}

fn read_settings(path: &Path) -> (Option<String>, Option<String>) {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (None, None),
        Err(e) => {
            return (
                None,
                Some(format!("the sync settings could not be read: {e}")),
            )
        }
    };
    let doc: Value = match serde_json::from_slice(&bytes) {
        Ok(doc) => doc,
        Err(_) => {
            return (
                None,
                Some("the sync settings file is not valid JSON".to_string()),
            )
        }
    };
    match doc.get("host").and_then(Value::as_str).map(str::trim) {
        Some(host) if !host.is_empty() => (Some(host.to_string()), None),
        _ => (None, Some("the sync settings name no `host`".to_string())),
    }
}

// ---- hooks into the vault command set -------------------------------------------------------------------------

/// Forwards to the engine's own hook and tells sync about the vault handle and every lock.
struct SyncHook {
    inner: Arc<dyn AgentHook>,
    host: Arc<SyncHost>,
}

impl AgentHook for SyncHook {
    fn call(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
        vault: &VaultAccess<'_>,
    ) -> JobResult<Value> {
        self.inner.call(caller, method, params, vault)
    }

    /// Both run with the vault lock held: they use the vault given and take no other handle to it.
    fn password_settling(&self, vault: &mut Vault) -> JobResult<bool> {
        let inner = self.inner.password_settling(vault)?;
        Ok(settle_before_change(&self.host, vault)? || inner)
    }

    fn password_changing(
        &self,
        vault: &mut Vault,
        pending: &rightkit_password_vault::PendingPassword,
    ) -> JobResult<()> {
        self.inner.password_changing(vault, pending)?;
        rotate_proof(&self.host, vault, pending)
    }
    fn on_lock(&self) {
        self.inner.on_lock();
        // A window that locks while an extension is open leaves the keys, and sync with them.
        let held = self
            .host
            .vault_handle()
            .is_some_and(|handle| handle.any_surface_open());
        if held {
            self.host.send(Cmd::WindowLocked);
        } else {
            self.host.stop();
        }
    }

    fn connection_closed(&self, conn: u64) {
        self.inner.connection_closed(conn);
    }

    fn attach_vault(&self, handle: VaultHandle) {
        self.host.attach(handle.clone());
        self.inner.attach_vault(handle);
    }
}

/// The window's command set plus the `vault.sync.*` methods.
struct SyncCommands {
    inner: Arc<dyn CommandSet>,
    host: Arc<SyncHost>,
}

impl CommandSet for SyncCommands {
    fn methods(&self) -> Vec<String> {
        let mut methods = self.inner.methods();
        methods.extend(SYNC_METHODS.iter().map(|m| (*m).to_string()));
        methods
    }

    /// A pass or a pairing step can take a while: they run off the request loop so other calls stay live.
    fn is_long(&self, method: &str, params: &Value) -> bool {
        SYNC_METHODS.contains(&method) || self.inner.is_long(method, params)
    }

    fn call(&self, method: &str, params: &Value, dry_run: bool, emit: &Sink) -> JobResult<Value> {
        if SYNC_METHODS.contains(&method) {
            if dry_run {
                return Ok(json!({ "dry_run": true, "method": method }));
            }
            // Not through `admit`: it takes the window's command set to lock every surface.
            if method == "vault.sync.set_aside" {
                return aside::set_aside(&self.host, || {
                    self.inner
                        .call("vault.lock", &json!({ "all": true }), false, emit)
                        .map(|_| ())
                });
            }
            let result = SyncHost::window_call(&self.host, method, params);
            let polled = params.get("poll").and_then(Value::as_bool) == Some(true);
            if !polled && !WATCHING_METHODS.contains(&method) {
                // The window's own command set counts its calls as activity for the idle lock, and never sees this one.
                // Without it the vault locks in the middle of a pairing.
                let _listed = self
                    .inner
                    .call("vault.collections", &json!({}), false, emit);
            }
            return result;
        }
        if dry_run {
            return self.inner.call(method, params, dry_run, emit);
        }
        let item = params.get("id").and_then(Value::as_str);
        // A new vault must not meet what an interrupted move left of the old one.
        if method == "vault.create" {
            aside::finish_pending(&self.host)?;
        }
        match method {
            "vault.save" => {
                let result = self.inner.call(method, params, dry_run, emit)?;
                if let Some(saved) = result.get("id").and_then(Value::as_str) {
                    self.host.after_save(saved);
                }
                Ok(result)
            }
            "vault.delete" => {
                let collection = item.and_then(|id| self.host.collection_of(id));
                let result = self.inner.call(method, params, dry_run, emit)?;
                if let Some(id) = item {
                    self.host.after_delete(collection, id);
                }
                Ok(result)
            }
            "vault.resolve" => {
                let collection = item.and_then(|id| self.host.collection_of(id));
                let result = self.inner.call(method, params, dry_run, emit)?;
                if let Some(id) = item {
                    let live = result.get("item").is_some_and(|v| !v.is_null());
                    self.host.after_resolve(collection, id, live);
                }
                Ok(result)
            }
            method if ITEM_WRITES.contains(&method) => {
                let result = self.inner.call(method, params, dry_run, emit)?;
                if let Some(id) = item {
                    self.host.after_save(id);
                }
                Ok(result)
            }
            method if WIDE_WRITES.contains(&method) => {
                let result = self.inner.call(method, params, dry_run, emit)?;
                self.host.changed();
                Ok(result)
            }
            // A password change is a recovery generation step, and the header the worker holds is now the old one.
            "vault.change_password" => {
                let result = self.inner.call(method, params, dry_run, emit)?;
                recovery::password_changed(&self.host);
                Ok(result)
            }
            "vault.create" | "vault.unlock" | "vault.unlock_device" | "vault.extension.unlock" => {
                let result = self.inner.call(method, params, dry_run, emit)?;
                SyncHost::ensure_started(&self.host);
                Ok(result)
            }
            // The window polls this: it also catches an unlock that did not come through here.
            "vault.status" => {
                let result = self.inner.call(method, params, dry_run, emit)?;
                if result.get("unlocked").and_then(Value::as_bool) == Some(true) {
                    SyncHost::ensure_started(&self.host);
                    backup::start_if_due(&self.host);
                }
                Ok(result)
            }
            _ => self.inner.call(method, params, dry_run, emit),
        }
    }

    fn connection_closed(&self, conn: u64) {
        self.inner.connection_closed(conn);
    }

    fn shutdown(&self) {
        self.host.stop();
        self.inner.shutdown();
    }
}

// ---- the actor ------------------------------------------------------------------------------------------------

/// The approver's end of the pairing relay: the mailbox and the number of the last message of the new device used.
struct PairRelay {
    relay: Relay,
    last_n: u64,
}

struct Pairing {
    id: String,
    /// Made when the new device's request is in: at once when it was carried by hand, from the relay otherwise.
    session: Option<ApproverSession>,
    started: Instant,
    wrong: u32,
    draft: Option<RosterEntry>,
    dead: bool,
    relay: Option<PairRelay>,
    /// What both sides put in the bundle transcript: the relay slot, or `join::PASTE_SLOT` when carried by hand.
    slot: String,
    /// The short code to show, once the new device's reveal is in.
    code: Option<String>,
    confirmed: bool,
    /// The recovery generation sealed into the bundle (the web vault pins it; 0 when none was registered).
    generation: u64,
    /// The answer of the enrollment once it is done, and the bundle that the relay has not taken yet.
    finished: Option<Value>,
    outbox: Option<String>,
}

struct Actor {
    stop: Arc<AtomicBool>,
    files: files::Files,
    /// A file round stopped at its budget: go on soon.
    more_files: bool,
    host: Arc<SyncHost>,
    handle: VaultHandle,
    mirror: Mirror,
    server: Box<dyn SyncServer>,
    account: String,
    pairing: Option<Pairing>,
    pairing_seq: u64,
    syncing: bool,
    /// Digest of the header and recovery wraps the server last took.
    header_sent: Option<[u8; 32]>,
    live: LiveLine,
}

/// The device's keys, from the OS credential store (created on first use).
fn device_keys(store: &Store) -> Result<DeviceKeys, String> {
    let (secret, _created) = store
        .get_or_create_key(DEVICE_KEY_ACCOUNT, 64)
        .map_err(|e| e.to_string())?;
    let encoded = secret.expose_str().map_err(|e| e.to_string())?;
    let mut raw = base64_decode(encoded).ok_or("the stored device key is not readable")?;
    let keys = match (raw.get(..32), raw.get(32..64)) {
        (Some(sign), Some(enc)) => match (<[u8; 32]>::try_from(sign), <[u8; 32]>::try_from(enc)) {
            (Ok(mut sign), Ok(mut enc)) => {
                let made = DeviceKeys::from_seeds(&sign, &enc).map_err(|e| e.to_string());
                wipe(&mut sign);
                wipe(&mut enc);
                made
            }
            _ => Err("the stored device key has the wrong length".to_string()),
        },
        _ => Err("the stored device key has the wrong length".to_string()),
    };
    wipe(&mut raw);
    keys
}

/// Fallback account token read from the OS credential store before every unauthenticated call.
fn stored_token(store: &Store) -> TokenSource {
    let kept = store.clone();
    Box::new(move || kept.get_text(TOKEN_ACCOUNT).ok().flatten())
}

/// First-party device session for auxiliary worker calls (pairing relay and recovery registration).
pub(super) fn device_session(
    store: &Store,
    server: &str,
    account: &str,
) -> Result<DeviceSession, String> {
    DeviceSession::first_party(server, account, device_keys(store)?, stored_token(store))
        .map_err(|e| e.to_string())
}

type BootError = LoadError;

fn actor_main(
    host: Arc<SyncHost>,
    run: u64,
    handle: VaultHandle,
    rx: Receiver<Cmd>,
    stop: Arc<AtomicBool>,
) {
    let _turn = host
        .turn
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Stopped while it waited: the state file may have been moved away since, and a run without one starts afresh.
    if stop.load(Ordering::SeqCst) {
        host.finish(run);
        return;
    }
    match Actor::boot(&host, handle, Arc::clone(&stop)) {
        Ok(mut actor) => {
            actor.run(&rx, &stop);
            // A wait on the live line ends with it, also when the vault locked.
            stop.store(true, Ordering::SeqCst);
        }
        Err((code, message)) => {
            host.boot_failed.store(true, Ordering::SeqCst);
            host.publish(json!({
                "configured": true, "state": "off", "code": code, "message": message,
            }));
        }
    }
    host.finish(run);
}

impl Actor {
    fn boot(
        host: &Arc<SyncHost>,
        handle: VaultHandle,
        stop: Arc<AtomicBool>,
    ) -> Result<Actor, BootError> {
        let server_host = host
            .server_host()
            .ok_or_else(|| boot_error("not_configured", "no sync server is configured"))?;
        let account = with_vault(&handle, |v| Ok(v.account().to_string()))
            .map_err(|f| boot_error("locked", f.text()))?;
        let keys = device_keys(&host.store).map_err(|m| boot_error("key_store", m))?;
        let connect_keys = device_keys(&host.store).map_err(|m| boot_error("key_store", m))?;
        let server = (host.connect)(
            &server_host,
            &account,
            connect_keys,
            stored_token(&host.store),
        )
        .map_err(|e| boot_error("settings", e))?;
        let reserved = Some(AGENT_COLLECTION);
        let mirror = match std::fs::read(&host.snapshot_path) {
            Ok(bytes) => Mirror::load(&bytes, &host.state_format(), &account, keys, reserved)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Mirror::new(
                SyncClient::create(&account, keys, SyncConfig::default())
                    .map_err(|e| boot_error(code_for(&e), e.to_string()))?,
                reserved,
            ),
            Err(e) => {
                return Err(boot_error(
                    "state",
                    format!("the sync state could not be read: {e}"),
                ))
            }
        };
        Ok(Actor {
            stop,
            files: files::Files::default(),
            more_files: false,
            host: Arc::clone(host),
            handle,
            mirror,
            server,
            account,
            pairing: None,
            pairing_seq: 0,
            syncing: false,
            header_sent: None,
            live: LiveLine::default(),
        })
    }

    /// The actor's loop: wait for a command or the next pass, whichever comes first. Ends on `stop`, on a closed
    /// channel or when the vault locked under it, then writes its state.
    fn run(&mut self, rx: &Receiver<Cmd>, stop: &AtomicBool) {
        let mut last_pass: Option<Instant> = None;
        let mut gap = TICK;
        while !stop.load(Ordering::SeqCst) && !self.mirror.locked {
            if self.mirror.unsaved {
                self.persist();
            }
            let now = Instant::now();
            let mut due = match last_pass {
                None => now,
                Some(at) => at + gap,
            };
            if now < due && self.mirror.settled() {
                self.listen(now);
                if let Some(again) = self.live.again.filter(|_| self.live.waiting.is_none()) {
                    due = due.min(again);
                }
            }
            if last_pass.is_none_or(|at| now >= at + gap) {
                self.pass(false);
                last_pass = Some(Instant::now());
                gap = if self.more_files { FILE_GAP } else { TICK };
                continue;
            }
            match rx.recv_timeout(due - now) {
                Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(cmd) => {
                    let heard = matches!(cmd, Cmd::Live(..));
                    if self.handle(cmd) {
                        gap = gap.min(if heard { LIVE_GAP } else { MIN_GAP });
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.expire_pairing();
        }
        // Whatever was queued while the vault was locking still reaches the offline queue (it needs no vault).
        while let Ok(cmd) = rx.try_recv() {
            if !matches!(
                cmd,
                Cmd::Window { .. } | Cmd::Move { .. } | Cmd::Recovery { .. } | Cmd::Stop
            ) {
                self.handle(cmd);
            }
        }
        self.persist();
    }

    /// Applies one command. `true` when a sync pass should follow soon.
    fn handle(&mut self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Put(export) => {
                self.mirror.enqueue(&mut self.handle, export);
                self.changed();
                true
            }
            Cmd::Delete { collection, item } => {
                self.mirror.delete(&collection, &item);
                self.changed();
                true
            }
            Cmd::Resolve {
                collection,
                item,
                export,
            } => {
                self.mirror
                    .resolve(&mut self.handle, &collection, &item, export);
                self.changed();
                true
            }
            Cmd::Window {
                method,
                params,
                reply,
            } => {
                let result = self.for_window(
                    || refuse("locked", "the vault is locked"),
                    |actor| actor.window(&method, &params),
                );
                let _sent = reply.send(result).is_ok();
                false
            }
            Cmd::Recovery { code, reply } => {
                let result = self.for_window(
                    || (refuse("locked", "the vault is locked"), false),
                    |actor| actor.recovery_code(&code),
                );
                let _sent = reply.send(result).is_ok();
                false
            }
            Cmd::Move { host, reply } => {
                let result = self.move_to_host(&host);
                let _sent = reply.send(result).is_ok();
                false
            }
            Cmd::Reconcile => {
                if let Err(fail) = self.mirror.reconcile(&mut self.handle) {
                    self.mirror.fail(fail);
                }
                self.changed();
                true
            }
            Cmd::WindowLocked => {
                self.pairing = None;
                false
            }
            Cmd::Live(wait, live) => self.heard(wait, live),
            Cmd::Stop => false,
        }
    }

    /// Serves what the window asked as the window, never as the engine: refused with `locked` once it has locked.
    fn for_window<R, E>(
        &mut self,
        locked: impl FnOnce() -> E,
        f: impl FnOnce(&mut Actor) -> Result<R, E>,
    ) -> Result<R, E> {
        let handle = self.handle.clone();
        let result = handle.as_caller(|| {
            if handle.window_open() {
                f(self)
            } else {
                Err(locked())
            }
        });
        // A lock that came while the window was served is the window's: the passes go on while the keys are held.
        if self.mirror.locked && handle.any_surface_open() {
            self.mirror.locked = false;
        }
        result
    }

    fn changed(&mut self) {
        self.mirror.unsaved = true;
        self.publish();
    }

    /// Keeps one wait on the live line running.
    fn listen(&mut self, now: Instant) {
        if self.live.unserved
            || self.live.waiting.is_some()
            || self.live.again.is_some_and(|again| now < again)
        {
            return;
        }
        self.live.again = Some(now + LIVE_RETRY);
        let Some(wait) = self.server.live_wait(self.live.mark.as_deref()) else {
            return;
        };
        let number = LIVE_WAITS.fetch_add(1, Ordering::Relaxed);
        let (host, stop) = (Arc::downgrade(&self.host), Arc::clone(&self.stop));
        let started = std::thread::Builder::new()
            .name("rightkit-vault-live".into())
            .spawn(move || {
                let live = wait(stop);
                if let Some(host) = host.upgrade() {
                    host.send(Cmd::Live(number, live));
                }
            });
        if started.is_ok() {
            self.live.waiting = Some(number);
            self.live.asked = Some(now);
        }
    }

    /// `true` when another device changed something, or may have before this actor had its first mark.
    fn heard(&mut self, wait: u64, live: Live) -> bool {
        if self.live.waiting != Some(wait) {
            return false;
        }
        self.live.waiting = None;
        match live {
            Live::Mark(mark) => {
                let new = self.live.mark.replace(mark.clone()) != Some(mark);
                let hasty = !new
                    && self
                        .live
                        .asked
                        .is_some_and(|asked| asked.elapsed() < LIVE_SHORTEST);
                // A new mark at every ask is no reason to ask without end.
                self.live.again = if hasty {
                    Some(Instant::now() + LIVE_RETRY)
                } else {
                    self.live.asked.map(|asked| asked + LIVE_GAP)
                };
                new
            }
            Live::Unserved => {
                self.live.again = None;
                self.live.unserved = true;
                false
            }
            Live::Failed => {
                self.live.again = Some(Instant::now() + LIVE_RETRY);
                false
            }
        }
    }

    // ---- the window methods -----------------------------------------------------------------------------------

    fn window(&mut self, method: &str, params: &Value) -> JobResult<Value> {
        match method {
            "vault.sync.now" => {
                self.pass(true);
                Ok(self.status())
            }
            "vault.sync.devices" => Ok(self.devices()),
            "vault.sync.pair_begin" => self.pair_begin(params),
            "vault.sync.pair_confirm" => self.pair_confirm(params),
            "vault.sync.revoke" => self.revoke(params),
            other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
        }
    }

    /// The roster: every enrolled device, this one marked, revoked ones with who revoked them.
    fn devices(&self) -> Value {
        let roster = self.mirror.client.roster();
        let me = self.mirror.client.id();
        let list: Vec<Value> = roster
            .entries()
            .iter()
            .filter(|entry| entry.action == Action::Enroll && !roster.is_sign_in(&entry.device))
            .map(|entry| {
                let revoked = roster
                    .device(&entry.device)
                    .and_then(|record| record.revoked.as_ref());
                json!({
                    "id": entry.device.as_str(),
                    "this_device": entry.device == *me,
                    "root": entry.device == *roster.root(),
                    "recovery": roster.is_recovery(&entry.device),
                    "enrolled_seq": entry.seq,
                    "approved_by": entry.signer.as_str(),
                    "status": if revoked.is_some() { "revoked" } else { "active" },
                    "revoked_by": revoked.map(|r| r.by.as_str()),
                    "revoked_seq": revoked.map(|r| r.roster_seq),
                })
            })
            .collect();
        json!({
            "devices": list,
            "roster_seq": roster.head_seq(),
            "pending_changes": self.mirror.client.pending_roster_entries().len(),
        })
    }

    /// Moves a running sync to the host `vault.sync.configure` just saved.
    fn move_to_host(&mut self, name: &str) -> JobResult<Value> {
        let connect_keys = device_keys(&self.host.store).map_err(|m| refuse("key_store", m))?;
        self.server = (self.host.connect)(
            name,
            &self.account,
            connect_keys,
            stored_token(&self.host.store),
        )
        .map_err(|e| refuse("invalid", e))?;
        self.pass(true);
        Ok(self.status())
    }

    /// Approver side, step 1. With the new device's `request` (carried by hand) the answer is the offer to carry back.
    /// Without one the pairing goes through the sync worker's relay: a slot is opened and the answer is the invitation
    /// text for the new device; `pair_confirm {poll: true}` then moves the pairing along. `generation` (optional) is
    /// the recovery generation sealed into the bundle for the web vault's pin.
    fn pair_begin(&mut self, params: &Value) -> JobResult<Value> {
        let generation = params
            .get("generation")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let by_hand = match params.get("request") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                parse_request(value)
                    .ok_or_else(|| refuse("invalid", "`request` is not a pairing request"))?,
            ),
        };
        self.pairing_seq = self.pairing_seq.saturating_add(1);
        let id = format!("pair-{}", self.pairing_seq);
        let mut pairing = Pairing {
            id: id.clone(),
            session: None,
            started: Instant::now(),
            wrong: 0,
            draft: None,
            dead: false,
            relay: None,
            slot: join::PASTE_SLOT.to_string(),
            code: None,
            confirmed: false,
            generation,
            finished: None,
            outbox: None,
        };
        let reply = match by_hand {
            Some(request) => {
                let (session, offer) = self
                    .mirror
                    .client
                    .begin_pairing(&request)
                    .map_err(sync_refusal)?;
                pairing.session = Some(session);
                json!({
                    "session": id, "offer": offer_value(&offer),
                    "expires_in": PAIRING_TTL.as_secs(), "relay": false,
                })
            }
            None => {
                if !self.mirror.client.is_member() {
                    return Err(sync_refusal(SyncError::NotEnrolled));
                }
                let name = self.host.server_host().ok_or_else(|| {
                    refuse(
                        "not_configured",
                        "set the sync host to pair through the relay, or pair by hand",
                    )
                })?;
                let slot = random_array::<16>().map_err(|m| refuse("error", m))?;
                let secret = random_array::<16>().map_err(|m| refuse("error", m))?;
                let slot = hex_encode(&slot);
                let relay = Relay::new(
                    &name,
                    &slot,
                    Role::Approver,
                    Credential::Bearer(Box::new(
                        device_session(&self.host.store, &name, &self.account)
                            .map_err(|m| refuse("key_store", m))?,
                    )),
                )
                .map_err(|m| refuse("invalid", m))?;
                relay
                    .open(&hex_encode(&sha256(&secret)))
                    .map_err(RelayError::into_job)?;
                let invitation = Invitation {
                    account: self.account.clone(),
                    slot: slot.clone(),
                    secret: hex_encode(&secret),
                };
                pairing.slot = slot;
                pairing.relay = Some(PairRelay { relay, last_n: 0 });
                json!({
                    "session": id, "invitation": invitation.text(),
                    "expires_in": PAIRING_TTL.as_secs(), "relay": true,
                })
            }
        };
        self.pairing = Some(pairing);
        Ok(reply)
    }

    /// Approver side, steps 2 to 4, told apart by the parameter that is present:
    /// `reveal` (the new device's reveal) answers the short code to show; `code` (what the person read off the new
    /// device) answers the draft roster entry for the new device to countersign; `countersignature` (hex) enrolls the
    /// device, wraps the collection keys to it and seals the Account Root Key and the vault header to it: the answer
    /// carries the `bundle` to take to the new device.
    /// With the relay (`pair_begin` without a request) `poll: true` takes the new device's messages from it and sends the
    /// approver's: the answer says which `step` the pairing is at (`waiting_request`, `waiting_reveal`, `code` with
    /// the digits to show, `waiting_countersignature`) and, when the new device is enrolled, the same answer as
    /// `countersignature` without the bundle, which the relay carried. `code` then also sends the draft through it.
    fn pair_confirm(&mut self, params: &Value) -> JobResult<Value> {
        let id = text(params, "session")?;
        let mut pairing = match self.pairing.take() {
            Some(p) if p.id == id => p,
            other => {
                self.pairing = other;
                return Err(refuse(
                    "pairing_unknown",
                    "no pairing is in progress with that id",
                ));
            }
        };
        if pairing.started.elapsed() > PAIRING_TTL {
            return Err(refuse(
                "pairing_expired",
                "the pairing took too long: start again",
            ));
        }
        match self.pair_step(&mut pairing, params) {
            Ok((value, keep)) => {
                if keep {
                    self.pairing = Some(pairing);
                }
                Ok(value)
            }
            Err(e) => {
                if !pairing.dead {
                    self.pairing = Some(pairing);
                }
                Err(e)
            }
        }
    }

    fn pair_step(&mut self, pairing: &mut Pairing, params: &Value) -> JobResult<(Value, bool)> {
        if pairing.finished.is_some() {
            return self.pair_flush(pairing);
        }
        if params.get("poll").and_then(Value::as_bool) == Some(true) {
            return self.pair_poll(pairing);
        }
        let not_ready = |message: &'static str| refuse("pairing_order", message);
        if let Some(reveal) = params.get("reveal") {
            let reveal = parse_reveal(reveal)
                .ok_or_else(|| refuse("invalid", "`reveal` is not a pairing reveal"))?;
            let session = pairing
                .session
                .as_mut()
                .ok_or_else(|| not_ready("the new device's request has not arrived"))?;
            let code = session.receive_reveal(&reveal).map_err(sync_refusal)?;
            pairing.code = Some(code.clone());
            return Ok((json!({ "session": pairing.id, "code": code }), true));
        }
        if let Some(typed) = params.get("code").and_then(Value::as_str) {
            let session = pairing
                .session
                .as_mut()
                .ok_or_else(|| not_ready("the new device's request has not arrived"))?;
            if let Err(e) = session.confirm_code(typed) {
                pairing.wrong += 1;
                if pairing.wrong >= MAX_WRONG_CODES {
                    pairing.dead = true;
                    return Err(refuse(
                        "pairing_burned",
                        "too many wrong codes: start again",
                    ));
                }
                return Err(sync_refusal(e));
            }
            let draft = self
                .mirror
                .client
                .draft_enrollment(session)
                .map_err(sync_refusal)?;
            let encoded = serde_json::to_value(&draft)
                .map_err(|_| refuse("error", "the draft could not be encoded"))?;
            if let Some(link) = &pairing.relay {
                link.relay
                    .post(relay::DRAFT, &encoded.to_string())
                    .map_err(RelayError::into_job)?;
            }
            pairing.confirmed = true;
            pairing.draft = Some(draft);
            return Ok((
                json!({
                    "session": pairing.id, "draft": encoded,
                    "relay": pairing.relay.is_some(),
                }),
                true,
            ));
        }
        if let Some(signature) = params.get("countersignature").and_then(Value::as_str) {
            let signature = decode_signature(signature)
                .ok_or_else(|| refuse("invalid", "`countersignature` is not hex or base64"))?;
            return self.enroll(pairing, signature);
        }
        Err(refuse(
            "invalid",
            "send `reveal`, `code`, `countersignature` or `poll`",
        ))
    }

    /// The relay's side of the pairing: take what the new device has sent and answer it, in order. A message that is
    /// not the one expected next ends the pairing (a correct device never sends one).
    fn pair_poll(&mut self, pairing: &mut Pairing) -> JobResult<(Value, bool)> {
        let messages = match &pairing.relay {
            Some(link) => link
                .relay
                .fetch(link.last_n)
                .map_err(RelayError::into_job)?,
            None => {
                return Err(refuse(
                    "invalid",
                    "this pairing carries its messages by hand: use `reveal`, `code` and `countersignature`",
                ))
            }
        };
        for message in messages {
            match message.kind.as_str() {
                relay::REQUEST if pairing.session.is_none() => {
                    let request = serde_json::from_str::<Value>(&message.body)
                        .ok()
                        .and_then(|value| parse_request(&value))
                        .ok_or_else(|| {
                            refuse("invalid", "the new device's request is not valid")
                        })?;
                    let (session, offer) = self
                        .mirror
                        .client
                        .begin_pairing(&request)
                        .map_err(sync_refusal)?;
                    if let Some(link) = &pairing.relay {
                        link.relay
                            .post(relay::OFFER, &offer_value(&offer).to_string())
                            .map_err(RelayError::into_job)?;
                    }
                    pairing.session = Some(session);
                }
                relay::REVEAL if pairing.session.is_some() && pairing.code.is_none() => {
                    let reveal = serde_json::from_str::<Value>(&message.body)
                        .ok()
                        .and_then(|value| parse_reveal(&value))
                        .ok_or_else(|| refuse("invalid", "the new device's reveal is not valid"))?;
                    if let Some(session) = pairing.session.as_mut() {
                        pairing.code = Some(session.receive_reveal(&reveal).map_err(sync_refusal)?);
                    }
                }
                relay::COUNTERSIGNATURE if pairing.draft.is_some() => {
                    let signature = hex_decode(&message.body).ok_or_else(|| {
                        refuse("invalid", "the new device's countersignature is not valid")
                    })?;
                    // The cursor stays: a call that fails before the device is enrolled reads this message again.
                    return self.enroll(pairing, signature);
                }
                _ => {
                    pairing.dead = true;
                    return Err(refuse(
                        "pairing_order",
                        "the new device sent a message out of order",
                    ));
                }
            }
            if let Some(link) = pairing.relay.as_mut() {
                link.last_n = message.n;
            }
        }
        let step = match (&pairing.session, &pairing.code, pairing.confirmed) {
            (None, _, _) => "waiting_request",
            (Some(_), None, _) => "waiting_reveal",
            (Some(_), Some(_), false) => "code",
            (Some(_), Some(_), true) => "waiting_countersignature",
        };
        let code = pairing.code.as_ref().filter(|_| !pairing.confirmed);
        Ok((
            json!({ "session": pairing.id, "step": step, "code": code }),
            true,
        ))
    }

    /// The enrollment is done; send the bundle the relay did not take yet and give the answer again.
    fn pair_flush(&mut self, pairing: &mut Pairing) -> JobResult<(Value, bool)> {
        if let (Some(body), Some(link)) = (&pairing.outbox, &pairing.relay) {
            link.relay
                .post(relay::BUNDLE, body)
                .map_err(RelayError::into_job)?;
        }
        pairing.outbox = None;
        let reply = pairing
            .finished
            .clone()
            .ok_or_else(|| refuse("error", "the pairing has no result"))?;
        Ok((reply, false))
    }

    /// The Account Root Key and the vault's public header, read under the vault lock for this call only.
    fn enrollment_material(&self) -> JobResult<(RootKey, Header)> {
        let (root, file) = with_vault(&self.handle, |v| {
            Ok((v.export_root_key()?, v.skeleton_bytes()?))
        })
        .map_err(Fail::into_job)?;
        let header = Header::from_file(&file).filter(|h| h.vault_id == self.account);
        let header = header.ok_or_else(|| {
            refuse(
                "error",
                "this vault's file is not in a format a new device can be sent",
            )
        })?;
        Ok((root, header))
    }

    /// The last step of the approver: the new device's countersignature enrolls it, the collection keys are wrapped to
    /// it, and the Account Root Key and the vault header are sealed to its encryption key (see `enroll`). Everything
    /// that can fail without a trace is checked first; once the entry is appended the device is enrolled, and a bundle
    /// the relay did not take is kept and sent by the next call.
    fn enroll(&mut self, pairing: &mut Pairing, signature: Vec<u8>) -> JobResult<(Value, bool)> {
        let draft = pairing
            .draft
            .clone()
            .ok_or_else(|| refuse("pairing_order", "confirm the code first"))?;
        let proof = pairing
            .session
            .as_ref()
            .ok_or_else(|| refuse("pairing_order", "the new device's request has not arrived"))?
            .proof()
            .map_err(sync_refusal)?;
        let (root, header) = self.enrollment_material()?;
        let entry = self
            .mirror
            .client
            .finish_enrollment(draft, signature)
            .map_err(sync_refusal)?;
        pairing.draft = None;
        self.mirror.unsaved = true;
        let granted = self
            .mirror
            .client
            .grant_keys(&entry.device)
            .map_err(sync_refusal)?;
        let roster = self.mirror.client.roster();
        let transcript = EnrollTranscript {
            slot: &pairing.slot,
            account: &self.account,
            approver: self.mirror.client.id().as_str(),
            new_device: entry.device.as_str(),
            root_device: roster.root().as_str(),
            nonce_new: proof.nonce_new,
            nonce_approver: proof.nonce_approver,
            roster_seq: roster.head_seq(),
            roster_head: roster.head_hash(),
        };
        let contents = BundleContents {
            root: Zeroizing::new(*root.expose()),
            generation: pairing.generation,
            header_json: serde_json::to_vec(&header.to_value())
                .map_err(|_| refuse("bundle_failed", "the vault header could not be encoded"))?,
        };
        let sealed = seal_bundle(&entry.enc_key, &transcript, &contents).map_err(|_| {
            refuse(
                "bundle_failed",
                "the keys could not be sealed to the new device",
            )
        })?;
        let entries = serde_json::to_value(roster.entries())
            .map_err(|_| refuse("error", "the device list could not be encoded"))?;
        let bundle = json!({ "roster": entries, "sealed": hex_encode(&sealed) });
        let mut reply = json!({
            "enrolled": entry.device.as_str(), "granted_keys": granted,
            "step": "done", "relay": pairing.relay.is_some(),
        });
        if pairing.relay.is_none() {
            if let Some(map) = reply.as_object_mut() {
                map.insert("bundle".to_string(), bundle.clone());
            }
        }
        pairing.finished = Some(reply.clone());
        self.publish();
        if let Some(link) = &pairing.relay {
            let body = bundle.to_string();
            if let Err(error) = link.relay.post(relay::BUNDLE, &body) {
                pairing.outbox = Some(body);
                return Err(error.into_job());
            }
        }
        // The roster entry reaches the server now, so the new device's first sync finds it.
        self.pass(true);
        Ok((reply, false))
    }

    fn expire_pairing(&mut self) {
        if self
            .pairing
            .as_ref()
            .is_some_and(|p| p.started.elapsed() > PAIRING_TTL)
        {
            self.pairing = None;
        }
    }

    /// Revokes another device, then gives every collection the revoked device could read a new key epoch (D.9).
    fn revoke(&mut self, params: &Value) -> JobResult<Value> {
        let target = DeviceId::parse(text(params, "device")?).map_err(sync_refusal)?;
        if target == *self.mirror.client.id() {
            return Err(refuse(
                "invalid",
                "a device cannot revoke itself: use another device",
            ));
        }
        self.settle_password();
        // Rotating from a stale header would undo a password changed elsewhere.
        self.sync_header();
        if with_vault(&self.handle, |v| Ok(v.password_change_pending())).map_err(Fail::into_job)? {
            return Err(change_unsettled(
                "remove the device once sync has finished it",
            ));
        }
        // Rotating the root key needs the password's keys, which a device unlock does not leave behind.
        let typed = params.get("password").and_then(Value::as_str);
        if let Some(password) = typed.filter(|p| !p.is_empty()) {
            with_vault(&self.handle, |v| Ok(v.confirm_password(password)?))
                .map_err(Fail::into_job)?;
        }
        let roster = self.mirror.client.roster();
        // A member holds the root key; a recovery or sign-in device does not.
        let member = !roster.is_recovery(&target) && !roster.is_sign_in(&target);
        let sign_ins = if member {
            roster.sign_in_devices()
        } else {
            Vec::new()
        };
        if member
            && !with_vault(&self.handle, |v| Ok(v.master_keys().is_some()))
                .map_err(Fail::into_job)?
        {
            return Err(refuse(
                "password_required",
                "Enter your master password to remove this device. Without it the device would keep its access.",
            ));
        }
        // Owed before the revocation takes effect: a lock, a crash or a failure in between cannot lose it.
        if member {
            self.mirror
                .owe_root_rotation(&mut self.handle, &target)
                .map_err(Fail::into_job)?;
        }
        self.mirror.client.revoke(&target).map_err(sync_refusal)?;
        self.mirror.unsaved = true;
        // The sign-in device is made from the root the removed device holds. It ends before any new key is wrapped;
        // the pass below enrolls one made from the new root.
        for sign_in in sign_ins {
            self.mirror.client.revoke(&sign_in).map_err(sync_refusal)?;
        }
        let rotated = match self.mirror.rotations(&mut self.handle) {
            Ok(count) => count,
            Err(fail) => {
                self.persist();
                return Err(refuse(
                    "rotation_owed",
                    format!(
                        "the device is revoked here, but its collections still need a new key: {}",
                        fail.text()
                    ),
                ));
            }
        };
        self.pass(true);
        let owed = self.mirror.status()["root_rotation_owed"].clone();
        Ok(json!({
            "revoked": target.as_str(),
            "rotated_collections": rotated,
            "root_rotation_owed": owed,
        }))
    }

    /// Enrolls the code's device and waits until the server has it: a code that is shown must work. A failure says
    /// whether the device list held an older code, made here or on another device.
    fn recovery_code(&mut self, code: &str) -> Result<(), (JobError, bool)> {
        let mut older = false;
        self.enroll_recovery_code(code, &mut older)
            .map_err(|error| (error, older))
    }

    fn enroll_recovery_code(&mut self, code: &str, older: &mut bool) -> JobResult<()> {
        let root =
            with_vault(&self.handle, |v| Ok(v.export_root_key()?)).map_err(Fail::into_job)?;
        let keys =
            recovery_device_keys(code, root.expose(), &self.account).map_err(sync_refusal)?;
        // Starts from the newest list and keys: a key epoch made beside another device's own is one the two never share.
        self.pass(true);
        self.recovery_settled()?;
        for again in 0..RECOVERY_TRIES {
            *older |= !self.mirror.client.roster().recovery_devices().is_empty();
            let replaced = self.mirror.replace_recovery(&mut self.handle, &keys);
            let granted = match replaced {
                // The keys the dropped try made did not reach a device that joined in between.
                Ok(()) if again > 0 => self.grant_everyone().map_err(sync_refusal),
                other => other.map_err(Fail::into_job),
            };
            self.persist();
            granted?;
            self.pass(true);
            self.recovery_settled()?;
            // Another device that changed the list first makes the pass drop this change and still end well.
            let roster = self.mirror.client.roster();
            if roster.is_active(keys.id()) && roster.is_recovery(keys.id()) {
                return Ok(());
            }
            // Listed and ended again: another device made a code after this one, and that code stays.
            if roster.entries().iter().any(|e| e.device == *keys.id()) {
                break;
            }
        }
        Err(refuse(
            "sync_first",
            "the recovery code was not set: another device is changing the device list. Try again in a moment",
        ))
    }

    fn recovery_settled(&self) -> JobResult<()> {
        if self.mirror.settled() {
            return Ok(());
        }
        Err(refuse(
            "sync_first",
            format!(
                "the recovery code was not set: {}. Try again when sync works",
                self.mirror.last.message
            ),
        ))
    }

    fn grant_everyone(&mut self) -> crate::Result<()> {
        let me = self.mirror.client.id().clone();
        for id in self.mirror.client.roster().active_ids() {
            if id != me {
                self.mirror.client.grant_keys(&id)?;
            }
        }
        Ok(())
    }

    // ---- one sync pass ----------------------------------------------------------------------------------------

    /// Finishes or gives up a password change whose outcome was never learned. The vault lock is not held while the
    /// server is asked.
    fn settle_password(&mut self) {
        if !matches!(
            with_vault(&self.handle, |v| Ok(v.password_change_pending())),
            Ok(true)
        ) {
            return;
        }
        let Ok(Some(challenge)) = self.server.auth_challenge() else {
            return;
        };
        let settled = with_vault(&self.handle, |v| {
            Ok(settle_rotate(v, Some(&challenge), false, now_secs()))
        });
        if matches!(settled, Ok(Ok(Some(true)))) {
            recovery::password_changed(&self.host);
        }
    }

    fn pass(&mut self, manual: bool) {
        self.settle_password();
        if !self.mirror.may_pass(manual) {
            self.publish();
            return;
        }
        self.syncing = true;
        self.mirror.problem = None;
        self.publish();
        self.mirror
            .pass(&mut self.handle, self.server.as_ref(), manual, now_ms());
        // Files go last: they are named by what the pass just settled.
        self.more_files = false;
        if self.mirror.settled() && !self.mirror.locked {
            if let Some(store) = self.server.files() {
                let position = self.mirror.client().applied_seq();
                self.more_files = self.files.pass(
                    &self.host,
                    &self.handle,
                    store,
                    position,
                    manual,
                    &self.stop,
                );
            }
        }
        self.upkeep();
        self.syncing = false;
        self.persist();
        self.publish();
    }

    /// Takes a newer vault header another device published, or publishes this one (`header_sync`). True when the vault
    /// is on the current header and the server takes it.
    fn sync_header(&mut self) -> bool {
        let Ok(answer) = self.server.auth_header_get() else {
            return false;
        };
        let state =
            answer.and_then(|body| serde_json::from_slice::<crate::SignInState>(&body).ok());
        let record = state.as_ref().and_then(|s| {
            serde_json::from_value::<crate::header_sync::SignedHeader>(s.record.clone()).ok()
        });
        let client = &mut self.mirror.client;
        let Ok(found) = with_vault(&self.handle, |v| Ok(client.sync_header(v, record.as_ref())))
        else {
            return false;
        };
        let found = match found {
            Ok(found) => found,
            Err(error) => {
                self.mirror.problem = Some(format!("the vault header was not accepted: {error}"));
                return false;
            }
        };
        if !found.current {
            return false;
        }
        let Ok(skeleton) = with_vault(&self.handle, |v| Ok(v.skeleton_bytes()?)) else {
            return false;
        };
        let Some(header) = Header::from_file(&skeleton) else {
            return false;
        };
        let Ok(root) = with_vault(&self.handle, |v| Ok(v.export_root_key()?)) else {
            return false;
        };
        let served = state.as_ref().map_or(&[][..], |s| &s.recovery_wraps);
        let wraps = recovery::published_wraps(&self.host, &self.account, root.expose(), served);
        let publish = found.publish.or_else(|| record.clone());
        let Some(publish) = publish else {
            return false;
        };
        let mut mark = publish.version.to_be_bytes().to_vec();
        for wrap in &wraps {
            mark.extend_from_slice(wrap.to_string().as_bytes());
        }
        let mark = crate::header::sha256(&mark);
        if self.header_sent == Some(mark) {
            return true;
        }
        let Ok(value) = serde_json::to_value(&publish) else {
            return false;
        };
        let body = crate::header_body(&header.to_value(), &wraps, &value);
        if !matches!(self.server.auth_header_put(&body), Ok(true)) {
            return false;
        }
        let kept = with_vault(&self.handle, |v| {
            Ok(crate::header_sync::published(v, &publish))
        });
        if !matches!(kept, Ok(Ok(()))) {
            return false;
        }
        self.header_sent = Some(mark);
        true
    }

    /// Keeps what a new browser signs in with up to date (`account_device`): the header and recovery wraps on the
    /// server, and the sign-in device on the device list. Nothing happens for a server without those routes.
    fn upkeep(&mut self) {
        if self.mirror.locked || !self.mirror.settled() || !self.mirror.client.is_member() {
            return;
        }
        if !self.sync_header() {
            return;
        }
        let Ok(root) = with_vault(&self.handle, |v| Ok(v.export_root_key()?)) else {
            return;
        };
        let Ok(sign_in) = crate::sign_in_device_keys(root.expose(), &self.account) else {
            return;
        };
        // While a root rotation is owed, a sign-in device made now would come from the root a removed device holds.
        if self.mirror.status()["root_rotation_owed"].as_bool() == Some(true)
            || self.mirror.client.roster().is_active(sign_in.id())
            || self.mirror.client.enroll_sign_in_device(&sign_in).is_err()
        {
            return;
        }
        self.mirror.unsaved = true;
        // An older sign-in device's end owes the collections a new key.
        let _ = self.mirror.rotations(&mut self.handle);
        self.mirror
            .pass(&mut self.handle, self.server.as_ref(), true, now_ms());
    }

    // ---- status and state -------------------------------------------------------------------------------------

    fn status(&self) -> Value {
        let mut status = self.mirror.status();
        if self.syncing {
            status["state"] = json!("syncing");
        }
        status["configured"] = json!(true);
        status["host"] = json!(self.host.server_host());
        status["pairing"] = json!(self.pairing.is_some());
        status["files"] = self.files.status();
        status
    }

    fn publish(&self) {
        self.host.publish(self.status());
    }

    /// Writes the state file: the client's snapshot, which collections are registered, and any halt.
    fn persist(&mut self) {
        let bytes = match self.mirror.save(&self.host.state_format()) {
            Ok(bytes) => bytes,
            Err(message) => {
                self.mirror.problem = Some(message);
                return;
            }
        };
        match rightkit_fs::atomic::atomic_write_private(&self.host.snapshot_path, &bytes) {
            Ok(()) => self.mirror.unsaved = false,
            Err(e) => {
                self.mirror.problem = Some(format!("the sync state could not be written: {e}"))
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32"), feature = "record-store"))]
#[path = "../../tests/private/driver_native_restore.rs"]
mod native_restore_stage_tests;
