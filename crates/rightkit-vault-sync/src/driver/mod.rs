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
//! * The vault: the `VaultHandle` the vault command set gives its installed hook, passed on by [`SyncHook`].
//! * Writes: [`SyncCommands`] wraps the window's command set. After `vault.save`, `vault.delete` and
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
//! * Device keys: 64 random bytes in the OS credential store, never in a file.
//! * State: `<vault file>.sync`, owner-only, written whole with an atomic replace.
//! * Travel: `travel` takes collections and the sync state off the device together and keeps sync off until they return.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::http::base64_decode;
use crate::{
    Action, ApproverSession, Config as SyncConfig, DeviceId, DeviceKeys, Error as SyncError,
    HttpSyncServer, OpKind, PairingOffer, PairingRequest, PairingReveal, RefusalCode, RosterEntry,
    SignedOp, Snapshot, SyncClient, SyncReport, SyncServer, TokenSource, TransportError,
    MAX_WRONG_CODES,
};
use rightkit_credentials::Store;
use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, JobError, JobResult, SecretKeyStore, Sink, VaultAccess,
    VaultHandle, AGENT_COLLECTION,
};
use rightkit_password_vault::{
    CollectionKeyExport, Error as VaultError, RevisionEnvelope, RootKey, Vault,
};
use serde_json::{json, Value};
use zeroize::Zeroizing;

mod header;
mod join;
mod recovery;
mod relay;
mod travel;

use crate::{seal_bundle, BundleContents, EnrollTranscript};
use header::{
    hex_array, hex_decode, hex_encode, nonce16, random_array, sha256, usable_enc_key, Header,
};
use relay::{Credential, Invitation, Relay, RelayError, Role};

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
    "vault.backup.export",
    "vault.backup.restore",
    "vault.travel.status",
    "vault.travel.leave",
    "vault.travel.return",
];

/// The part of [`SYNC_METHODS`] that is the recovery lifecycle and backup (`recovery`). They run with no sync actor.
const RECOVERY_METHODS: &[&str] = &[
    "vault.recovery.kit",
    "vault.recovery.status",
    "vault.recovery.setup",
    "vault.recovery.rotate",
    "vault.backup.export",
    "vault.backup.restore",
];

