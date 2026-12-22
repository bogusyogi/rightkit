//! The vault as an engine command set: `vault.*` methods over one vault file, for an app's engine process.
//!
//! The command set owns the vault and its lock state for the life of the process. The device Secret Key
//! lives wherever the host's [`SecretKeyStore`] keeps it; the password is never stored. Summaries carry no
//! secret values: a secret crosses this boundary only as the answer to `vault.reveal` or `vault.generate`,
//! and at `vault.create`, which returns the Secret Key once for the Emergency Kit.
//!
//! | Method | Params | Result |
//! | --- | --- | --- |
//! | `vault.status` | | `{exists, unlocked, has_secret_key, device_unlock: {state, mechanism, less_protected}, account?}` |
//! | `vault.create` | `{password, collection?}` | `{account, secret_key}` |
//! | `vault.unlock` | `{password, secret_key?}` | status |
//! | `vault.unlock_device` | | status (prompts Touch ID / Windows Hello; no password) |
//! | `vault.enroll_device` | | status (vault must be unlocked; prompts) |
//! | `vault.unenroll_device` | | status |
//! | `vault.lock` | | status |
//! | `vault.change_password` | `{new_password}` | status |
//! | `vault.collections` | | `{collections: [{id, name, items}]}` |
//! | `vault.collection.add` | `{name}` | collection |
//! | `vault.list` | | `{items: [summary]}` |
//! | `vault.get` | `{id}` | summary |
//! | `vault.matches` | `{url}` | `{items: [summary]}` |
//! | `vault.reveal` | `{id, field}` (the extension adds `url`) | `{value}` |
//! | `vault.capture` | `{origin, username, password, title, item_id?}` | `{queued: true}` (the browser extension only) |
//! | `vault.capture.take` | | `{captures: [{id, origin, username, password, title, item_id?, at}]}` (window only; empties the queue) |
//! | `vault.search` | `{query?: {text, kinds, collection, folder, tags, favorites_only, templates, sort, limit}}` | `{items}` without secrets |
//! | `vault.validate` | `{kind, meta?, fields?, secrets?}` | `{valid: true}` or the reason |
//! | `vault.hotp` | `{id, expected_revision}` | `{code, counter, revision}`; the counter is saved first |
//! | `vault.recovery_code.status` | `{id}` | `{total, left}` |
//! | `vault.recovery_code.take` | `{id, expected_revision}` | `{value}`; the code is marked used first |
//! | `vault.recovery_code.replace` | `{id, expected_revision, codes}` | `{total, left}` |
//! | `vault.generate.passphrase` | `{words?, separator?, capitalize?, number?}` | `{value, entropy_bits}` |
//! | `vault.generate.username` | `{style?: words\|random}` | `{value}` |
//! | `vault.generated.keep` | `{kind, value}` | `{id}` |
//! | `vault.generated.list` |  | `{values: [{id, kind, at, length}]}` |
//! | `vault.generated.reveal` | `{id}` | `{value}` |
//! | `vault.generated.forget` | `{id}` | `{forgotten: true}` |
//! | `vault.generated.clear` |  | `{cleared: true}` |
//! | `vault.events` |  | `{events}`, newest first |
//! | `vault.defaults.get` |  | `{collection?, card?, identity?}` |
//! | `vault.defaults.set` | `{collection?, card?, identity?}` | the same |
//! | `vault.save` | `{id?, collection, kind, title, username?, origins?, fields?, secrets?}` | summary |
//! | `vault.delete` | `{id}` | `{deleted}` |
//! | `vault.generate` | `{length?, lower?, upper?, digits?, symbols?}` | `{value}` |
//! | `vault.conflicts` | | `{conflicts: [{id, collection, heads: [head]}]}` |
//! | `vault.resolve` | `{id, revision}` | `{resolved, item}` (`item` is a summary, or null when the merge is a delete) |
//!
//! `head` is `{revision, parents, epoch, updated_at, tombstone, summary}`: `revision` is the vault's revision id,
//! `summary` is the non-secret view (null for a tombstone). An item with more than one head is a conflict; it stays
//! readable through its newest live head, `vault.save` and `vault.delete` refuse it (`invalid`) and only
//! `vault.resolve` merges it: `revision` names the head whose content wins, and the merge revision has every head
//! as a parent. A deleted item answers `unknown` to `vault.get`, `vault.reveal` and `vault.save`. Neither method is
//! a CLI or agent method, and both treat the reserved agent collection like the other item methods do.
//!
//! Browser extension ([`EXTENSION_METHODS`]). The extension's host (`rightkit-vault-native-host`) is a
//! [`Channel::Extension`] caller. It may call `vault.status`, `vault.matches`, `vault.reveal` and `vault.capture` and
//! nothing else; the engine refuses every other method on that channel whatever the transport allowed. On that channel
//! `vault.reveal` answers only for the `password` of a login the page `url` matches exactly, never for an arbitrary
//! item or field. `vault.capture` writes nothing to the vault: it keeps the login in a bounded queue in memory
//! ([`MAX_CAPTURES`] entries, dropped on lock and shutdown) that only the window empties with `vault.capture.take`, and
//! the owner confirms in the app before the window saves anything. A proposed update names an item that matches the
//! page exactly.
//!
//! Device unlock (feature `protected-unlock`; without it the three device methods answer `device_unsupported`).
//! `device_unlock.state` is `unsupported`, `available`, `enrolled`, `invalidated` or `unavailable`; `less_protected` is
//! true where the OS key is derived from a signature (Windows). The device methods refuse with `device_unsupported`,
//! `device_no_verification`, `device_not_enabled`, `device_cancelled`, `device_denied`, `device_invalidated` (use
//! `vault.unlock`; the stale record is already removed), `device_unavailable`, `device_busy` or `device_error`. They
//! are not CLI methods: the CLI never unlocks. The OS prompt is shown with no vault lock held, so `vault.lock` and the
//! session events are never queued behind a person; a lock that happens during the prompt wins.
//!
//! Agent access. The `vault.agent.*` methods ([`AGENT_METHODS`] for the agent endpoint, [`AGENT_WINDOW_METHODS`]
//! for the window) are answered by an [`AgentHook`] installed with [`VaultCommands::with_agent`]; this crate
//! knows no connector. Without a hook every `vault.agent.*` method answers `agent_unavailable`. The hook sees
//! which [`Channel`] a call arrived on, chosen by the host from the connection's `hello` label and never from a
//! parameter. The reserved collection [`AGENT_COLLECTION`] holds the hook's sealed state; the window methods
//! below neither list, show, edit nor delete it.

mod attachments;
mod records;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(feature = "protected-unlock")]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub use attachments::attachment_dir;
pub use rightkit_job_queue::{CommandSet, JobError, JobResult, Sink};
use serde_json::{json, Map, Value};
use zeroize::Zeroizing;

use crate::events::{Event, EventKind, Pending};
use crate::{
    Collection, Error, HeadInfo, ItemDraft, ItemKind, ItemSummary, KdfParams, Origin,
    PasswordOptions, SecretKey, SecretString, Vault,
};