/// The part of [`SYNC_METHODS`] that joins this device to an existing account. They run with no vault and no sync actor.
const JOIN_METHODS: &[&str] = &[
    "vault.sync.join_begin",
    "vault.sync.join_offer",
    "vault.sync.join_confirm",
    "vault.sync.join_countersign",
    "vault.sync.join_finish",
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
/// Shortest gap between two passes when a write asks for one.
const MIN_GAP: Duration = Duration::from_secs(5);
/// How long a window call waits for the actor (a pass in flight is bounded by the HTTP client's timeouts).
const REPLY_WAIT: Duration = Duration::from_secs(120);
/// A pairing session that is not finished in this time is dropped.
const PAIRING_TTL: Duration = Duration::from_secs(600);
/// A full reconcile against the vault every this many passes.
const RECONCILE_EVERY: u32 = 10;
/// Exports that could not be queued yet. Past this the oldest is dropped (a reconcile exports the head again).
const MAX_DEFERRED: usize = 512;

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
        enc_key: key("encKey", "enc_key")?,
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

/// The status code of a sync error. `rollback`, `fork`, `self_revoked` and `server_contradicts_roster` are distinct
/// on purpose: each needs a different reaction from the person.
fn code_for(error: &SyncError) -> &'static str {
    match error {
        SyncError::Rollback => "rollback",
        SyncError::Fork => "fork",
        SyncError::SelfRevoked => "self_revoked",
        SyncError::ServerContradictsRoster => "server_contradicts_roster",
        SyncError::NonContiguous | SyncError::CheckpointMismatch => "inconsistent",
        SyncError::Transport(TransportError::Unavailable { .. }) => "offline",
        SyncError::Transport(TransportError::Refused {
            code: RefusalCode::Auth(_),
            ..
        }) => "auth",
        SyncError::Transport(TransportError::Refused { .. })
        | SyncError::Transport(TransportError::Rejected(_)) => "server_refused",
        _ => "error",
    }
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

/// Why a step could not finish. `Locked` ends the actor: the vault locked under it.
enum Fail {
    Locked,
    Other(String),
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

impl From<VaultError> for Fail {
    fn from(error: VaultError) -> Fail {
        match error {
            VaultError::Locked => Fail::Locked,
            other => Fail::Other(other.to_string()),
        }
    }
}

impl From<SyncError> for Fail {
    fn from(error: SyncError) -> Fail {
        Fail::Other(error.to_string())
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

/// One vault revision, exported right after the vault wrote it.
struct Export {
    collection: String,
    item: String,
    vault_revision: String,
    epoch: u64,
    /// The vault ids of the revision's parents (`RevisionEnvelope::parents`).
    parents: Vec<String>,
    /// `RevisionEnvelope::to_bytes`: ciphertext only.
    bytes: Vec<u8>,
}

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
    /// The vault changed somewhere this driver does not watch.
    Reconcile,
    Stop,
}

/// The single live head of `item`, exported. `None` when the item is absent, deleted or in conflict, and (with
/// `client`) when the head is already bound to a sync revision.
fn export_head(
    vault: &mut Vault,
    item: &str,
    client: Option<&SyncClient>,
) -> Result<Option<Export>, Fail> {
    let heads = match vault.heads(item) {
        Ok(heads) => heads,
        Err(VaultError::Unknown(_)) => return Ok(None),
        Err(other) => return Err(other.into()),
    };
    let head = match heads.as_slice() {
        [only] if !only.tombstone => only,
        _ => return Ok(None),
    };
    if client.is_some_and(|c| c.revision_map().sync_revision(&head.revision).is_some()) {
        return Ok(None);
    }
    let envelope = vault.export_revision(item, &head.revision)?;
    export_of(&envelope).map(Some)
}

fn export_of(envelope: &RevisionEnvelope) -> Result<Export, Fail> {
    Ok(Export {
        collection: envelope.collection().to_string(),
        item: envelope.item().to_string(),
        vault_revision: envelope.revision().to_string(),
        epoch: envelope.epoch(),
        parents: envelope.parents().to_vec(),
        bytes: envelope.to_bytes()?,
    })
}

// ---- the host -------------------------------------------------------------------------------------------------

struct Running {
    id: u64,
    tx: Sender<Cmd>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// Opens the sync server at a host name, with the token read before every request.
pub type Connect =
    Arc<dyn Fn(&str, TokenSource) -> Result<Box<dyn SyncServer>, String> + Send + Sync>;

/// What an app decides about its sync host.
pub struct DriverConfig {
    /// The vault file. The sync and recovery state files sit beside it.
    pub vault_file: PathBuf,
    /// The folder of the sync settings file.
    pub settings_dir: PathBuf,
    /// The credential store namespace of this device's sync keys and the bearer token.
    pub store: Store,
    /// Where the vault command set keeps the device Secret Key; joining and restoring save it there.
    pub secret_key: Arc<dyn SecretKeyStore>,
    /// The app's name in its file formats: `<prefix>-sync/1`, `<prefix>-recovery-state/1`, `<prefix>-backup/1`.
    pub format_prefix: String,
    /// Told what could not be saved when no caller is waiting for an answer. Never a secret.
    pub notice: fn(&str),
    /// [`https`] in an app.
    pub connect: Connect,
}

/// The sync worker over HTTPS ([`HttpSyncServer`]).
pub fn https() -> Connect {
    Arc::new(|host, token| {
        HttpSyncServer::first_party(host, token)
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
    /// The vault file: a join writes it, and refuses to when it exists.
    vault_path: PathBuf,
    settings_path: PathBuf,
    settings: Mutex<Settings>,
    store: Store,
    secret_key: Arc<dyn SecretKeyStore>,
    format_prefix: String,
    notice: fn(&str),
    connect: Connect,
    /// The join in progress on this device, if any (it has no vault, so no actor owns it).
    join: Mutex<Option<join::Join>>,
    join_seq: AtomicU64,
    handle: Mutex<Option<VaultHandle>>,
    ctl: Mutex<Option<Running>>,
    status: Mutex<Value>,
    runs: AtomicU64,
    /// The actor could not start (unreadable state, bad settings, a fork found on restore): not retried until the
    /// vault locks and unlocks again.
    boot_failed: AtomicBool,
}

impl SyncHost {
    pub fn new(config: DriverConfig) -> Arc<SyncHost> {
        let settings_path = config.settings_dir.join(SETTINGS_FILE);
        let (server_host, config_error) = read_settings(&settings_path);
        let status = match (&server_host, &config_error) {
            (_, Some(message)) => off_status(false, "not_configured", message),
            (None, None) => off_status(false, "not_configured", "no sync server is configured"),
            (Some(_), None) => off_status(true, "locked", "sync runs while the vault is unlocked"),
        };
        Arc::new(SyncHost {
            snapshot_path: config.vault_file.with_extension("rkpv.sync"),
            vault_path: config.vault_file,
            settings_path,
            settings: Mutex::new(Settings {
                host: server_host,
                error: config_error,
            }),
            store: config.store,
            secret_key: config.secret_key,
            format_prefix: config.format_prefix,
            notice: config.notice,
            connect: config.connect,
            join: Mutex::new(None),
            join_seq: AtomicU64::new(0),
            handle: Mutex::new(None),
            ctl: Mutex::new(None),
            status: Mutex::new(status),
            runs: AtomicU64::new(0),
            boot_failed: AtomicBool::new(false),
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
                    let cmd = Cmd::Window {
                        method: "vault.sync.configure".to_string(),
                        params: json!({ "host": name }),
                        reply,
                    };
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
        let mut status = self.status_value();
        if let Some(map) = status.as_object_mut() {
            map.insert("token_present".to_string(), json!(self.token_present()));
            if map.get("host").is_none_or(Value::is_null) {
                map.insert("host".to_string(), json!(self.server_host()));
            }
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
        let Some(run) = run else {
            return Ok(());
        };
        run.stop.store(true, Ordering::SeqCst);
        let _sent = run.tx.send(Cmd::Stop).is_ok();
        run.thread
            .join()
            .map_err(|_| refuse("error", "the sync thread failed"))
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
        if !matches!(with_vault(&handle, |v| Ok(v.is_unlocked())), Ok(true)) {
            return;
        }
        let Ok(mut ctl) = host.ctl.lock() else {
            return;
        };
        if ctl.is_some() {
            return;
        }
        let id = host.runs.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_host = Arc::clone(host);
        let thread_stop = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("vault-sync".into())
            .spawn(move || actor_main(thread_host, id, handle, rx, thread_stop));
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
        if JOIN_METHODS.contains(&method) {
            return join::call(host, method, params);
        }
        if RECOVERY_METHODS.contains(&method) {
            return recovery::call(host, method, params);
        }
        match method {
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

    /// Runs with the vault lock held: signal only.
    fn on_lock(&self) {
        self.inner.on_lock();
        self.host.stop();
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
            return SyncHost::window_call(&self.host, method, params);
        }
        if dry_run {
            return self.inner.call(method, params, dry_run, emit);
        }
        let item = params.get("id").and_then(Value::as_str);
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
            "vault.create" | "vault.unlock" | "vault.unlock_device" => {
                let result = self.inner.call(method, params, dry_run, emit)?;
                SyncHost::ensure_started(&self.host);
                Ok(result)
            }
            // The window polls this: it also catches an unlock that did not come through here.
            "vault.status" => {
                let result = self.inner.call(method, params, dry_run, emit)?;
                if result.get("unlocked").and_then(Value::as_bool) == Some(true) {
                    SyncHost::ensure_started(&self.host);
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

/// Why the actor stopped syncing by itself. The first three are never retried, and survive a restart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Halt {
    Rollback,
    Fork,
    SelfRevoked,
    ServerContradictsRoster,
}

impl Halt {
    fn code(self) -> &'static str {
        match self {
            Halt::Rollback => "rollback",
            Halt::Fork => "fork",
            Halt::SelfRevoked => "self_revoked",
            Halt::ServerContradictsRoster => "server_contradicts_roster",
        }
    }

    /// Kept in the state file. A server that contradicts the roster is a claim the next pass re-checks; the
    /// other three are findings that need the person.
    fn persisted(self) -> Option<&'static str> {
        match self {
            Halt::ServerContradictsRoster => None,
            other => Some(other.code()),
        }
    }

    fn parse(code: &str) -> Option<Halt> {
        [Halt::Rollback, Halt::Fork, Halt::SelfRevoked]
            .into_iter()
            .find(|h| h.code() == code)
    }

    fn from_error(error: &SyncError) -> Option<Halt> {
        match error {
            SyncError::Rollback => Some(Halt::Rollback),
            SyncError::Fork => Some(Halt::Fork),
            SyncError::SelfRevoked => Some(Halt::SelfRevoked),
            SyncError::ServerContradictsRoster => Some(Halt::ServerContradictsRoster),
            _ => None,
        }
    }
}

struct Last {
    code: &'static str,
    message: String,
    at: Option<u64>,
    retry_at: Option<u64>,
}

#[derive(Default)]
struct Counters {
    rejected: usize,
    roster_refused: usize,
    wraps_refused: usize,
    contention: bool,
    overflow: usize,
}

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

struct CollectionFacts {
    id: String,
    name: String,
    current: u64,
    /// Every epoch the vault holds, oldest first.
    keys: Vec<CollectionKeyExport>,
}

#[derive(Default)]
struct Facts {
    collections: Vec<CollectionFacts>,
    exports: Vec<Export>,
    /// Synced items the vault no longer has.
    deleted: Vec<(String, String)>,
}

/// A revision or tombstone another device wrote, not yet applied to the vault.
struct Incoming {
    seq: u64,
    sync_revision: String,
    kind: OpKind,
    collection: String,
    item: String,
    epoch: u64,
    ciphertext: Vec<u8>,
}

#[derive(Default)]
struct Imported {
    /// (sync revision, vault revision, epoch) to bind.
    bound: Vec<(String, String, u64)>,
    /// Sync revisions the vault refused for good.
    refused: Vec<String>,
    /// Not importable yet (a key or collection is missing).
    waiting: usize,
}

struct Actor {
    host: Arc<SyncHost>,
    handle: VaultHandle,
    client: SyncClient,
    server: Box<dyn SyncServer>,
    account: String,
    /// Collections whose key this client has been registered with (and wrapped to the other devices).
    registered: BTreeSet<String>,
    halt: Option<Halt>,
    deferred: Vec<Export>,
    diverged: BTreeSet<String>,
    refused_imports: BTreeSet<String>,
    pairing: Option<Pairing>,
    pairing_seq: u64,
    unsaved: bool,
    import_due: bool,
    purge_due: bool,
    import_waiting: usize,
    passes: u32,
    syncing: bool,
    gone: bool,
    problem: Option<String>,
    last: Last,
    counters: Counters,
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

/// The bearer token, read from the OS credential store before every request.
fn token_source(store: &Store) -> TokenSource {
    let store = store.clone();
    Box::new(move || store.get_text(TOKEN_ACCOUNT).ok().flatten())
}

/// The state file's bytes: the client's snapshot, which collections are registered, and any halt.
fn encode_state(
    format: &str,
    account: &str,
    halt: Option<&str>,
    registered: &BTreeSet<String>,
    snapshot: Snapshot,
) -> Result<Vec<u8>, String> {
    let snapshot = serde_json::to_value(snapshot)
        .map_err(|e| format!("the sync state could not be encoded: {e}"))?;
    let document = json!({
        "format": format,
        "account": account,
        "halt": halt,
        "registered": registered.iter().collect::<Vec<_>>(),
        "snapshot": snapshot,
    });
    serde_json::to_vec(&document).map_err(|e| format!("the sync state could not be encoded: {e}"))
}

type BootError = (String, String);

fn boot_error(code: &str, message: impl Into<String>) -> BootError {
    (code.to_string(), message.into())
}

fn actor_main(
    host: Arc<SyncHost>,
    run: u64,
    handle: VaultHandle,
    rx: Receiver<Cmd>,
    stop: Arc<AtomicBool>,
) {
    match Actor::boot(&host, handle) {
        Ok(mut actor) => actor.run(&rx, &stop),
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
    fn boot(host: &Arc<SyncHost>, handle: VaultHandle) -> Result<Actor, BootError> {
        let server_host = host
            .server_host()
            .ok_or_else(|| boot_error("not_configured", "no sync server is configured"))?;
        let account = with_vault(&handle, |v| Ok(v.account().to_string()))
            .map_err(|f| boot_error("locked", f.text()))?;
        let keys = device_keys(&host.store).map_err(|m| boot_error("key_store", m))?;
        let server = (host.connect)(&server_host, token_source(&host.store))
            .map_err(|e| boot_error("settings", e))?;
        let (client, registered, halt) = match std::fs::read(&host.snapshot_path) {
            Ok(bytes) => load_state(&bytes, &host.state_format(), &account, keys)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let client = SyncClient::create(&account, keys, SyncConfig::default())
                    .map_err(|e| boot_error(code_for(&e), e.to_string()))?;
                (client, BTreeSet::new(), None)
            }
            Err(e) => {
                return Err(boot_error(
                    "state",
                    format!("the sync state could not be read: {e}"),
                ))
            }
        };
        Ok(Actor {
            host: Arc::clone(host),
            handle,
            client,
            server,
            account,
            registered,
            halt,
            deferred: Vec::new(),
            diverged: BTreeSet::new(),
            refused_imports: BTreeSet::new(),
            pairing: None,
            pairing_seq: 0,
            unsaved: true,
            import_due: true,
            purge_due: false,
            import_waiting: 0,
            passes: 0,
            syncing: false,
            gone: false,
            problem: None,
            last: Last {
                code: "starting",
                message: "sync is starting".to_string(),
                at: None,
                retry_at: None,
            },
            counters: Counters::default(),
        })
    }

    /// The actor's loop: wait for a command or the next pass, whichever comes first. Ends on `stop`, on a closed
    /// channel or when the vault locked under it, then writes its state.
    fn run(&mut self, rx: &Receiver<Cmd>, stop: &AtomicBool) {
        let mut last_pass: Option<Instant> = None;
        let mut soon = false;
        while !stop.load(Ordering::SeqCst) && !self.gone {
            if self.unsaved {
                self.persist();
            }
            let now = Instant::now();
            let due = match last_pass {
                None => now,
                Some(at) => at + if soon { MIN_GAP } else { TICK },
            };
            if now >= due {
                self.pass(false);
                last_pass = Some(Instant::now());
                soon = false;
                continue;
            }
            match rx.recv_timeout(due - now) {
                Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(cmd) => {
                    if self.handle(cmd) {
                        soon = true;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.expire_pairing();
        }
        // Whatever was queued while the vault was locking still reaches the offline queue (it needs no vault).
        while let Ok(cmd) = rx.try_recv() {
            if !matches!(cmd, Cmd::Window { .. } | Cmd::Stop) {
                self.handle(cmd);
            }
        }
        self.persist();
    }

    /// Applies one command. `true` when a sync pass should follow soon.
    fn handle(&mut self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Put(export) => {
                self.enqueue(export);
                self.changed();
                true
            }
            Cmd::Delete { collection, item } => {
                self.delete(&collection, &item);
                self.changed();
                true
            }
            Cmd::Resolve {
                collection,
                item,
                export,
            } => {
                self.resolve(&collection, &item, export);
                self.changed();
                true
            }
            Cmd::Window {
                method,
                params,
                reply,
            } => {
                let result = self.window(&method, &params);
                let _sent = reply.send(result).is_ok();
                false
            }
            Cmd::Reconcile => {
                if let Err(fail) = self.reconcile() {
                    self.fail(fail);
                }
                self.changed();
                true
            }
            Cmd::Stop => false,
        }
    }

    fn changed(&mut self) {
        self.unsaved = true;
        self.publish();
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
            "vault.sync.configure" => self.move_to_host(params),
            other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
        }
    }

    /// The roster: every enrolled device, this one marked, revoked ones with who revoked them.
    fn devices(&self) -> Value {
        let roster = self.client.roster();
        let me = self.client.id();
        let list: Vec<Value> = roster
            .entries()
            .iter()
            .filter(|entry| entry.action == Action::Enroll)
            .map(|entry| {
                let revoked = roster
                    .device(&entry.device)
                    .and_then(|record| record.revoked.as_ref());
                json!({
                    "id": entry.device.as_str(),
                    "this_device": entry.device == *me,
                    "root": entry.device == *roster.root(),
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
            "pending_changes": self.client.pending_roster_entries().len(),
        })
    }

    /// Moves a running sync to the host `vault.sync.configure` just saved.
    fn move_to_host(&mut self, params: &Value) -> JobResult<Value> {
        let name = text(params, "host")?;
        self.server = (self.host.connect)(name, token_source(&self.host.store))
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
                let (session, offer) = self.client.begin_pairing(&request).map_err(sync_refusal)?;
                pairing.session = Some(session);
                json!({
                    "session": id, "offer": offer_value(&offer),
                    "expires_in": PAIRING_TTL.as_secs(), "relay": false,
                })
            }
            None => {
                if !self.client.is_member() {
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
                    Credential::Bearer(token_source(&self.host.store)),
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
                    let (session, offer) =
                        self.client.begin_pairing(&request).map_err(sync_refusal)?;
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
        let (root, file) = with_vault(&self.handle, |v| Ok((v.export_root_key()?, v.to_bytes()?)))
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
        if !usable_enc_key(&draft.enc_key) {
            return Err(refuse("invalid", "the new device's key is not usable"));
        }
        let (root, header) = self.enrollment_material()?;
        let entry = self
            .client
            .finish_enrollment(draft, signature)
            .map_err(sync_refusal)?;
        pairing.draft = None;
        self.unsaved = true;
        let granted = self
            .client
            .grant_keys(&entry.device)
            .map_err(sync_refusal)?;
        let roster = self.client.roster();
        let transcript = EnrollTranscript {
            slot: &pairing.slot,
            account: &self.account,
            approver: self.client.id().as_str(),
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
        if target == *self.client.id() {
            return Err(refuse(
                "invalid",
                "a device cannot revoke itself: use another device",
            ));
        }
        self.client.revoke(&target).map_err(sync_refusal)?;
        self.unsaved = true;
        let rotated = match self.rotations() {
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
        Ok(json!({ "revoked": target.as_str(), "rotated_collections": rotated }))
    }

    // ---- one sync pass ----------------------------------------------------------------------------------------

    fn pass(&mut self, manual: bool) {
        if let Some(halt) = self.halt {
            if manual && halt == Halt::ServerContradictsRoster {
                self.halt = None;
            } else {
                self.publish();
                return;
            }
        }
        self.syncing = true;
        self.problem = None;
        self.publish();
        self.passes = self.passes.saturating_add(1);
        if manual || self.passes == 1 || self.passes.is_multiple_of(RECONCILE_EVERY) {
            if let Err(fail) = self.reconcile() {
                self.fail(fail);
            }
        }
        if !self.gone {
            if let Err(fail) = self.rotations() {
                self.fail(fail);
            }
            self.retry_deferred();
            let now = now_ms();
            match self.client.sync(self.server.as_ref(), now) {
                Ok(report) => self.accept(report),
                Err(error) => self.refused(&error),
            }
            if self.halt.is_none() && (self.import_due || self.purge_due) {
                if let Err(fail) = self.import_remote() {
                    self.fail(fail);
                }
            }
        }
        self.syncing = false;
        self.unsaved = true;
        self.persist();
        self.publish();
    }

    fn fail(&mut self, fail: Fail) {
        match fail {
            Fail::Locked => self.gone = true,
            Fail::Other(message) => self.problem = Some(message),
        }
    }

    fn accept(&mut self, report: SyncReport) {
        self.counters.rejected += report.rejected.len();
        self.counters.roster_refused += report.roster_refused.len();
        self.counters.wraps_refused += report.wraps_refused;
        self.counters.contention = report.roster_contention;
        if report.pulled_ops > 0 || report.wraps_accepted > 0 {
            self.import_due = true;
        }
        if report.purged_items > 0 {
            self.purge_due = true;
        }
        let waiting = report.deferred_until_ms;
        self.last = Last {
            code: if waiting.is_some() { "backoff" } else { "ok" },
            message: if waiting.is_some() {
                "sync is waiting out a retry delay".to_string()
            } else {
                "synced".to_string()
            },
            at: if waiting.is_some() {
                self.last.at
            } else {
                Some(now_secs())
            },
            retry_at: waiting.map(|ms| ms / 1000),
        };
    }

    /// A failed pass. A rollback, a fork and the end of this device's membership stop sync until the person acts: a
    /// rollback is never retried. A server that contradicts the roster stops automatic passes; only the person's
    /// `vault.sync.now` tries again.
    fn refused(&mut self, error: &SyncError) {
        self.halt = Halt::from_error(error);
        self.last = Last {
            code: code_for(error),
            message: error.to_string(),
            at: self.last.at,
            retry_at: None,
        };
    }

    fn retry_deferred(&mut self) {
        for export in std::mem::take(&mut self.deferred) {
            self.enqueue(export);
        }
    }

    // ---- vault -> sync ----------------------------------------------------------------------------------------

    /// Brings the client in line with the vault: collections and their key epochs, revisions the engine wrote that
    /// never reached the queue, and items the vault deleted.
    fn reconcile(&mut self) -> Result<(), Fail> {
        let client = &self.client;
        let facts = with_vault(&self.handle, |v| gather(v, client))?;
        for collection in &facts.collections {
            self.sync_collection(collection);
        }
        for export in facts.exports {
            if !self
                .deferred
                .iter()
                .any(|d| d.vault_revision == export.vault_revision)
            {
                self.enqueue(export);
            }
        }
        for (collection, item) in facts.deleted {
            self.delete(&collection, &item);
        }
        Ok(())
    }

    /// Registers a collection's keys with the client, or moves the client to the vault's newer epoch.
    fn sync_collection(&mut self, collection: &CollectionFacts) {
        self.client
            .set_collection_name(&collection.id, &collection.name);
        let first = !self.registered.contains(&collection.id);
        for key in &collection.keys {
            let epoch = key.epoch();
            let have = self.client.key_book().current_epoch(&collection.id);
            let result: Result<(), SyncError> = if first {
                if epoch < collection.current {
                    self.client
                        .load_collection_key(&collection.id, epoch, key.expose())
                } else if epoch == collection.current {
                    match self
                        .client
                        .register_collection_at(&collection.id, epoch, key.expose())
                    {
                        // `Refused`: the collection is already registered (its key arrived by wrap first).
                        Ok(_) | Err(SyncError::Refused(_)) => {
                            self.registered.insert(collection.id.clone());
                            self.unsaved = true;
                            Ok(())
                        }
                        Err(e) => Err(e),
                    }
                } else {
                    Ok(())
                }
            } else {
                match have {
                    None => self
                        .client
                        .load_collection_key(&collection.id, epoch, key.expose()),
                    Some(h) if epoch == h.saturating_add(1) && epoch == collection.current => self
                        .client
                        .rotate_collection_at(&collection.id, epoch, key.expose())
                        .map(|_| ()),
                    Some(h) if epoch > h => {
                        self.client
                            .load_collection_key(&collection.id, epoch, key.expose())
                    }
                    Some(_) => Ok(()),
                }
            };
            if let Err(e) = result {
                self.problem = Some(format!("collection keys: {e}"));
            }
        }
    }

    /// Queues a revision the vault wrote. Held back, never forced, when the vault's parents are not the heads this
    /// client has: queuing it would make a silent last-writer-wins of a fork the vault shows as a conflict.
    fn enqueue(&mut self, export: Export) {
        let export = if self.diverges(&export) {
            match self.supersede(&export) {
                Ok(Some(newer)) => newer,
                Ok(None) => export,
                Err(fail) => {
                    self.fail(fail);
                    export
                }
            }
        } else {
            export
        };
        if self.diverges(&export) {
            self.diverged.insert(export.vault_revision.clone());
            self.defer(
                export,
                "the revision does not follow the synced heads".to_string(),
            );
            return;
        }
        let queued = self.client.put_revision(
            &export.collection,
            &export.item,
            &export.vault_revision,
            export.epoch,
            export.bytes.clone(),
        );
        match queued {
            Ok(_) => {
                self.diverged.remove(&export.vault_revision);
                self.unsaved = true;
            }
            // Bound already: a reconcile and a write raced, and one of them won.
            Err(SyncError::Refused("that vault revision is already bound")) => {}
            Err(e) => self.defer(export, e.to_string()),
        }
    }

    /// The vault may have replaced the synced revision more than once since: its one head then goes out naming the
    /// synced heads as its parents. `None` while a synced head has not reached the vault or the vault shows a conflict.
    fn supersede(&self, export: &Export) -> Result<Option<Export>, Fail> {
        let Some(view) = self.client.item(&export.collection, &export.item) else {
            return Ok(None);
        };
        let map = self.client.revision_map();
        let Some(replaced) = view
            .heads
            .iter()
            .map(|h| map.vault_revision(&h.revision).map(str::to_string))
            .collect::<Option<Vec<String>>>()
        else {
            return Ok(None);
        };
        with_vault(&self.handle, |v| {
            match v.heads(&export.item).as_deref() {
                Ok([head]) if !head.tombstone => {}
                Err(VaultError::Locked) => return Err(Fail::Locked),
                _ => return Ok(None),
            }
            match v.export_superseding(&export.item, &replaced) {
                Ok(envelope) => Ok(Some(export_of(&envelope)?)),
                Err(VaultError::Locked) => Err(Fail::Locked),
                Err(_) => Ok(None),
            }
        })
    }

    fn defer(&mut self, export: Export, why: String) {
        self.problem = Some(format!("a change is waiting to be queued: {why}"));
        if self
            .deferred
            .iter()
            .any(|d| d.vault_revision == export.vault_revision)
        {
            return;
        }
        if self.deferred.len() >= MAX_DEFERRED {
            self.deferred.remove(0);
            self.counters.overflow += 1;
        }
        self.deferred.push(export);
    }

    /// Whether the revision's vault parents, translated to sync revisions, are not exactly the item's sync heads.
    fn diverges(&self, export: &Export) -> bool {
        let Some(view) = self.client.item(&export.collection, &export.item) else {
            return false;
        };
        let heads: BTreeSet<&str> = view.heads.iter().map(|h| h.revision.as_str()).collect();
        match self.client.revision_map().sync_parents(&export.parents) {
            Some(parents) => {
                parents
                    .iter()
                    .map(String::as_str)
                    .collect::<BTreeSet<&str>>()
                    != heads
            }
            None => true,
        }
    }

    fn delete(&mut self, collection: &str, item: &str) {
        match self.client.delete(collection, item) {
            Ok(_) => self.unsaved = true,
            Err(SyncError::UnknownItem | SyncError::ItemTombstoned) => {}
            Err(e) => self.problem = Some(format!("a delete could not be queued: {e}")),
        }
    }

    /// The user resolved a conflict in the vault. The merge goes out naming every sync head as a parent; if the
    /// client sees no conflict it falls back to an ordinary write (and the divergence guard).
    fn resolve(&mut self, collection: &str, item: &str, export: Option<Export>) {
        match export {
            Some(export) => {
                let merged = self
                    .client
                    .resolve(collection, item, Some(export.bytes.clone()));
                let bound = match merged {
                    Ok(receipt) => self.client.bind_remote(
                        &receipt.revision,
                        &export.vault_revision,
                        export.epoch,
                    ),
                    Err(e) => Err(e),
                };
                match bound {
                    Ok(()) => self.unsaved = true,
                    Err(_) => self.enqueue(export),
                }
            }
            None => match self.client.resolve(collection, item, None) {
                Ok(_) => self.unsaved = true,
                Err(_) => self.delete(collection, item),
            },
        }
    }

    /// The revoker rotates: every collection that owes a new epoch because of a revocation this device made gets
    /// one in the vault, and the client wraps it to the devices that remain.
    fn rotations(&mut self) -> Result<usize, Fail> {
        let me = self.client.id().clone();
        let owed: Vec<_> = self
            .client
            .rotation_demands()
            .into_iter()
            .filter(|d| d.revoked_by == me)
            .collect();
        let mut done = 0;
        for demand in owed {
            let fresh = with_vault(&self.handle, |v| {
                // Already past the epoch the revoked device holds (a reconcile will load it).
                match v.collection_epoch(&demand.collection) {
                    Ok(epoch) if epoch <= demand.from_epoch => {}
                    Ok(_) | Err(VaultError::Unknown(_)) => return Ok(None),
                    Err(e) => return Err(e.into()),
                }
                let epoch = v.rotate_collection(&demand.collection)?;
                Ok(Some(v.export_collection_key(&demand.collection, epoch)?))
            })?;
            if let Some(key) = fresh {
                self.client
                    .rotate_collection_at(&demand.collection, key.epoch(), key.expose())?;
                self.unsaved = true;
                done += 1;
            }
        }
        Ok(done)
    }

    // ---- sync -> vault ----------------------------------------------------------------------------------------

    /// Applies what the pass verified: collection keys that arrived by wrap, then every revision and tombstone
    /// another device wrote, in log order, so a revision's parents are in the vault before it is. A tombstone is
    /// applied only where it is the item's one head, and only after the sync layer verified it.
    fn import_remote(&mut self) -> Result<(), Fail> {
        let client = &self.client;
        with_vault(&self.handle, |v| adopt_keys(v, client, &self.registered))?;
        let plan = self.plan_import();
        let purge = self.purge_due;
        let now = now_secs();
        let imported = with_vault(&self.handle, |v| apply_incoming(v, &plan, purge, now))?;
        for (sync_revision, vault_revision, epoch) in &imported.bound {
            if let Err(e) = self
                .client
                .bind_remote(sync_revision, vault_revision, *epoch)
            {
                self.problem = Some(format!("a revision could not be bound: {e}"));
            }
        }
        self.refused_imports.extend(imported.refused);
        self.import_waiting = imported.waiting;
        self.import_due = imported.waiting > 0;
        self.purge_due = false;
        self.unsaved = true;
        Ok(())
    }

    fn plan_import(&self) -> Vec<Incoming> {
        let refused: BTreeSet<String> = self
            .client
            .refused()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let me = self.client.id().clone();
        let map = self.client.revision_map();
        let mut plan: Vec<Incoming> = self
            .client
            .snapshot()
            .ops
            .into_iter()
            .filter_map(|stored| {
                let seq = stored.server_seq?;
                let op = stored.op;
                if op.device == me
                    || op.account != self.account
                    || refused.contains(&op.op_id)
                    || self.refused_imports.contains(&op.revision)
                {
                    return None;
                }
                match op.kind {
                    OpKind::Put if map.vault_revision(&op.revision).is_some() => return None,
                    OpKind::Delete if !self.is_clean_delete(&op) => return None,
                    _ => {}
                }
                Some(Incoming {
                    seq,
                    sync_revision: op.revision,
                    kind: op.kind,
                    collection: op.collection,
                    item: op.item,
                    epoch: op.key_epoch,
                    ciphertext: op.ciphertext,
                })
            })
            .collect();
        plan.sort_by_key(|incoming| incoming.seq);
        plan
    }

    /// The tombstone is the item's one head: nothing concurrent with it, so the vault may delete.
    fn is_clean_delete(&self, op: &SignedOp) -> bool {
        self.client
            .item(&op.collection, &op.item)
            .is_some_and(|view| {
                view.heads.len() == 1 && view.heads.iter().all(|h| h.revision == op.revision)
            })
    }

    // ---- status and state -------------------------------------------------------------------------------------

    fn status(&self) -> Value {
        let state = if self.syncing {
            "syncing"
        } else if self.halt.is_some() {
            "halted"
        } else {
            match self.last.code {
                "ok" => "idle",
                "starting" => "starting",
                "backoff" => "backoff",
                _ => "error",
            }
        };
        let code = self.halt.map_or(self.last.code, Halt::code);
        let delete_conflicts = self
            .client
            .conflicts()
            .iter()
            .filter(|view| view.heads.iter().any(|h| h.kind == OpKind::Delete))
            .count();
        json!({
            "configured": true,
            "state": state,
            "code": code,
            "message": self.last.message,
            "problem": self.problem,
            "host": self.host.server_host(),
            "account": self.account,
            "device_id": self.client.id().as_str(),
            "member": self.client.is_member(),
            "last_sync_at": self.last.at,
            "retry_at": self.last.retry_at,
            "head_seq": self.client.applied_seq(),
            "pinned_seq": self.client.pinned_seq(),
            "pending_ops": self.client.pending_ops().len(),
            "conflicts": self.client.conflicts().len(),
            "delete_conflicts": delete_conflicts,
            "refused_ops": self.client.refused().len(),
            "rotation_owed": self.client.rotation_demands().len(),
            "active_devices": self.client.roster().active_ids().len(),
            "deferred_exports": self.deferred.len(),
            "diverged_exports": self.diverged.len(),
            "dropped_exports": self.counters.overflow,
            "import_waiting": self.import_waiting,
            "import_refused": self.refused_imports.len(),
            "rejected_ops": self.counters.rejected,
            "roster_refused": self.counters.roster_refused,
            "wraps_refused": self.counters.wraps_refused,
            "roster_contention": self.counters.contention,
            "pairing": self.pairing.is_some(),
        })
    }

    fn publish(&self) {
        self.host.publish(self.status());
    }

    /// Writes the state file: the client's snapshot, which collections are registered, and any halt.
    fn persist(&mut self) {
        let bytes = match encode_state(
            &self.host.state_format(),
            &self.account,
            self.halt.and_then(Halt::persisted),
            &self.registered,
            self.client.snapshot(),
        ) {
            Ok(bytes) => bytes,
            Err(message) => {
                self.problem = Some(message);
                return;
            }
        };
        match rightkit_fs::atomic::atomic_write_private(&self.host.snapshot_path, &bytes) {
            Ok(()) => self.unsaved = false,
            Err(e) => self.problem = Some(format!("the sync state could not be written: {e}")),
        }
    }
}

/// Reads the state file. A file that is damaged, or belongs to another vault account, stops sync: starting again
/// from nothing would reset every rollback and fork protection the file carries.
fn load_state(
    bytes: &[u8],
    format: &str,
    account: &str,
    keys: DeviceKeys,
) -> Result<(SyncClient, BTreeSet<String>, Option<Halt>), BootError> {
    let unreadable = || boot_error("state", "the sync state file is not readable");
    let doc: Value = serde_json::from_slice(bytes).map_err(|_| unreadable())?;
    if doc.get("format").and_then(Value::as_str) != Some(format) {
        return Err(unreadable());
    }
    if doc.get("account").and_then(Value::as_str) != Some(account) {
        return Err(boot_error(
            "state",
            "the sync state belongs to another vault account",
        ));
    }
    let snapshot: Snapshot =
        serde_json::from_value(doc.get("snapshot").cloned().unwrap_or(Value::Null))
            .map_err(|_| unreadable())?;
    let registered: BTreeSet<String> = doc
        .get("registered")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let halt = doc
        .get("halt")
        .and_then(Value::as_str)
        .and_then(Halt::parse);
    let client = SyncClient::restore(account, keys, SyncConfig::default(), &snapshot)
        .map_err(|e| boot_error(code_for(&e), e.to_string()))?;
    Ok((client, registered, halt))
}

// ---- work done under the vault lock ---------------------------------------------------------------------------

/// Reads what sync needs from the vault in one piece: collections with their keys, unbound heads exported, and the
/// synced items the vault has deleted. The reserved agent collection is never synced.
fn gather(vault: &mut Vault, client: &SyncClient) -> Result<Facts, Fail> {
    let all = vault.collections()?;
    let agent = all
        .iter()
        .find(|c| c.name == AGENT_COLLECTION)
        .map(|c| c.id.clone());
    let mut facts = Facts::default();
    for collection in all
        .iter()
        .filter(|c| agent.as_deref() != Some(c.id.as_str()))
    {
        let current = vault.collection_epoch(&collection.id)?;
        let mut keys = Vec::new();
        for epoch in vault.collection_epochs(&collection.id)? {
            keys.push(vault.export_collection_key(&collection.id, epoch)?);
        }
        facts.collections.push(CollectionFacts {
            id: collection.id.clone(),
            name: collection.name.clone(),
            current,
            keys,
        });
    }
    let trashed = vault.trashed()?.into_iter().map(|t| t.summary);
    for summary in vault.list()?.into_iter().chain(trashed) {
        if agent.as_deref() == Some(summary.collection.as_str()) {
            continue;
        }
        if let Some(export) = export_head(vault, &summary.id, Some(client))? {
            facts.exports.push(export);
        }
    }
    for view in client.items() {
        let Some(head) = view.heads.first() else {
            continue;
        };
        let live_and_bound = view.heads.len() == 1
            && head.kind == OpKind::Put
            && client
                .revision_map()
                .vault_revision(&head.revision)
                .is_some();
        // A collection the vault does not hold is away or not adopted yet: nothing was deleted.
        if !live_and_bound || !all.iter().any(|c| c.id == view.collection) {
            continue;
        }
        match vault.heads(&view.item) {
            Err(VaultError::Unknown(_)) => facts
                .deleted
                .push((view.collection.clone(), view.item.clone())),
            Err(VaultError::Locked) => return Err(Fail::Locked),
            _ => {}
        }
    }
    Ok(facts)
}

/// A name for a collection that arrived by key distribution: only its id and keys travel, not its name.
fn placeholder_name(collection: &str) -> String {
    let short: String = collection
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect();
    format!("Synced vault {short}")
}

/// Collections and key epochs the client holds that the vault does not: adopt the collection, or import the key.
fn adopt_keys(
    vault: &mut Vault,
    client: &SyncClient,
    registered: &BTreeSet<String>,
) -> Result<(), Fail> {
    let book = client.key_book();
    for collection in book.collections() {
        let epochs = book.epochs(&collection);
        match vault.collection_epochs(&collection) {
            Ok(have) => {
                for epoch in epochs.iter().filter(|e| !have.contains(e)) {
                    if let Some(key) = book.key(&collection, *epoch) {
                        vault.import_collection_key(&collection, *epoch, key)?;
                    }
                }
            }
            // This vault had it and it left (travel): it comes back from its file, not from here.
            Err(VaultError::Unknown(_)) if registered.contains(&collection) => {}
            Err(VaultError::Unknown(_)) => {
                let mut ordered = epochs.iter();
                if let Some(first) = ordered.next() {
                    if let Some(key) = book.key(&collection, *first) {
                        let name = book
                            .collection_name(&collection)
                            .map(str::to_owned)
                            .unwrap_or_else(|| placeholder_name(&collection));
                        vault.adopt_collection(&collection, &name, *first, key)?;
                    }
                    for epoch in ordered {
                        if let Some(key) = book.key(&collection, *epoch) {
                            vault.import_collection_key(&collection, *epoch, key)?;
                        }
                    }
                }
            }
            Err(other) => return Err(other.into()),
        }
    }
    Ok(())
}

/// Imports the planned revisions and applies the planned tombstones. A revision whose key or collection is missing
/// waits; one the vault refuses, or whose envelope names another item or epoch than the signed operation, is
/// refused for good. `purge` also drops the tombstones the sync layer collected.
fn apply_incoming(
    vault: &mut Vault,
    plan: &[Incoming],
    purge: bool,
    now: u64,
) -> Result<Imported, Fail> {
    let mut done = Imported::default();
    for incoming in plan {
        match incoming.kind {
            OpKind::Put => {
                let envelope = match RevisionEnvelope::from_bytes(&incoming.ciphertext) {
                    Ok(envelope) => envelope,
                    Err(_) => {
                        done.refused.push(incoming.sync_revision.clone());
                        continue;
                    }
                };
                let matches_op = envelope.collection() == incoming.collection
                    && envelope.item() == incoming.item
                    && envelope.epoch() == incoming.epoch
                    && !envelope.is_tombstone();
                if !matches_op {
                    done.refused.push(incoming.sync_revision.clone());
                    continue;
                }
                match vault.import_revision(&envelope, now) {
                    Ok(_) => done.bound.push((
                        incoming.sync_revision.clone(),
                        envelope.revision().to_string(),
                        envelope.epoch(),
                    )),
                    Err(VaultError::Locked) => return Err(Fail::Locked),
                    Err(VaultError::Unknown(_)) => done.waiting += 1,
                    Err(_) => done.refused.push(incoming.sync_revision.clone()),
                }
            }
            OpKind::Delete => match vault.heads(&incoming.item) {
                Ok(_) => match vault.delete_at(&incoming.item, now) {
                    Ok(_) => {}
                    Err(VaultError::Locked) => return Err(Fail::Locked),
                    Err(_) => done.refused.push(incoming.sync_revision.clone()),
                },
                // Not in this vault, or already deleted.
                Err(VaultError::Unknown(_)) => {}
                Err(VaultError::Locked) => return Err(Fail::Locked),
                Err(_) => done.refused.push(incoming.sync_revision.clone()),
            },
        }
    }
    if purge {
        vault.purge_tombstones(now)?;
    }
    Ok(done)
}