/// Where the host keeps the device Secret Key between runs. Errors are plain text safe to show; they never carry the key.
pub trait SecretKeyStore: Send + Sync {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String>;
    fn save(&self, key: &[u8]) -> Result<(), String>;

    /// The OS credential namespace that holds this device's unlock key (feature `protected-unlock`). `None`, the
    /// default, means this host keeps no device unlock key: the device methods answer `device_unsupported`.
    #[cfg(feature = "protected-unlock")]
    fn device_namespace(&self) -> Option<rightkit_credentials::Namespace> {
        None
    }
}

/// [`SecretKeyStore`] over the OS credential store: one account in the app's namespace.
#[cfg(feature = "os-keystore")]
pub struct OsKeyStore {
    store: rightkit_credentials::Store,
    account: String,
}

#[cfg(feature = "os-keystore")]
impl OsKeyStore {
    pub fn new(store: rightkit_credentials::Store, account: impl Into<String>) -> OsKeyStore {
        OsKeyStore {
            store,
            account: account.into(),
        }
    }
}

#[cfg(feature = "os-keystore")]
impl SecretKeyStore for OsKeyStore {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        match self.store.get(&self.account) {
            Ok(found) => Ok(found.map(|secret| Zeroizing::new(secret.expose_bytes().to_vec()))),
            Err(e) => Err(e.to_string()),
        }
    }

    fn save(&self, key: &[u8]) -> Result<(), String> {
        self.store
            .set(
                &self.account,
                &rightkit_credentials::Secret::from_bytes(key.to_vec()),
            )
            .map_err(|e| e.to_string())
    }

    #[cfg(feature = "protected-unlock")]
    fn device_namespace(&self) -> Option<rightkit_credentials::Namespace> {
        Some(self.store.namespace().clone())
    }
}

pub const METHODS: &[&str] = &[
    "vault.status",
    "vault.create",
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
    "vault.capture",
    "vault.capture.take",
    "vault.save",
    "vault.edit",
    "vault.versions",
    "vault.version.reveal",
    "vault.version.restore",
    "vault.versions.clear",
    "vault.trash",
    "vault.trash.list",
    "vault.trash.restore",
    "vault.trash.purge",
    "vault.attachments",
    "vault.attachment.add",
    "vault.attachment.save",
    "vault.attachment.remove",
    "vault.templates",
    "vault.search",
    "vault.hotp",
    "vault.recovery_code.status",
    "vault.recovery_code.take",
    "vault.recovery_code.replace",
    "vault.generated.keep",
    "vault.generated.list",
    "vault.generated.reveal",
    "vault.generated.forget",
    "vault.generated.clear",
    "vault.events",
    "vault.defaults.get",
    "vault.defaults.set",
    "vault.validate",
    "vault.generate.passphrase",
    "vault.generate.username",
    "vault.delete",
    "vault.generate",
    "vault.conflicts",
    "vault.resolve",
    "vault.agent.hello",
    "vault.agent.services",
    "vault.agent.call",
    "vault.agent.request",
    "vault.agent.request.status",
    "vault.agent.request.cancel",
    "vault.agent.receipt",
    "vault.agent.browser_login",
    "vault.agent.ssh_sign",
    "vault.agent.approvals",
    "vault.agent.decide",
    "vault.agent.principals",
    "vault.agent.pair",
    "vault.agent.revoke",
    "vault.agent.receipts",
    "vault.agent.grants",
    "vault.agent.halt",
    "vault.agent.resume",
];

/// What the browser extension's host may call, on the channel [`Channel::Extension`] and nowhere else.
///
/// * `vault.status`: whether a vault exists and is unlocked.
/// * `vault.matches`: summaries of the items saved for one page origin.
/// * `vault.reveal`: the `password` of one login the page `url` matches exactly. Any other field, or an item the page
///   does not match, is refused.
/// * `vault.capture`: queue a captured login for the owner to confirm in the app. Writes nothing to the vault.
///
/// No list, get, save, delete, unlock, lock, generate, device, sync, `vault.agent.*` or `vault.capture.take`.
pub const EXTENSION_METHODS: &[&str] = &[
    "vault.status",
    "vault.matches",
    "vault.reveal",
    "vault.totp",
    "vault.capture",
];

/// The methods of [`EXTENSION_METHODS`] that no other label may call, not even the window: they feed the capture queue.
pub const EXTENSION_ONLY_METHODS: &[&str] = &["vault.capture"];

/// The most captured logins the queue keeps. At the cap the oldest is dropped.
pub const MAX_CAPTURES: usize = 16;

const MAX_CAPTURE_TEXT_CHARS: usize = 300;
const MAX_CAPTURE_PASSWORD_BYTES: usize = 1024;

/// What the agent endpoint may call (`04_Agent_Access.md` section 8). None returns a secret or approves anything.
pub const AGENT_METHODS: &[&str] = &[
    "vault.agent.hello",
    "vault.agent.services",
    "vault.agent.call",
    "vault.agent.request",
    "vault.agent.request.status",
    "vault.agent.request.cancel",
    "vault.agent.receipt",
    "vault.agent.browser_login",
    "vault.agent.ssh_sign",
];

/// Window only: they decide, pair, revoke, list grants, and stop or allow all agent use. Never on the agent endpoint, never on the CLI.
pub const AGENT_WINDOW_METHODS: &[&str] = &[
    "vault.agent.approvals",
    "vault.agent.decide",
    "vault.agent.principals",
    "vault.agent.pair",
    "vault.agent.revoke",
    "vault.agent.receipts",
    "vault.agent.grants",
    "vault.agent.halt",
    "vault.agent.resume",
];

/// The reserved collection that holds the agent module's sealed state items.
pub const AGENT_COLLECTION: &str = "RightPass Agent Access (managed)";

/// The connection id of the window's own stdio channel. No daemon connection has it.
pub const WINDOW_STDIO_CONN: u64 = u64::MAX;

/// Which endpoint a call arrived on. The host picks it from the connection's `hello` label, never from a
/// parameter. `Other` (the CLI) may call no `vault.agent.*` method, and `Extension` only [`EXTENSION_METHODS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Window,
    Agent,
    /// The browser extension's host, chosen from the `hello` label set with `BrokerConfig::extension_app`. It may call
    /// [`EXTENSION_METHODS`] only.
    Extension,
    Other,
}

/// What the OS verified about the peer. The host implements it over its transport.
pub trait PeerCheck {
    /// Is the process on the other end of this connection the program at `executable`, run by `user`
    /// (a SID or uid, as text) when one is given? Fails closed.
    fn is(&self, executable: &str, user: Option<&str>) -> bool;
}

/// A caller with no OS peer (the window's stdio channel). Every check fails.
pub struct NoPeer;

impl PeerCheck for NoPeer {
    fn is(&self, _executable: &str, _user: Option<&str>) -> bool {
        false
    }
}

pub struct Caller<'a> {
    pub channel: Channel,
    pub conn: u64,
    pub peer: &'a dyn PeerCheck,
}

impl Caller<'static> {
    pub fn window_stdio() -> Caller<'static> {
        Caller {
            channel: Channel::Window,
            conn: WINDOW_STDIO_CONN,
            peer: &NoPeer,
        }
    }
}

/// Scoped access to the vault for an extension. Each `with` takes the vault lock for the closure only, so an
/// extension can hold no lock while it waits on the network.
pub struct VaultAccess<'a> {
    path: &'a Path,
    vault: &'a Mutex<Option<Vault>>,
}

impl VaultAccess<'_> {
    pub fn with<R>(&self, f: impl FnOnce(&mut Vault) -> JobResult<R>) -> JobResult<R> {
        let mut slot = self
            .vault
            .lock()
            .map_err(|_| refuse("engine", "vault state is poisoned"))?;
        if slot.is_none() && self.path.exists() {
            *slot = Some(Vault::open(self.path).map_err(vault_error)?);
        }
        let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
        f(vault)
    }
}

/// The same vault, owned (`'static`), for an extension that must reach it outside a hook call: the SSH signer
/// runs on the host's endpoint threads, where no `VaultAccess` is in scope. It is as powerful as `VaultAccess`
/// (it can `reveal` anything), so the command set gives it to the installed hook only, in `AgentHook::attach_vault`,
/// and the hook never hands it on. `access()` takes no lock; every `with` takes the vault lock for its closure.
#[derive(Clone)]
pub struct VaultHandle {
    path: PathBuf,
    vault: Arc<Mutex<Option<Vault>>>,
}

impl VaultHandle {
    pub fn access(&self) -> VaultAccess<'_> {
        VaultAccess {
            path: &self.path,
            vault: &self.vault,
        }
    }
}

/// The agent module (`rightkit-vault-agent`). Lock order: the vault lock first, then the hook's own state lock.
/// `on_lock` is called with the vault lock held, so the hook must take no vault lock inside it.
pub trait AgentHook: Send + Sync {
    fn call(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
        vault: &VaultAccess<'_>,
    ) -> JobResult<Value>;
    /// The vault locked (lock, idle, session event, shutdown): drop decrypted state and bindings.
    fn on_lock(&self) {}
    /// A connection closed: drop whatever was bound to it.
    fn connection_closed(&self, _conn: u64) {}
    /// Called once, by `VaultCommands::with_agent`, with the vault this command set serves. Take no lock here.
    fn attach_vault(&self, _handle: VaultHandle) {}
}

/// One captured login waiting for the owner. The password is zeroed when it is dropped.
struct Capture {
    id: u64,
    origin: String,
    username: String,
    password: Zeroizing<String>,
    title: String,
    item_id: Option<String>,
    at: u64,
}

#[derive(Default)]
struct CaptureQueue {
    next: u64,
    list: Vec<Capture>,
}

pub struct VaultCommands {
    path: PathBuf,
    kdf: KdfParams,
    keys: Box<dyn SecretKeyStore>,
    vault: Arc<Mutex<Option<Vault>>>,
    agent: Option<Arc<dyn AgentHook>>,
    /// Taken only while the vault lock is held, never the other way round.
    captures: Mutex<CaptureQueue>,
    events: Pending,
    #[cfg(feature = "protected-unlock")]
    device_namespace: Option<rightkit_credentials::Namespace>,
    /// One device step (enrol, unlock, unenrol) at a time. Never held with `vault` taken first.
    #[cfg(feature = "protected-unlock")]
    device_gate: Mutex<()>,
    /// Counts locks. A device unlock that was waiting on the person when a lock happened must not open the vault
    /// afterwards: the lock (session lock, sleep, idle) is the later and stronger decision.
    #[cfg(feature = "protected-unlock")]
    lock_epoch: AtomicU64,
}

impl VaultCommands {
    /// `path` is the vault file. New vaults use `kdf`.
    pub fn new(
        path: impl Into<PathBuf>,
        kdf: KdfParams,
        keys: Box<dyn SecretKeyStore>,
    ) -> VaultCommands {
        VaultCommands {
            path: path.into(),
            kdf,
            #[cfg(feature = "protected-unlock")]
            device_namespace: keys.device_namespace(),
            keys,
            vault: Arc::new(Mutex::new(None)),
            agent: None,
            captures: Mutex::new(CaptureQueue::default()),
            events: Pending::new(),
            #[cfg(feature = "protected-unlock")]
            device_gate: Mutex::new(()),
            #[cfg(feature = "protected-unlock")]
            lock_epoch: AtomicU64::new(0),
        }
    }

    /// Install the agent module. Without it every `vault.agent.*` method answers `agent_unavailable`. The hook is
    /// given the vault handle here, so it can use the vault from its own threads (SSH signing).
    pub fn with_agent(mut self, hook: Arc<dyn AgentHook>) -> VaultCommands {
        hook.attach_vault(VaultHandle {
            path: self.path.clone(),
            vault: Arc::clone(&self.vault),
        });
        self.agent = Some(hook);
        self
    }

    #[cfg(feature = "broker")]
    pub(crate) fn agent_connection_closed(&self, conn: u64) {
        if let Some(hook) = &self.agent {
            hook.connection_closed(conn);
        }
    }
}

fn refuse(code: &str, message: impl Into<String>) -> JobError {
    JobError::new(code, message)
}

fn vault_error(e: Error) -> JobError {
    let code = match &e {
        Error::Invalid { .. } => "invalid",
        Error::UnlockFailed => "unlock_failed",
        Error::Locked => "locked",
        Error::AlreadyExists => "already_exists",
        Error::NotFound => "no_vault",
        Error::Format(_) => "vault_format",
        Error::Authentication => "vault_authentication",
        Error::Unknown(_) => "unknown",
        Error::Conflict => "conflict",
        Error::Random => "random",
        Error::Io(_) => "vault_io",
    };
    refuse(code, e.to_string())
}

fn text<'a>(params: &'a Value, name: &'static str) -> JobResult<&'a str> {
    params
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| refuse("invalid", format!("missing text parameter `{name}`")))
}

fn text_map(params: &Value, name: &'static str) -> JobResult<BTreeMap<String, String>> {
    match params.get(name) {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(k, v)| {
                v.as_str()
                    .map(|v| (k.clone(), v.to_string()))
                    .ok_or_else(|| refuse("invalid", format!("`{name}` values must be text")))
            })
            .collect(),
        Some(_) => Err(refuse("invalid", format!("`{name}` must be an object"))),
    }
}

fn kind_name(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Login => "login",
        ItemKind::Passkey => "passkey",
        ItemKind::ApiCredential => "api_credential",
        ItemKind::SshKey => "ssh_key",
        ItemKind::Card => "card",
        ItemKind::Note => "note",
        ItemKind::Identity => "identity",
        ItemKind::Password => "password",
        ItemKind::Record => "record",
    }
}

fn parse_kind(name: &str) -> JobResult<ItemKind> {
    [
        ItemKind::Login,
        ItemKind::Passkey,
        ItemKind::ApiCredential,
        ItemKind::SshKey,
        ItemKind::Card,
        ItemKind::Note,
        ItemKind::Identity,
        ItemKind::Password,
        ItemKind::Record,
    ]
    .into_iter()
    .find(|k| kind_name(*k) == name)
    .ok_or_else(|| refuse("invalid", "unknown item kind"))
}

fn summary_json(item: &ItemSummary) -> Value {
    json!({
        "id": item.id,
        "collection": item.collection,
        "kind": kind_name(item.kind),
        "title": item.title,
        "username": item.username,
        "origins": item.origins,
        "fields": item.fields,
        "secret_fields": item.secret_fields,
        "revision": item.revision,
        "updated_at": item.updated_at,
        "meta": item.meta,
    })
}

fn collection_json(c: &Collection) -> Value {
    json!({ "id": c.id, "name": c.name, "items": c.items })
}

fn head_json(head: &HeadInfo) -> Value {
    json!({
        "revision": head.revision,
        "parents": head.parents,
        "epoch": head.epoch,
        "updated_at": head.updated_at,
        "tombstone": head.tombstone,
        "summary": head.summary.as_ref().map(summary_json),
    })
}

/// The id of the reserved agent collection, if the vault has one. A locked vault answers `locked`.
fn agent_collection_id(vault: &Vault) -> JobResult<Option<String>> {
    Ok(vault
        .collection_names()
        .map_err(vault_error)?
        .into_iter()
        .find(|(_, name)| name == AGENT_COLLECTION)
        .map(|(id, _)| id))
}

/// Whether item `id` is in the reserved collection. An item that cannot be read (absent, locked) is not: the
/// operation asked for then answers its own error.
fn in_agent_collection(vault: &Vault, id: &str) -> JobResult<bool> {
    match vault.get(id) {
        Ok(item) => Ok(agent_collection_id(vault)?.as_deref() == Some(item.collection.as_str())),
        Err(_) => Ok(false),
    }
}

fn reserved_item() -> JobError {
    refuse("reserved", "that item is managed by agent access")
}

fn reserved_collection() -> JobError {
    refuse(
        "reserved",
        "that collection name is managed by agent access",
    )
}

fn forbidden(message: &str) -> JobError {
    refuse("forbidden", message)
}

/// The extension's reveal: the `password` of a login the page `url` matches exactly, and nothing else.
fn check_extension_reveal(vault: &Vault, id: &str, field: &str, params: &Value) -> JobResult<()> {
    if field != "password" {
        return Err(forbidden("the extension may reveal only a password"));
    }
    let offered = vault
        .matches_for(text(params, "url")?)
        .map_err(vault_error)?;
    if offered
        .iter()
        .any(|i| i.id == id && matches!(i.kind, ItemKind::Login))
    {
        Ok(())
    } else {
        Err(refuse("no_match", "no login for that page has that id"))
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl VaultCommands {
    /// Drop every captured login. A poisoned queue is cleared too: failing closed.
    fn clear_captures(&self) {
        let mut queue = self
            .captures
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        queue.list.clear();
    }

    /// Queue one captured login. It needs an unlocked vault, and an update names an item the page matches exactly.
    fn queue_capture(&self, vault: &Vault, params: &Value) -> JobResult<Value> {
        let origin = Origin::parse(text(params, "origin")?)
            .map_err(vault_error)?
            .to_string();
        let username = text(params, "username")?;
        let title = text(params, "title")?;
        let password = Zeroizing::new(text(params, "password")?.to_string());
        let clean = |value: &str| {
            value.chars().count() <= MAX_CAPTURE_TEXT_CHARS && !value.chars().any(char::is_control)
        };
        if !clean(username)
            || !clean(title)
            || title.trim().is_empty()
            || password.is_empty()
            || password.len() > MAX_CAPTURE_PASSWORD_BYTES
            || password.contains('\0')
        {
            return Err(refuse("invalid", "the captured login is not valid"));
        }
        let item_id = match params.get("item_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(id)) => Some(id.clone()),
            Some(_) => return Err(refuse("invalid", "`item_id` must be text")),
        };
        let hidden = agent_collection_id(vault)?;
        let offered = vault.matches_for(&origin).map_err(vault_error)?;
        if let Some(id) = &item_id {
            let known = offered
                .iter()
                .any(|i| i.id == *id && hidden.as_deref() != Some(i.collection.as_str()));
            if !known {
                return Err(refuse("no_match", "no login for that page has that id"));
            }
        }
        let mut queue = self
            .captures
            .lock()
            .map_err(|_| refuse("engine", "capture queue is poisoned"))?;
        if queue.list.len() >= MAX_CAPTURES {
            queue.list.remove(0);
        }
        queue.next += 1;
        let id = queue.next;
        queue.list.push(Capture {
            id,
            origin,
            username: username.to_string(),
            password,
            title: title.to_string(),
            item_id,
            at: now(),
        });
        Ok(json!({ "queued": true }))
    }

    /// Hand the window every captured login and empty the queue.
    fn take_captures(&self) -> JobResult<Value> {
        let mut queue = self
            .captures
            .lock()
            .map_err(|_| refuse("engine", "capture queue is poisoned"))?;
        let taken: Vec<Value> = queue
            .list
            .drain(..)
            .map(|c| {
                json!({
                    "id": c.id,
                    "origin": c.origin,
                    "username": c.username,
                    "password": c.password.as_str(),
                    "title": c.title,
                    "item_id": c.item_id,
                    "at": c.at,
                })
            })
            .collect();
        Ok(json!({ "captures": taken }))
    }

    fn stored_key(&self) -> JobResult<Option<SecretKey>> {
        match self.keys.load().map_err(|e| refuse("key_store", e))? {
            Some(bytes) => SecretKey::from_bytes(&bytes).map(Some).map_err(vault_error),
            None => Ok(None),
        }
    }

    fn status(&self, slot: &Option<Vault>) -> JobResult<Value> {
        let has_secret_key = self
            .keys
            .load()
            .map_err(|e| refuse("key_store", e))?
            .is_some();
        let mut out = Map::new();
        out.insert(
            "exists".into(),
            Value::Bool(slot.is_some() || self.path.exists()),
        );
        out.insert(
            "unlocked".into(),
            Value::Bool(slot.as_ref().is_some_and(Vault::is_unlocked)),
        );
        out.insert("has_secret_key".into(), Value::Bool(has_secret_key));
        out.insert("device_unlock".into(), self.device_status(slot));
        if let Some(vault) = slot {
            out.insert("account".into(), Value::String(vault.account().to_string()));
        }
        Ok(Value::Object(out))
    }

    pub(crate) fn dispatch(&self, method: &str, params: &Value) -> JobResult<Value> {
        self.dispatch_as(&Caller::window_stdio(), method, params)
    }

    pub(crate) fn dispatch_as(
        &self,
        caller: &Caller<'_>,
        method: &str,
        params: &Value,
    ) -> JobResult<Value> {
        let result = self.run_as(caller, method, params);
        self.observe(method, &result);
        result
    }

    /// Keeps an owner event for a command that changes who can open the vault, or whether it is open. An event that
    /// cannot be written yet waits; it never changes the command's answer.
    fn observe(&self, method: &str, result: &JobResult<Value>) {
        let ok = result.is_ok();
        let kind = match method {
            "vault.unlock" | "vault.unlock_device" if ok => EventKind::Unlocked,
            "vault.unlock" | "vault.unlock_device" => EventKind::UnlockFailed,
            "vault.lock" if ok => EventKind::Locked,
            "vault.lock" => EventKind::LockFailed,
            "vault.change_password" => EventKind::PasswordChanged,
            "vault.trash.purge" => EventKind::TrashPurged,
            _ => return,
        };
        self.record_event(kind, ok, None);
    }

    /// Adds an owner event from the host: a device, recovery, sign-in, import or export. While the vault is locked it
    /// waits in memory.
    pub fn record_event(&self, kind: EventKind, ok: bool, count: Option<u32>) {
        self.events.record(Event {
            kind,
            at: now(),
            ok,
            count,
        });
        if let Ok(mut slot) = self.vault.lock() {
            if let Some(vault) = slot.as_mut().filter(|vault| vault.is_unlocked()) {
                // A failed write leaves the events waiting for the next one.
                self.events.flush(vault, now()).ok();
            }
        }
    }

    fn run_as(&self, caller: &Caller<'_>, method: &str, params: &Value) -> JobResult<Value> {
        // The channel's own list, checked again here whatever the transport allowed.
        if caller.channel == Channel::Extension && !EXTENSION_METHODS.contains(&method) {
            return Err(forbidden("the extension may not call that method"));
        }
        if EXTENSION_ONLY_METHODS.contains(&method) && caller.channel != Channel::Extension {
            return Err(forbidden("only the browser extension may call that method"));
        }
        if method == "vault.capture.take" && caller.channel != Channel::Window {
            return Err(forbidden("only the window may take captured logins"));
        }
        // Before the vault lock is taken: the hook takes it in short pieces and holds none while it waits
        // on the network.
        if method.starts_with("vault.agent.") {
            return match &self.agent {
                Some(hook) => hook.call(
                    caller,
                    method,
                    params,
                    &VaultAccess {
                        path: &self.path,
                        vault: &self.vault,
                    },
                ),
                None => Err(refuse(
                    "agent_unavailable",
                    "this build has no agent access",
                )),
            };
        }
        // The device methods wait on the OS and the person, so they run with no vault lock held.
        if matches!(
            method,
            "vault.unlock_device" | "vault.enroll_device" | "vault.unenroll_device"
        ) {
            return self.device_call(method);
        }
        let mut slot = self
            .vault
            .lock()
            .map_err(|_| refuse("engine", "vault state is poisoned"))?;
        if slot.is_none() && self.path.exists() {
            *slot = Some(Vault::open(&self.path).map_err(vault_error)?);
        }
        match method {
            "vault.status" => self.status(&slot),
            "vault.create" => {
                let first = params
                    .get("collection")
                    .and_then(Value::as_str)
                    .unwrap_or("Personal");
                if first.trim() == AGENT_COLLECTION {
                    return Err(reserved_collection());
                }
                let (vault, kit) =
                    Vault::create(&self.path, text(params, "password")?, first, self.kdf)
                        .map_err(vault_error)?;
                if let Err(e) = self.keys.save(kit.secret_key.expose_bytes()) {
                    // A vault whose Secret Key was never kept could not be opened again: take the file back.
                    drop(vault);
                    let _ = std::fs::remove_file(&self.path);
                    return Err(refuse("key_store", e));
                }
                let account = kit.account.clone();
                let kit_text = kit.secret_key.to_kit_string();
                *slot = Some(vault);
                Ok(json!({ "account": account, "secret_key": kit_text.as_str() }))
            }
            "vault.unlock" => {
                let typed = match params.get("secret_key").and_then(Value::as_str) {
                    Some(kit) => Some(SecretKey::parse(kit).map_err(vault_error)?),
                    None => None,
                };
                let key = match typed {
                    Some(key) => key,
                    None => self.stored_key()?.ok_or_else(|| {
                        refuse(
                            "secret_key_needed",
                            "this device has no Secret Key yet; enter it from the Emergency Kit",
                        )
                    })?,
                };
                let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
                vault
                    .unlock(text(params, "password")?, &key)
                    .map_err(vault_error)?;
                if params.get("secret_key").is_some() {
                    self.keys
                        .save(key.expose_bytes())
                        .map_err(|e| refuse("key_store", e))?;
                }
                self.status(&slot)
            }
            "vault.lock" => {
                // Under the vault lock, so a device unlock that finishes later sees that a lock happened.
                #[cfg(feature = "protected-unlock")]
                self.lock_epoch.fetch_add(1, Ordering::SeqCst);
                if let Some(vault) = slot.as_mut() {
                    vault.lock();
                }
                self.clear_captures();
                if let Some(hook) = &self.agent {
                    hook.on_lock();
                }
                self.status(&slot)
            }
            "vault.generate" => {
                let defaults = PasswordOptions::default();
                let flag = |name: &str, default: bool| {
                    params.get(name).and_then(Value::as_bool).unwrap_or(default)
                };
                let options = PasswordOptions {
                    length: params
                        .get("length")
                        .and_then(Value::as_u64)
                        .map_or(defaults.length, |n| n as usize),
                    lower: flag("lower", defaults.lower),
                    upper: flag("upper", defaults.upper),
                    digits: flag("digits", defaults.digits),
                    symbols: flag("symbols", defaults.symbols),
                    exclude: records::optional_text(params, "exclude")?.unwrap_or_default(),
                    min_lower: records::small(params, "min_lower")?,
                    min_upper: records::small(params, "min_upper")?,
                    min_digits: records::small(params, "min_digits")?,
                    min_symbols: records::small(params, "min_symbols")?,
                    allowed_symbols: records::optional_text(params, "allowed_symbols")?,
                    avoid_ambiguous: flag("avoid_ambiguous", defaults.avoid_ambiguous),
                };
                let bits = crate::entropy_bits(&options);
                let password = crate::generate_password(options).map_err(vault_error)?;
                Ok(json!({ "value": password.expose(), "entropy_bits": bits }))
            }
            "vault.generate.passphrase" => records::passphrase(params),
            "vault.generate.username" => records::username(params),
            "vault.change_password" => {
                let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
                let key = self
                    .stored_key()?
                    .ok_or_else(|| refuse("secret_key_needed", "this device has no Secret Key"))?;
                vault
                    .change_password(text(params, "new_password")?, &key)
                    .map_err(vault_error)?;
                self.status(&slot)
            }
            _ => {
                let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
                let held = attachments::held(vault, method, params);
                let answer = self.on_vault(caller, vault, method, params);
                if answer.is_ok() {
                    attachments::release(vault, &self.path, &held);
                }
                answer
            }
        }
    }

    /// The commands on an existing vault, run with its lock held.
    fn on_vault(
        &self,
        caller: &Caller<'_>,
        vault: &mut Vault,
        method: &str,
        params: &Value,
    ) -> JobResult<Value> {
        match method {
            "vault.collections" => Ok(
                json!({ "collections": vault.collections().map_err(vault_error)?.iter().filter(|c| c.name != AGENT_COLLECTION).map(collection_json).collect::<Vec<_>>() }),
            ),
            "vault.collection.add" => {
                // `add_collection` trims the name, so the reserved name is compared trimmed.
                let name = text(params, "name")?;
                if name.trim() == AGENT_COLLECTION {
                    return Err(reserved_collection());
                }
                Ok(collection_json(
                    &vault.add_collection(name).map_err(vault_error)?,
                ))
            }
            "vault.list" => {
                let hidden = agent_collection_id(vault)?;
                Ok(
                    json!({ "items": vault.list().map_err(vault_error)?.iter().filter(|i| hidden.as_deref() != Some(i.collection.as_str())).map(summary_json).collect::<Vec<_>>() }),
                )
            }
            "vault.get" => {
                let item = vault.get(text(params, "id")?).map_err(vault_error)?;
                if agent_collection_id(vault)?.as_deref() == Some(item.collection.as_str()) {
                    return Err(reserved_item());
                }
                Ok(summary_json(&item))
            }
            "vault.matches" => {
                let hidden = agent_collection_id(vault)?;
                Ok(
                    json!({ "items": vault.matches_for(text(params, "url")?).map_err(vault_error)?.iter().filter(|i| hidden.as_deref() != Some(i.collection.as_str())).map(summary_json).collect::<Vec<_>>() }),
                )
            }
            "vault.reveal" => {
                if in_agent_collection(vault, text(params, "id")?)? {
                    return Err(reserved_item());
                }
                if caller.channel == Channel::Extension {
                    check_extension_reveal(
                        vault,
                        text(params, "id")?,
                        text(params, "field")?,
                        params,
                    )?;
                }
                let secret = vault
                    .reveal(text(params, "id")?, text(params, "field")?)
                    .map_err(vault_error)?;
                Ok(json!({ "value": secret.expose() }))
            }
            "vault.totp" => {
                let id = text(params, "id")?;
                if in_agent_collection(vault, id)? {
                    return Err(reserved_item());
                }
                if caller.channel == Channel::Extension {
                    let url = text(params, "url")?;
                    let matched = vault
                        .matches_for(url)
                        .map_err(vault_error)?
                        .into_iter()
                        .any(|item| item.id == id && item.kind == ItemKind::Login);
                    if !matched {
                        return Err(refuse(
                            "origin_mismatch",
                            "the item does not match this page origin",
                        ));
                    }
                }
                let totp = vault.totp(id, now()).map_err(vault_error)?;
                Ok(json!({
                    "code": totp.code,
                    "valid_for_seconds": totp.valid_for_seconds,
                    "period": totp.period,
                }))
            }
            "vault.capture" => self.queue_capture(vault, params),
            "vault.capture.take" => self.take_captures(),
            "vault.save" => {
                let origins = match params.get("origins") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(list)) => list
                        .iter()
                        .map(|o| {
                            o.as_str()
                                .map(str::to_string)
                                .ok_or_else(|| refuse("invalid", "`origins` must be text"))
                        })
                        .collect::<JobResult<_>>()?,
                    Some(_) => return Err(refuse("invalid", "`origins` must be a list")),
                };
                // Neither a save into the reserved collection nor a save over one of its items (which
                // would move it) is allowed.
                let target = text(params, "collection")?;
                if agent_collection_id(vault)?.as_deref() == Some(target) {
                    return Err(reserved_item());
                }
                let existing_id = params.get("id").and_then(Value::as_str);
                if let Some(existing) = existing_id {
                    if in_agent_collection(vault, existing)? {
                        return Err(reserved_item());
                    }
                }
                // An edit made against an older revision is refused.
                if params.get("expected_revision").is_some() {
                    let expected = records::expected_revision(params)?;
                    let id = existing_id
                        .ok_or_else(|| refuse("invalid", "`expected_revision` requires `id`"))?;
                    if vault.get(id).map_err(vault_error)?.revision != expected {
                        return Err(vault_error(Error::Conflict));
                    }
                }
                let mut secrets: BTreeMap<String, SecretString> = text_map(params, "secrets")?
                    .into_iter()
                    .map(|(k, v)| (k, SecretString::new(v)))
                    .collect();
                // Engine-side secret carry-over (RP-C06): keep untouched secrets without round-tripping
                // plaintext through the renderer.
                if let Some(keep) = params.get("keep_secrets") {
                    let list = keep
                        .as_array()
                        .ok_or_else(|| refuse("invalid", "`keep_secrets` must be a list"))?;
                    let id = existing_id
                        .ok_or_else(|| refuse("invalid", "`keep_secrets` requires `id`"))?;
                    for entry in list {
                        let name = entry.as_str().ok_or_else(|| {
                            refuse("invalid", "`keep_secrets` values must be text")
                        })?;
                        if secrets.contains_key(name) {
                            continue;
                        }
                        let carried = vault.reveal(id, name).map_err(vault_error)?;
                        secrets.insert(name.to_string(), carried);
                    }
                }
                let draft = ItemDraft {
                    id: existing_id.map(str::to_string),
                    collection: target.to_string(),
                    kind: parse_kind(text(params, "kind")?)?,
                    title: text(params, "title")?.to_string(),
                    username: params
                        .get("username")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    origins,
                    fields: text_map(params, "fields")?,
                    secrets,
                    meta: records::parse_meta(params)?,
                    keep_history: true,
                };
                Ok(summary_json(
                    &vault.save(draft, now()).map_err(vault_error)?,
                ))
            }
            "vault.delete" => {
                if in_agent_collection(vault, text(params, "id")?)? {
                    return Err(reserved_item());
                }
                vault.delete(text(params, "id")?).map_err(vault_error)?;
                Ok(json!({ "deleted": true }))
            }
            "vault.conflicts" => {
                let hidden = agent_collection_id(vault)?;
                let conflicts = vault.conflicts().map_err(vault_error)?;
                Ok(json!({
                    "conflicts": conflicts
                        .iter()
                        .filter(|c| hidden.as_deref() != Some(c.collection.as_str()))
                        .map(|c| json!({
                            "id": c.item,
                            "collection": c.collection,
                            "heads": c.heads.iter().map(head_json).collect::<Vec<_>>(),
                        }))
                        .collect::<Vec<_>>()
                }))
            }
            "vault.resolve" => {
                let id = text(params, "id")?;
                let revision = text(params, "revision")?;
                // Judged by the item's collection, which a tombstoned item keeps too.
                if let Ok(collection) = vault.collection_of(id) {
                    if agent_collection_id(vault)?.as_deref() == Some(collection.as_str()) {
                        return Err(reserved_item());
                    }
                }
                let merged = vault.resolve(id, revision, now()).map_err(vault_error)?;
                Ok(json!({
                    "resolved": true,
                    "item": merged.as_ref().map(summary_json),
                }))
            }
            _ if records::METHODS.contains(&method) => records::call(vault, method, params),
            _ if attachments::METHODS.contains(&method) => {
                attachments::call(vault, &self.path, method, params)
            }
            other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
        }
    }
}

#[cfg(not(feature = "protected-unlock"))]
impl VaultCommands {
    fn device_status(&self, _slot: &Option<Vault>) -> Value {
        json!({ "state": "unsupported", "mechanism": "none", "less_protected": false })
    }

    fn device_call(&self, _method: &str) -> JobResult<Value> {
        Err(refuse(
            "device_unsupported",
            "this build has no device unlock",
        ))
    }
}

#[cfg(feature = "protected-unlock")]
fn device_error(e: crate::device::DeviceError) -> JobError {
    use crate::device::DeviceError;
    let code = match e {
        DeviceError::Vault(inner) => return vault_error(inner),
        DeviceError::Unsupported => "device_unsupported",
        DeviceError::NoVerificationMethod => "device_no_verification",
        DeviceError::NotEnabled => "device_not_enabled",
        DeviceError::Cancelled => "device_cancelled",
        DeviceError::Denied => "device_denied",
        DeviceError::Invalidated => "device_invalidated",
        DeviceError::Unavailable => "device_unavailable",
        DeviceError::Record(_) | DeviceError::Os { .. } => "device_error",
    };
    refuse(code, e.to_string())
}

#[cfg(feature = "protected-unlock")]
impl VaultCommands {
    /// Run `f` on the vault slot, opening the file first if it is not open yet. Holds the vault lock only for `f`.
    fn with_slot<R>(&self, f: impl FnOnce(&mut Option<Vault>) -> JobResult<R>) -> JobResult<R> {
        let mut slot = self
            .vault
            .lock()
            .map_err(|_| refuse("engine", "vault state is poisoned"))?;
        if slot.is_none() && self.path.exists() {
            *slot = Some(Vault::open(&self.path).map_err(vault_error)?);
        }
        f(&mut slot)
    }

    fn device_for(&self, account: &str) -> JobResult<crate::device::DeviceUnlock> {
        let namespace = self
            .device_namespace
            .as_ref()
            .ok_or_else(|| refuse("device_unsupported", "this host keeps no device unlock key"))?;
        crate::device::DeviceUnlock::new(namespace, &self.path, account).map_err(device_error)
    }

    fn device_status(&self, slot: &Option<Vault>) -> Value {
        use crate::device::{DeviceState, LESS_PROTECTED, MECHANISM};
        let state = match (&self.device_namespace, slot) {
            (None, _) => DeviceState::Unsupported,
            (Some(_), None) => DeviceState::Unavailable,
            (Some(namespace), Some(vault)) => {
                match crate::device::DeviceUnlock::new(namespace, &self.path, vault.account()) {
                    Ok(device) => device.state(),
                    Err(_) => DeviceState::Unavailable,
                }
            }
        };
        let supported = state != DeviceState::Unsupported;
        json!({
            "state": state.as_str(),
            "mechanism": if supported { MECHANISM } else { "none" },
            "less_protected": supported && LESS_PROTECTED,
        })
    }

    fn device_call(&self, method: &str) -> JobResult<Value> {
        let _gate = self.device_gate.try_lock().map_err(|_| {
            refuse(
                "device_busy",
                "another device unlock step is waiting for verification",
            )
        })?;
        let account = self.with_slot(|slot| {
            slot.as_ref()
                .map(|v| v.account().to_string())
                .ok_or_else(|| vault_error(Error::NotFound))
        })?;
        let device = self.device_for(&account)?;
        match method {
            "vault.unenroll_device" => {
                device.unenroll().map_err(device_error)?;
            }
            "vault.enroll_device" => {
                // A copy of the root key, taken under the lock and used with none held. Locked vault: `locked`.
                let root = self.with_slot(|slot| {
                    slot.as_ref()
                        .ok_or_else(|| vault_error(Error::NotFound))?
                        .export_root()
                        .map_err(vault_error)
                })?;
                device.enroll_root(&root).map_err(device_error)?;
            }
            _ => {
                if self.with_slot(|slot| Ok(slot.as_ref().is_some_and(Vault::is_unlocked)))? {
                    return self.with_slot(|slot| self.status(slot));
                }
                let epoch = self.lock_epoch.load(Ordering::SeqCst);
                // The prompt: no vault lock is held.
                let root = device.release_root().map_err(device_error)?;
                self.with_slot(|slot| {
                    if self.lock_epoch.load(Ordering::SeqCst) != epoch {
                        return Err(refuse(
                            "device_cancelled",
                            "the vault was locked while waiting for verification",
                        ));
                    }
                    let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
                    device.open(vault, root).map_err(device_error)
                })?;
            }
        }
        self.with_slot(|slot| self.status(slot))
    }
}

impl CommandSet for VaultCommands {
    fn methods(&self) -> Vec<String> {
        METHODS.iter().map(|m| (*m).to_string()).collect()
    }

    fn call(&self, method: &str, params: &Value, dry_run: bool, _emit: &Sink) -> JobResult<Value> {
        if dry_run {
            return Ok(json!({ "dry_run": true, "method": method }));
        }
        self.dispatch(method, params)
    }

    fn shutdown(&self) {
        if let Ok(mut slot) = self.vault.lock() {
            #[cfg(feature = "protected-unlock")]
            self.lock_epoch.fetch_add(1, Ordering::SeqCst);
            self.clear_captures();
            if let Some(hook) = &self.agent {
                hook.on_lock();
            }
            *slot = None;
        }
    }
}

#[cfg(test)]
mod adversarial_tests {
    use super::*;
    use std::sync::Mutex;

    struct MemKeyStore(Mutex<Option<[u8; 32]>>);
    impl SecretKeyStore for MemKeyStore {
        fn load(&self) -> core::result::Result<Option<Zeroizing<Vec<u8>>>, String> {
            Ok((*self.0.lock().unwrap_or_else(|e| e.into_inner()))
                .map(|key| Zeroizing::new(key.to_vec())))
        }
        fn save(&self, key: &[u8]) -> core::result::Result<(), String> {
            let key: [u8; 32] = key
                .try_into()
                .map_err(|_| "key is not 32 bytes".to_string())?;
            *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(key);
            Ok(())
        }
    }

    fn temp_vault_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "rightkit-pv-{tag}-{}-{nanos}.rkpv",
            std::process::id()
        ))
    }

    fn setup_commands(tag: &str) -> (PathBuf, VaultCommands, String) {
        let path = temp_vault_path(tag);
        let cmds = VaultCommands::new(
            path.clone(),
            KdfParams {
                memory_kib: 19 * 1024,
                iterations: 2,
                lanes: 1,
            },
            Box::new(MemKeyStore(Mutex::new(None))),
        );
        let created = cmds.dispatch(
            "vault.create",
            &json!({ "password": "correct-horse-battery-staple" }),
        );
        assert!(created.is_ok());
        let cols = cmds.dispatch("vault.collections", &json!({})).ok();
        let col_id = cols
            .and_then(|v| {
                v.get("collections")?
                    .as_array()?
                    .first()?
                    .get("id")?
                    .as_str()
                    .map(str::to_string)
            })
            .unwrap_or_default();
        assert!(!col_id.is_empty());
        (path, cmds, col_id)
    }

    #[test]
    fn an_attached_file_is_kept_sealed_until_no_version_refers_to_it(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let (path, cmds, col) = setup_commands("attach");
        let run = |method: &str, params: Value| {
            cmds.dispatch(method, &params)
                .map_err(|e| format!("{method}: {e:?}"))
        };
        let folder = path.with_extension("owner");
        std::fs::create_dir_all(&folder)?;
        let (source, copy) = (folder.join("scan.pdf"), folder.join("copy.pdf"));
        std::fs::write(&source, b"made-up scan")?;
        let item = run(
            "vault.save",
            json!({ "collection": col, "kind": "login", "title": "Passport", "secrets": { "password": "made-up" } }),
        )?;
        let id = item["id"].clone();
        let added = run(
            "vault.attachment.add",
            json!({ "id": id, "expected_revision": item["revision"], "path": source }),
        )?;
        let file = added["attachment"]["id"].clone();
        let sealed = attachment_dir(&path).join(file.as_str().ok_or("id")?);
        assert!(!std::fs::read(&sealed)?.windows(7).any(|w| w == b"made-up"));

        let listed = run("vault.attachments", json!({ "id": id }))?;
        assert_eq!(listed["attachments"][0]["name"], "scan.pdf");
        assert_eq!(listed["attachments"][0]["stored"], true);
        let save = json!({ "id": id, "attachment": file, "path": copy });
        run("vault.attachment.save", save.clone())?;
        assert_eq!(std::fs::read(&copy)?, b"made-up scan");
        assert!(
            run("vault.attachment.save", save).is_err(),
            "no silent overwrite"
        );
        let relative = json!({ "id": id, "attachment": file, "path": "copy.pdf" });
        assert!(run("vault.attachment.save", relative).is_err());

        let stale = json!({ "id": id, "expected_revision": item["revision"], "path": source });
        assert!(run("vault.attachment.add", stale).is_err());
        assert_eq!(std::fs::read_dir(attachment_dir(&path))?.count(), 1);

        let removed =
            json!({ "id": id, "attachment": file, "expected_revision": added["item"]["revision"] });
        run("vault.attachment.remove", removed)?;
        assert!(sealed.is_file(), "an earlier version still refers to it");
        run("vault.versions.clear", json!({ "id": id }))?;
        assert!(!sealed.exists());

        std::fs::remove_dir_all(&folder)?;
        std::fs::remove_dir_all(attachment_dir(&path))?;
        std::fs::remove_file(&path)?;
        Ok(())
    }

    #[test]
    fn secret_preserving_cas_edit_retains_secrets_and_rejects_stale_revisions() {
        let (path, cmds, col) = setup_commands("cas-keep");
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Acme",
                "username": "alice",
                "origins": ["https://acme.example"],
                "fields": { "note_pub": "v1" },
                "secrets": {
                    "password": "super-secret-password-1",
                    "totp_seed": "JBSWY3DPEHPK3PXP",
                    "custom_pin": "9876"
                }
            }),
        );
        assert!(saved.is_ok());
        let item = saved.ok().unwrap_or(Value::Null);
        let id = item.get("id").and_then(Value::as_str).unwrap_or("");
        let rev1 = item.get("revision").and_then(Value::as_u64).unwrap_or(0);
        assert!(!id.is_empty() && rev1 >= 1);

        // Metadata edit with keep_secrets keeps password and totp_seed without sending plaintext; omits custom_pin to drop it.
        let edited = cmds.dispatch(
            "vault.save",
            &json!({
                "id": id,
                "collection": col,
                "kind": "login",
                "title": "Acme Renamed",
                "username": "alice",
                "origins": ["https://acme.example"],
                "fields": { "note_pub": "v2" },
                "secrets": {},
                "keep_secrets": ["password", "totp_seed"],
                "expected_revision": rev1
            }),
        );
        assert!(edited.is_ok());
        let edited_val = edited.ok().unwrap_or(Value::Null);
        let serialized = edited_val.to_string();
        assert!(!serialized.contains("super-secret-password-1"));
        assert!(!serialized.contains("JBSWY3DPEHPK3PXP"));

        // Verify untouched secrets were retained and omitted secret was deleted.
        let pw = cmds
            .dispatch("vault.reveal", &json!({ "id": id, "field": "password" }))
            .ok();
        assert_eq!(
            pw.and_then(|v| v.get("value")?.as_str().map(str::to_string)),
            Some("super-secret-password-1".into())
        );
        let dropped = cmds.dispatch("vault.reveal", &json!({ "id": id, "field": "custom_pin" }));
        assert!(dropped.is_err());

        // Adversarial CAS: reusing stale rev1 MUST refuse with "conflict" and not mutate title.
        let stale = cmds.dispatch(
            "vault.save",
            &json!({
                "id": id,
                "collection": col,
                "kind": "login",
                "title": "Stale Overwrite",
                "origins": ["https://acme.example"],
                "fields": {},
                "secrets": {},
                "keep_secrets": ["password"],
                "expected_revision": rev1
            }),
        );
        assert_eq!(stale.err().map(|e| e.code), Some("conflict".into()));
        let current = cmds.dispatch("vault.get", &json!({ "id": id })).ok();
        assert_eq!(
            current.and_then(|v| v.get("title")?.as_str().map(str::to_string)),
            Some("Acme Renamed".into())
        );

        // Adversarial: keep_secrets or expected_revision without id MUST refuse with "invalid".
        let no_id_keep = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Bad",
                "origins": [],
                "fields": {},
                "secrets": {},
                "keep_secrets": ["password"]
            }),
        );
        assert_eq!(no_id_keep.err().map(|e| e.code), Some("invalid".into()));
        let no_id_cas = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Bad",
                "origins": [],
                "fields": {},
                "secrets": {},
                "expected_revision": 1
            }),
        );
        assert_eq!(no_id_cas.err().map(|e| e.code), Some("invalid".into()));

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn engine_totp_enforces_exact_origin_on_extension_channel() {
        let (path, cmds, col) = setup_commands("totp-origin");
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Bank",
                "username": "bob",
                "origins": ["https://bank.example"],
                "fields": {},
                "secrets": {
                    "password": "pw",
                    "totp_seed": "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
                }
            }),
        );
        assert!(saved.is_ok());
        let id = saved
            .ok()
            .and_then(|v| v.get("id")?.as_str().map(str::to_string))
            .unwrap_or_default();

        // Window channel can fetch live TOTP without exposing seed.
        let win = cmds.dispatch("vault.totp", &json!({ "id": id }));
        assert!(win.is_ok());
        let win_val = win.ok().unwrap_or(Value::Null);
        assert_eq!(
            win_val.get("code").and_then(Value::as_str).map(str::len),
            Some(6)
        );
        assert!(!win_val.to_string().contains("GEZDGNBVGY3TQOJQ"));

        // Extension channel with exact matching origin succeeds; mismatched/subdomain origin is refused.
        let ext = Caller {
            channel: Channel::Extension,
            conn: 1,
            peer: &NoPeer,
        };
        let ok_ext = cmds.dispatch_as(
            &ext,
            "vault.totp",
            &json!({ "id": id, "url": "https://bank.example/login" }),
        );
        assert!(ok_ext.is_ok());
        let evil_ext = cmds.dispatch_as(
            &ext,
            "vault.totp",
            &json!({ "id": id, "url": "https://evil.bank.example/login" }),
        );
        assert_eq!(
            evil_ext.err().map(|e| e.code),
            Some("origin_mismatch".into())
        );
        let missing_url = cmds.dispatch_as(&ext, "vault.totp", &json!({ "id": id }));
        assert_eq!(missing_url.err().map(|e| e.code), Some("invalid".into()));

        let _ = std::fs::remove_file(path);
    }
}
