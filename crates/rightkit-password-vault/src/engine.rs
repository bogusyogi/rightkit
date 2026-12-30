//! The vault as an engine command set: `vault.*` methods over one vault file, for an app's engine process.
//!
//! The command set owns the vault and its lock state for the life of the process. The master password is never
//! stored. The host's [`DeviceKeyStore`] keeps only the key of this device's sealed lookup index, which providers
//! read to find candidates for a page. Summaries carry no secret values: a secret crosses this boundary only as the
//! answer to `vault.reveal` or `vault.generate`.
//!
//! | Method | Params | Result |
//! | --- | --- | --- |
//! | `vault.status` | | `{exists, unlocked, device_unlock: {state, mechanism, less_protected}, account?}` |
//! | `vault.create` | `{account_id, password, collection?}` (`account_id`: the level-1 account, which signs up first) | `{account}` |
//! | `vault.unlock` | `{password}` | status |
//! | `vault.unlock_device` | | status (prompts Touch ID / Windows Hello; no password) |
//! | `vault.enroll_device` | | status (vault must be unlocked; prompts) |
//! | `vault.unenroll_device` | | status |
//! | `vault.lock` | | status |
//! | `vault.change_password` | `{current_password, new_password}` | status |
//! | `vault.collections` | | `{collections: [{id, name, items}]}` |
//! | `vault.collection.add` | `{name}` | collection |
//! | `vault.list` | | `{items: [summary]}` |
//! | `vault.get` | `{id}` | summary |
//! | `vault.matches` | `{url}` | `{items: [summary]}` |
//! | `vault.reveal` | `{id, field}` (the extension adds `url`) | `{value}`; a TOTP or HOTP seed or an attachment answers `not_revealable` |
//! | `vault.capture` | `{origin, username, password, title, item_id?}` | `{queued: true}` (the browser extension only) |
//! | `vault.capture.take` | | `{captures: [{id, origin, username, password, title, item_id?, at}]}` (window only; empties the queue) |
//! | `vault.search` | `{query?: {text, kinds, collection, folder, tags, favorites_only, templates, sort, limit}}` | `{items}` without secrets |
//! | `vault.validate` | `{kind, meta?, fields?, secrets?, stored?}` (`stored`: secret names already saved, present without a value) | `{valid: true}` or the reason |
//! | `vault.templates` |  | `{templates: [{id, kind, fields: [{name, kind, secret, required, generate}], managed_fields}]}` |
//! | `vault.version.reveal` | `{id, revision, field}` | `{value}`; the same refusal as `vault.reveal` (`not_revealable`) |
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
//! | `vault.save` | `{id?, collection, kind, title, username?, origins?, fields?, secrets?, keep_secrets?, expected_revision?}` | summary (with `hidden_fields`); an `attachment.*` secret or a changed `hotp_counter` or `recovery_used` answers `invalid` |
//! | `vault.edit` | `{id, expected_revision, collection?, kind?, title?, username?, origins?, fields?, set_secrets?, remove_secrets?, meta?}` | summary; the same refusals as `vault.save` |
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
//! [`Channel::Extension`] caller. It may call the methods of that list and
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
//! Agent access. The `vault.agent.*` and `vault.grant.*` methods ([`AGENT_METHODS`] for the agent endpoint, [`AGENT_WINDOW_METHODS`]
//! for the window) are answered by an [`AgentHook`] installed with [`VaultCommands::with_agent`]; this crate
//! knows no connector. Without a hook every `vault.agent.*` method answers `agent_unavailable`. The hook sees
//! which [`Channel`] a call arrived on, chosen by the host from the connection's `hello` label and never from a
//! parameter. The reserved collection [`AGENT_COLLECTION`] holds the hook's sealed state; the window methods
//! below neither list, show, edit nor delete it.

mod attachments;
mod fill;
mod owner;
mod records;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(feature = "protected-unlock")]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub use attachments::attachment_dir;
pub use rightkit_job_queue::{CommandSet, JobError, JobResult, Sink};
use serde_json::{json, Map, Value};
use zeroize::Zeroizing;

use crate::events::{Event, EventKind, Pending};
use crate::{
    Collection, Error, HeadInfo, ItemDraft, ItemKind, ItemSummary, KdfParams, Origin,
    PasswordOptions, SecretString, Vault,
};

/// Where the host keeps this device's own key between runs: the key of the sealed lookup index. It opens nothing of
/// the vault. Errors are plain text safe to show; they never carry the key.
pub trait DeviceKeyStore: Send + Sync {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String>;
    fn save(&self, key: &[u8]) -> Result<(), String>;

    /// Removes the stored key during rollback of an interrupted fresh join or restore.
    /// Default is a no-op for stores that do not support deletion.
    fn clear(&self) -> Result<(), String> {
        Ok(())
    }

    /// The OS credential namespace that holds this device's unlock key (feature `protected-unlock`). `None`, the
    /// default, means this host keeps no device unlock key: the device methods answer `device_unsupported`.
    #[cfg(feature = "protected-unlock")]
    fn device_namespace(&self) -> Option<rightkit_credentials::Namespace> {
        None
    }
}

/// [`DeviceKeyStore`] over the OS credential store: one account in the app's namespace.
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
impl DeviceKeyStore for OsKeyStore {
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

    fn clear(&self) -> Result<(), String> {
        self.store
            .delete(&self.account)
            .map(|_| ())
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
    "vault.fill.list",
    "vault.fill.reveal",
    "vault.owner.request",
    "vault.owner.result",
    "vault.owner.cancel",
    "vault.owner.pending",
    "vault.owner.decide",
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
    "vault.forms",
    "vault.form",
    "vault.item_type.new",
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
    "vault.generate.pin",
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
    "vault.grant.request",
    "vault.grant.list",
    "vault.grant.show",
    "vault.grant.revoke",
    "vault.grant.proxy",
    "vault.grant.token",
    "vault.grant.run",
    "vault.grant.fill",
    "vault.grant.log",
];

/// The command line's own methods ([`Channel::Other`]): it asks for named fields, and gets them once after the window
/// has approved that one request. No other label may call them.
pub const OWNER_LINE_METHODS: &[&str] = owner::CALLER_METHODS;

pub use crate::revealable::PASSKEY_RECORD_FIELD;

/// What the extension is refused while an agent is at work ([`AgentHook::agent_at_work`]).
const LOCKED_DOWN_METHODS: &[&str] = &[
    "vault.reveal",
    "vault.totp",
    "vault.capture",
    "vault.fill.reveal",
];

/// What the browser extension's host may call, on the channel [`Channel::Extension`] and nowhere else.
///
/// * `vault.status`: whether a vault exists and is unlocked.
/// * `vault.matches`: summaries of the items saved for one page origin.
/// * `vault.reveal`: the `password` of one login the page `url` matches exactly. Any other field, or an item the page
///   does not match, is refused.
/// * `vault.capture`: queue a captured login for the owner to confirm in the app. Writes nothing to the vault.
///
/// * `vault.totp`: the current code of one login the page `url` matches, once the window has approved that code.
/// * `vault.generate`: a new password, kept in the generated history. Refused while the vault is locked.
/// * `vault.fill.list`, `vault.fill.reveal`: the cards and identities to pick from, and the form fields of the one picked,
///   once the window has approved that fill.
///
/// No list, get, save, delete, unlock, lock, device, sync, `vault.agent.*` or `vault.capture.take`.
pub const EXTENSION_METHODS: &[&str] = &[
    "vault.status",
    "vault.matches",
    "vault.reveal",
    "vault.totp",
    "vault.capture",
    "vault.generate",
    "vault.fill.list",
    "vault.fill.reveal",
];

/// The methods of [`EXTENSION_METHODS`] that no other label may call, not even the window: they feed the capture queue
/// or answer for one form.
pub const EXTENSION_ONLY_METHODS: &[&str] =
    &["vault.capture", "vault.fill.list", "vault.fill.reveal"];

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
    "vault.grant.request",
    "vault.grant.list",
    "vault.grant.show",
    "vault.grant.revoke",
    "vault.grant.proxy",
    "vault.grant.token",
    "vault.grant.run",
    "vault.grant.fill",
    "vault.grant.log",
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

pub use crate::vault::AGENT_COLLECTION;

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
    invalidated: Option<&'a AtomicBool>,
}

impl VaultAccess<'_> {
    pub fn path(&self) -> &Path {
        self.path
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut Vault) -> JobResult<R>) -> JobResult<R> {
        let mut slot = self
            .vault
            .lock()
            .map_err(|_| refuse("engine", "vault state is poisoned"))?;
        if slot.as_ref().is_some_and(Vault::is_invalidated) {
            *slot = None;
            if let Some(flag) = self.invalidated {
                flag.store(true, Ordering::Release);
            }
        }
        if slot.is_none() && self.path.exists() {
            *slot = Some(Vault::open_owner(self.path).map_err(vault_error)?);
        }
        let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
        let result = f(vault);
        if slot.as_ref().is_some_and(Vault::is_invalidated) {
            *slot = None;
            if let Some(flag) = self.invalidated {
                flag.store(true, Ordering::Release);
            }
        }
        result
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
            invalidated: None,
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
    /// Whether an agent is at work, so the browser extension gets nothing meanwhile.
    fn agent_at_work(&self) -> bool {
        false
    }
    /// A master password change is about to be written for `account`. The sync host registers the new Worker proof
    /// key here; an error stops the change. Called with the vault locked for the caller: it must not call back into it.
    fn password_changing(&self, account: &str, pending: &crate::PendingPassword) -> JobResult<()> {
        let _ = (account, pending);
        Ok(())
    }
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
    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    new_record_store: bool,
    kdf: KdfParams,
    keys: Box<dyn DeviceKeyStore>,
    vault: Arc<Mutex<Option<Vault>>>,
    agent: Option<Arc<dyn AgentHook>>,
    /// Taken only while the vault lock is held, never the other way round.
    captures: Mutex<CaptureQueue>,
    /// As `captures`.
    owner: Mutex<owner::Requests>,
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
        keys: Box<dyn DeviceKeyStore>,
    ) -> VaultCommands {
        VaultCommands {
            path: path.into(),
            #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
            new_record_store: false,
            kdf,
            #[cfg(feature = "protected-unlock")]
            device_namespace: keys.device_namespace(),
            keys,
            vault: Arc::new(Mutex::new(None)),
            agent: None,
            captures: Mutex::new(CaptureQueue::default()),
            owner: Mutex::new(owner::Requests::default()),
            events: Pending::new(),
            #[cfg(feature = "protected-unlock")]
            device_gate: Mutex::new(()),
            #[cfg(feature = "protected-unlock")]
            lock_epoch: AtomicU64::new(0),
        }
    }

    /// Choose the transactional container for a new native vault. Existing layouts continue to
    /// open where they are; this setting never migrates or overwrites a vault.
    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    pub fn with_record_store(mut self) -> Self {
        self.new_record_store = true;
        self
    }

    fn create_local(&self, account: &str, password: &str, first: &str) -> Result<Vault, Error> {
        #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
        if self.new_record_store {
            return Vault::create_record_store_for_account(
                &self.path, account, password, first, self.kdf,
            );
        }
        Vault::create_for_account(&self.path, account, password, first, self.kdf)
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
        self.owner_connection_closed(conn);
        if let Some(hook) = &self.agent {
            hook.connection_closed(conn);
        }
    }

    /// Drops what connection `conn` still has waiting for the owner.
    #[cfg(feature = "broker")]
    pub(crate) fn owner_connection_closed(&self, conn: u64) {
        if let Ok(mut requests) = self.owner.lock() {
            requests.connection_closed(conn);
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
        Error::Io(_) if e.needs_owner_recovery() => "recovery_required",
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
        "hidden_fields": hidden_fields_of(&item.secret_fields),
        "codes": codes_of(&item.secret_fields),
        "revision": item.revision,
        "updated_at": item.updated_at,
        "meta": item.meta,
    })
}

/// A secret no plain row shows: an attachment, the recovery codes, a TOTP or an HOTP seed.
fn hidden_field(name: &str) -> bool {
    name.starts_with(crate::attachment::FIELD_PREFIX)
        || [
            crate::recovery_codes::SECRET_FIELD,
            crate::totp::SEED_FIELD,
            crate::totp::FALLBACK_SEED_FIELD,
            crate::hotp::SEED_FIELD,
            PASSKEY_RECORD_FIELD,
        ]
        .contains(&name)
}

/// A collection's name as the owner gave it, for what the window shows.
fn collection_name(vault: &Vault, id: &str) -> JobResult<String> {
    Ok(vault
        .collection_names()
        .map_err(vault_error)?
        .into_iter()
        .find(|(known, _)| known == id)
        .map(|(_, name)| name)
        .unwrap_or_default())
}

/// The names of `secret_fields` that are hidden, in their order.
fn hidden_fields_of(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|name| hidden_field(name.as_str()))
        .cloned()
        .collect()
}

/// Which code commands an item can answer, so a window need not know the names of the secrets behind them.
fn codes_of(names: &[String]) -> Value {
    let has = |wanted: &str| names.iter().any(|name| name == wanted);
    json!({
        "totp": crate::revealable::has_totp_seed(names),
        "hotp": has(crate::hotp::SEED_FIELD),
        "recovery": has(crate::recovery_codes::SECRET_FIELD),
    })
}

/// The seeds and attachments that no reveal answers: the engine reads them itself for codes and file access.
fn refuse_unrevealable(name: &str) -> JobResult<()> {
    if !crate::revealable::is_revealable(name) {
        return Err(refuse(
            "not_revealable",
            "that secret is used by the engine and is never shown",
        ));
    }
    Ok(())
}

/// An attachment's secret is written only by the attachment commands, never by a save or an edit.
fn refuse_attachment_names<'a>(names: impl IntoIterator<Item = &'a str>) -> JobResult<()> {
    if names
        .into_iter()
        .any(|name| name.starts_with(crate::attachment::FIELD_PREFIX))
    {
        return Err(refuse(
            "invalid",
            "an attachment is changed with the attachment commands",
        ));
    }
    Ok(())
}

/// The engine's own plain fields keep the value they have: `stored` is the item's fields now, `fields` what a
/// caller would leave them as. A field a caller leaves out counts as removed.
fn refuse_managed_change(
    stored: &BTreeMap<String, String>,
    fields: &BTreeMap<String, String>,
) -> JobResult<()> {
    for name in crate::template::MANAGED_FIELDS {
        if stored.get(name) != fields.get(name) {
            return Err(refuse(
                "invalid",
                format!("`{name}` is kept by the engine and cannot be changed"),
            ));
        }
    }
    Ok(())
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
    /// Run lock side effects while the vault lock is held.
    fn notify_locked(&self) {
        #[cfg(feature = "protected-unlock")]
        self.lock_epoch.fetch_add(1, Ordering::SeqCst);
        self.clear_captures();
        if let Some(hook) = &self.agent {
            hook.on_lock();
        }
    }

    /// Drop an invalidated record-store handle and run lock side effects so the next call reopens
    /// cleanly from disk.
    fn drop_if_invalidated(&self, slot: &mut Option<Vault>) {
        if slot.as_ref().is_some_and(Vault::is_invalidated) {
            *slot = None;
            self.notify_locked();
        }
    }

    /// Drop every captured login and every command-line request. A poisoned queue is cleared too: failing closed.
    fn clear_captures(&self) {
        self.owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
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

    /// Attach the sealed lookup index to an unlocked record-store vault and bring it up to date, so the providers
    /// have one to read (finding S9). The index is rebuildable: a failure leaves the vault usable.
    #[cfg(all(
        not(target_arch = "wasm32"),
        feature = "record-store",
        feature = "root-key"
    ))]
    fn attach_index(&self, vault: &mut Vault) {
        if !vault.is_unlocked() || vault.record_store_identity().is_err() {
            return;
        }
        let Ok(found) = self.keys.load() else {
            return;
        };
        let key = match found.and_then(|k| <[u8; 32]>::try_from(k.as_slice()).ok()) {
            Some(key) => Zeroizing::new(key),
            None => {
                let mut key = Zeroizing::new([0u8; 32]);
                if getrandom::fill(&mut key[..]).is_err() || self.keys.save(&key[..]).is_err() {
                    return;
                }
                key
            }
        };
        vault.attach_web_chooser_index(crate::chooser_index_path(&self.path), key);
        let _rebuilt = vault.rebuild_web_chooser_index();
    }

    #[cfg(not(all(
        not(target_arch = "wasm32"),
        feature = "record-store",
        feature = "root-key"
    )))]
    fn attach_index(&self, _vault: &mut Vault) {}

    fn status(&self, slot: &Option<Vault>) -> JobResult<Value> {
        let mut out = Map::new();
        out.insert(
            "exists".into(),
            Value::Bool(slot.is_some() || self.path.exists()),
        );
        out.insert(
            "unlocked".into(),
            Value::Bool(slot.as_ref().is_some_and(Vault::is_unlocked)),
        );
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
            self.drop_if_invalidated(&mut slot);
        }
    }

    fn run_as(&self, caller: &Caller<'_>, method: &str, params: &Value) -> JobResult<Value> {
        // The channel's own list, checked again here whatever the transport allowed.
        if caller.channel == Channel::Extension && !EXTENSION_METHODS.contains(&method) {
            return Err(forbidden("the extension may not call that method"));
        }
        // The extension asks for this too, but a program that speaks for it need not: the engine holds the line.
        if caller.channel == Channel::Extension
            && LOCKED_DOWN_METHODS.contains(&method)
            && self.agent.as_ref().is_some_and(|hook| hook.agent_at_work())
        {
            return Err(refuse(
                "agent_active",
                "an agent is at work, so nothing is given to the browser",
            ));
        }
        if EXTENSION_ONLY_METHODS.contains(&method) && caller.channel != Channel::Extension {
            return Err(forbidden("only the browser extension may call that method"));
        }
        if owner::CALLER_METHODS.contains(&method) && caller.channel != Channel::Other {
            return Err(forbidden("only the command line may call that method"));
        }
        if owner::WINDOW_METHODS.contains(&method) && caller.channel != Channel::Window {
            return Err(forbidden("only the window may answer the command line"));
        }
        if method == "vault.capture.take" && caller.channel != Channel::Window {
            return Err(forbidden("only the window may take captured logins"));
        }
        // Before the vault lock is taken: the hook takes it in short pieces and holds none while it waits
        // on the network.
        if method.starts_with("vault.agent.") || method.starts_with("vault.grant.") {
            return match &self.agent {
                Some(hook) => {
                    let invalidated = AtomicBool::new(false);
                    let result = hook.call(
                        caller,
                        method,
                        params,
                        &VaultAccess {
                            path: &self.path,
                            vault: &self.vault,
                            invalidated: Some(&invalidated),
                        },
                    );
                    if invalidated.load(Ordering::Acquire) {
                        if let Ok(_slot) = self.vault.lock() {
                            self.notify_locked();
                        }
                    }
                    result
                }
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
        self.drop_if_invalidated(&mut slot);
        if slot.is_none() && self.path.exists() {
            *slot = Some(Vault::open_owner(&self.path).map_err(vault_error)?);
        }
        let result = self.run_with_slot(caller, &mut slot, method, params);
        self.drop_if_invalidated(&mut slot);
        result
    }

    fn run_with_slot(
        &self,
        caller: &Caller<'_>,
        slot: &mut Option<Vault>,
        method: &str,
        params: &Value,
    ) -> JobResult<Value> {
        match method {
            "vault.status" => self.status(slot),
            "vault.create" => {
                let first = params
                    .get("collection")
                    .and_then(Value::as_str)
                    .unwrap_or("Personal");
                if first.trim() == AGENT_COLLECTION {
                    return Err(reserved_collection());
                }
                let mut vault = self
                    .create_local(
                        text(params, "account_id")?,
                        text(params, "password")?,
                        first,
                    )
                    .map_err(vault_error)?;
                self.attach_index(&mut vault);
                let account = vault.account().to_string();
                *slot = Some(vault);
                Ok(json!({ "account": account }))
            }
            "vault.unlock" => {
                let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
                vault
                    .unlock(text(params, "password")?)
                    .map_err(vault_error)?;
                self.attach_index(vault);
                self.status(slot)
            }
            "vault.lock" => {
                // Under the vault lock, so a device unlock that finishes later sees that a lock happened.
                if let Some(vault) = slot.as_mut() {
                    vault.lock();
                }
                self.notify_locked();
                self.status(slot)
            }
            "vault.generate" => {
                let defaults = PasswordOptions::default();
                let flag = |name: &str, default: bool| {
                    params.get(name).and_then(Value::as_bool).unwrap_or(default)
                };
                let mut options = PasswordOptions {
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
                if let Some(rules) = records::optional_text(params, "rules")? {
                    options = crate::site_rules::options_for_rules(&rules, options)
                        .map_err(vault_error)?;
                }
                let bits = crate::entropy_bits(&options);
                let password = crate::generate_password(options).map_err(vault_error)?;
                if caller.channel == Channel::Extension {
                    let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
                    let kept = SecretString::new(password.expose().to_string());
                    crate::generated::remember(
                        vault,
                        crate::generated::GeneratedKind::Password,
                        kept,
                        now(),
                    )
                    .map_err(vault_error)?;
                }
                Ok(json!({ "value": password.expose(), "entropy_bits": bits }))
            }
            "vault.generate.passphrase" => records::passphrase(params),
            "vault.generate.username" => records::username(params),
            "vault.generate.pin" => records::pin(params),
            "vault.change_password" => {
                let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
                let pending = vault
                    .prepare_password_change(
                        text(params, "current_password")?,
                        text(params, "new_password")?,
                    )
                    .map_err(vault_error)?;
                if let Some(hook) = &self.agent {
                    hook.password_changing(vault.account(), &pending)?;
                }
                vault.commit_password(pending).map_err(vault_error)?;
                self.status(slot)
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
                refuse_unrevealable(text(params, "field")?)?;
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
                    let item = vault
                        .matches_for(url)
                        .map_err(vault_error)?
                        .into_iter()
                        .find(|item| item.id == id && item.kind == ItemKind::Login)
                        .ok_or_else(|| {
                            refuse(
                                "origin_mismatch",
                                "the item does not match this page origin",
                            )
                        })?;
                    // With the password already given for the asking, the code is the last thing a program that only
                    // claims to be the browser lacks: the owner decides each one in the window.
                    let page = crate::WebOrigin::parse(url, &crate::MatchPolicy::default())
                        .map_err(|_| refuse("origin_refused", "nothing is filled on that page"))?;
                    let wanted = owner::Wanted {
                        item: item.id,
                        title: item.title,
                        username: item.username,
                        collection: collection_name(vault, &item.collection)?,
                        field: "totp".to_string(),
                    };
                    let mut requests = self
                        .owner
                        .lock()
                        .map_err(|_| refuse("engine", "the request queue is poisoned"))?;
                    owner::consent(
                        &mut requests,
                        caller.conn,
                        &page.to_string(),
                        &[wanted],
                        now(),
                    )?;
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
            _ if method.starts_with("vault.owner.") || fill::METHODS.contains(&method) => {
                let mut requests = self
                    .owner
                    .lock()
                    .map_err(|_| refuse("engine", "the request queue is poisoned"))?;
                if fill::METHODS.contains(&method) {
                    fill::call(&mut requests, vault, caller.conn, method, params, now())
                } else {
                    owner::call(&mut requests, vault, caller, method, params, now())
                }
            }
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
                refuse_attachment_names(secrets.keys().map(String::as_str))?;
                // A save replaces the plain fields, so the engine's own fields must come back as they were.
                let fields = text_map(params, "fields")?;
                let stored = match existing_id {
                    Some(id) => vault.get(id).map_err(vault_error)?.fields,
                    None => BTreeMap::new(),
                };
                refuse_managed_change(&stored, &fields)?;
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
                    fields,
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
        self.drop_if_invalidated(&mut slot);
        if slot.is_none() && self.path.exists() {
            *slot = Some(Vault::open_owner(&self.path).map_err(vault_error)?);
        }
        let result = f(&mut slot);
        self.drop_if_invalidated(&mut slot);
        result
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
                    device.open(vault, root).map_err(device_error)?;
                    self.attach_index(vault);
                    Ok(())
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
            self.notify_locked();
            *slot = None;
        }
    }
}

#[cfg(test)]
mod adversarial_tests {
    use super::*;
    use std::sync::Mutex;

    struct MemKeyStore(Mutex<Option<[u8; 32]>>);
    impl DeviceKeyStore for MemKeyStore {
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
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rightkit-pv-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("vault.rkpv")
    }

    pub(super) fn remove_temp_vault(path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn the_engine_changes_a_password_only_with_the_current_one() {
        let (path, cmds, _) = setup_commands("change-password");
        let unasked = cmds.dispatch(
            "vault.change_password",
            &json!({ "new_password": "violet anchor pudding 41" }),
        );
        assert_eq!(unasked.err().map(|e| e.code), Some("invalid".to_string()));
        let wrong = cmds.dispatch(
            "vault.change_password",
            &json!({ "current_password": "not the password at all", "new_password": "violet anchor pudding 41" }),
        );
        assert_eq!(
            wrong.err().map(|e| e.code),
            Some("unlock_failed".to_string())
        );
        let changed = cmds.dispatch(
            "vault.change_password",
            &json!({ "current_password": "correct-horse-battery-staple", "new_password": "violet anchor pudding 41" }),
        );
        assert!(changed.is_ok());
        let _ = std::fs::remove_file(path);
    }

    /// Finding S9: the engine attaches the sealed lookup index, so a provider has one to read.
    #[cfg(all(feature = "record-store", feature = "root-key"))]
    #[test]
    fn the_engine_keeps_a_lookup_index_a_provider_can_read(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let path = temp_vault_path("index");
        let keys = Arc::new(MemKeyStore(Mutex::new(None)));
        let cmds = VaultCommands::new(
            path.clone(),
            KdfParams::minimum(),
            Box::new(SharedKeyStore(Arc::clone(&keys))),
        )
        .with_record_store();
        cmds.dispatch(
            "vault.create",
            &json!({ "account_id": "acct_synthetic", "password": "correct-horse-battery-staple" }),
        )?;
        let cols = cmds.dispatch("vault.collections", &json!({}))?;
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": cols["collections"][0]["id"],
                "kind": "login",
                "title": "Indexed",
                "origins": ["https://indexed.example.test"],
                "fields": {},
                "secrets": { "password": "synthetic-value" },
            }),
        )?;
        let key = keys
            .0
            .lock()
            .map_err(|_| "poisoned")?
            .ok_or("no index key was kept")?;
        let mut owner = Vault::open(&path)?;
        owner.unlock("correct-horse-battery-staple")?;
        let found = crate::read_indexed_web_login_candidates(
            &path,
            &crate::chooser_index_path(&path),
            &Zeroizing::new(key),
            &Origin::parse("https://indexed.example.test")?,
            owner.export_root_key()?,
        )?;
        assert_eq!(found.len(), 1);
        assert_eq!(Some(found[0].id.as_str()), saved["id"].as_str());
        Ok(())
    }

    /// Contract C6: every grant method is an agent endpoint method and reaches the agent hook; none is a reveal.
    #[test]
    fn grant_calls_reach_the_agent_hook_and_reveal_stays_out_of_reach() {
        struct Echo;
        impl AgentHook for Echo {
            fn call(
                &self,
                _: &Caller<'_>,
                method: &str,
                _: &Value,
                _: &VaultAccess<'_>,
            ) -> JobResult<Value> {
                Ok(json!({ "hook": method }))
            }
            fn on_lock(&self) {}
            fn connection_closed(&self, _: u64) {}
            fn attach_vault(&self, _: VaultHandle) {}
        }
        let (path, cmds, _) = setup_commands("grants");
        let cmds = cmds.with_agent(Arc::new(Echo));
        for verb in [
            "request", "list", "show", "revoke", "proxy", "token", "run", "fill", "log",
        ] {
            let method = format!("vault.grant.{verb}");
            assert!(AGENT_METHODS.contains(&method.as_str()), "{method}");
            assert!(METHODS.contains(&method.as_str()), "{method}");
            let answer = cmds.dispatch(&method, &json!({})).ok();
            assert_eq!(answer, Some(json!({ "hook": method })));
        }
        assert!(!AGENT_METHODS.contains(&"vault.reveal"));
        let _ = std::fs::remove_file(path);
    }

    pub(super) fn setup_commands(tag: &str) -> (PathBuf, VaultCommands, String) {
        let path = temp_vault_path(tag);
        let cmds = VaultCommands::new(
            path.clone(),
            KdfParams::minimum(),
            Box::new(MemKeyStore(Mutex::new(None))),
        );
        let created = cmds.dispatch(
            "vault.create",
            &json!({ "account_id": "acct_synthetic", "password": "correct-horse-battery-staple" }),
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

    /// A key store two command sets share, as two runs of one host do.
    struct SharedKeyStore(Arc<MemKeyStore>);
    impl DeviceKeyStore for SharedKeyStore {
        fn load(&self) -> core::result::Result<Option<Zeroizing<Vec<u8>>>, String> {
            self.0.load()
        }
        fn save(&self, key: &[u8]) -> core::result::Result<(), String> {
            self.0.save(key)
        }
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    // rk-test: contract
    #[test]
    fn native_create_command_installs_the_record_container_and_reopens_it(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let path = temp_vault_path("records-vault-dir");
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                remove_temp_vault(&self.0);
            }
        }
        let _cleanup = Cleanup(path.clone());
        let keys = Arc::new(MemKeyStore(Mutex::new(None)));
        let commands = || {
            VaultCommands::new(
                path.clone(),
                KdfParams::minimum(),
                Box::new(SharedKeyStore(Arc::clone(&keys))),
            )
            .with_record_store()
        };
        {
            let live = commands();
            live.dispatch(
                "vault.create",
                &json!({"account_id": "acct_synthetic", "password":"synthetic record store"}),
            )?;
            let bytes = std::fs::read(&path)?;
            assert!(bytes.starts_with(b"SQLite format 3\0"));
        }
        let restored = commands();
        restored.dispatch(
            "vault.unlock",
            &json!({"password":"synthetic record store"}),
        )?;
        let collections = restored.dispatch("vault.collections", &json!({}))?;
        assert_eq!(collections["collections"].as_array().map(Vec::len), Some(1));
        Ok(())
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    // rk-test: contract
    #[test]
    fn record_store_recovers_via_unlock_after_failed_save(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use std::sync::atomic::AtomicUsize;

        struct LockCount(Arc<AtomicUsize>);
        impl AgentHook for LockCount {
            fn call(
                &self,
                _: &Caller<'_>,
                _: &str,
                _: &Value,
                _: &VaultAccess<'_>,
            ) -> JobResult<Value> {
                Ok(Value::Null)
            }
            fn on_lock(&self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let path = temp_vault_path("records-recover-io");
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                remove_temp_vault(&self.0);
            }
        }
        let aside = path.with_extension("aside");
        let _cleanup = Cleanup(path.clone());

        let locks = Arc::new(AtomicUsize::new(0));
        let keys = Arc::new(MemKeyStore(Mutex::new(None)));
        let cmds = VaultCommands::new(
            path.clone(),
            KdfParams::minimum(),
            Box::new(SharedKeyStore(Arc::clone(&keys))),
        )
        .with_record_store()
        .with_agent(Arc::new(LockCount(Arc::clone(&locks))));

        cmds.dispatch(
            "vault.create",
            &json!({ "account_id": "acct_synthetic", "password": "synthetic record store" }),
        )?;
        let cols = cmds.dispatch("vault.collections", &json!({}))?;
        let col = cols["collections"][0]["id"]
            .as_str()
            .ok_or("missing collection id")?
            .to_string();
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Earlier saved login",
                "origins": ["https://recover.example.invalid"],
                "fields": {},
                "secrets": { "password": "synthetic-value-1" },
            }),
        )?;
        let item_id = saved["id"].as_str().ok_or("missing item id")?.to_string();

        // Force a SQLite write failure on the record store.
        std::fs::rename(&path, &aside)?;
        std::fs::create_dir(&path)?;
        let failed = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Never saved",
                "origins": [],
                "fields": {},
                "secrets": { "password": "synthetic-value-2" },
            }),
        );
        std::fs::remove_dir(&path)?;
        std::fs::rename(&aside, &path)?;

        let err = failed.err().ok_or("expected failed save")?;
        assert_eq!(err.code, "vault_io");
        assert_eq!(locks.load(Ordering::SeqCst), 1);

        let status = cmds.dispatch("vault.status", &json!({}))?;
        assert_eq!(status["exists"], json!(true));
        assert_eq!(status["unlocked"], json!(false));

        let locked = cmds.dispatch("vault.list", &json!({}));
        assert_eq!(locked.err().map(|e| e.code), Some("locked".to_string()));

        let unlocked = cmds.dispatch(
            "vault.unlock",
            &json!({ "password": "synthetic record store" }),
        )?;
        assert_eq!(unlocked["unlocked"], json!(true));

        let listed = cmds.dispatch("vault.list", &json!({}))?;
        let items = listed["items"].as_array().ok_or("missing items")?;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["title"], json!("Earlier saved login"));
        let revealed = cmds.dispatch(
            "vault.reveal",
            &json!({ "id": item_id, "field": "password" }),
        )?;
        assert_eq!(revealed["value"], json!("synthetic-value-1"));
        Ok(())
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "record-store"))]
    // rk-test: contract
    #[test]
    fn record_store_recovers_via_unlock_after_stale_writer_conflict(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let path = temp_vault_path("records-recover-conflict");
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                remove_temp_vault(&self.0);
            }
        }
        let _cleanup = Cleanup(path.clone());

        let keys = Arc::new(MemKeyStore(Mutex::new(None)));
        let cmds = VaultCommands::new(
            path.clone(),
            KdfParams::minimum(),
            Box::new(SharedKeyStore(Arc::clone(&keys))),
        )
        .with_record_store();

        cmds.dispatch(
            "vault.create",
            &json!({ "account_id": "acct_synthetic", "password": "synthetic record store" }),
        )?;
        let cols = cmds.dispatch("vault.collections", &json!({}))?;
        let col = cols["collections"][0]["id"]
            .as_str()
            .ok_or("missing collection id")?
            .to_string();
        cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Original item",
                "origins": ["https://original.example.invalid"],
                "fields": {},
                "secrets": { "password": "synthetic-original" },
            }),
        )?;

        // Advance the on-disk record-store generation through another handle.
        let mut external = Vault::open(&path)?;
        external.unlock("synthetic record store")?;
        external.save(
            ItemDraft {
                id: None,
                collection: col.clone(),
                kind: ItemKind::Login,
                title: "External winner".into(),
                username: None,
                origins: vec!["https://winner.example.invalid".into()],
                fields: BTreeMap::new(),
                secrets: BTreeMap::from([(
                    "password".into(),
                    SecretString::new("synthetic-winner".into()),
                )]),
                meta: None,
                keep_history: true,
            },
            2,
        )?;
        drop(external);

        let conflict = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col,
                "kind": "login",
                "title": "Stale edit",
                "origins": [],
                "fields": {},
                "secrets": { "password": "synthetic-stale" },
            }),
        );
        assert_eq!(conflict.err().map(|e| e.code), Some("conflict".to_string()));

        let status = cmds.dispatch("vault.status", &json!({}))?;
        assert_eq!(status["exists"], json!(true));
        assert_eq!(status["unlocked"], json!(false));

        let locked = cmds.dispatch("vault.list", &json!({}));
        assert_eq!(locked.err().map(|e| e.code), Some("locked".to_string()));

        let unlocked = cmds.dispatch(
            "vault.unlock",
            &json!({ "password": "synthetic record store" }),
        )?;
        assert_eq!(unlocked["unlocked"], json!(true));

        let listed = cmds.dispatch("vault.list", &json!({}))?;
        let mut titles: Vec<&str> = listed["items"]
            .as_array()
            .ok_or("missing items")?
            .iter()
            .filter_map(|item| item["title"].as_str())
            .collect();
        titles.sort_unstable();
        assert_eq!(titles, vec!["External winner", "Original item"]);
        Ok(())
    }

    #[test]
    fn a_save_is_answered_and_a_failed_one_leaves_the_vault_readable(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let path = temp_vault_path("save-io");
        let aside = path.with_extension("aside");
        let store = Arc::new(MemKeyStore(Mutex::new(None)));
        let engine = || {
            VaultCommands::new(
                path.clone(),
                KdfParams::minimum(),
                Box::new(SharedKeyStore(Arc::clone(&store))),
            )
        };
        let sink: Sink = Arc::new(|_| {});
        let run = |commands: &VaultCommands, method: &str, params: &Value| {
            commands.call(method, params, false, &sink)
        };
        let titles = |commands: &VaultCommands| -> JobResult<Vec<String>> {
            let listed = run(commands, "vault.list", &json!({}))?;
            Ok(listed["items"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item["title"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default())
        };
        let password =
            json!({ "account_id": "acct_synthetic", "password": "synthetic master password" });

        let vault = engine();
        run(&vault, "vault.create", &password)?;
        let collections = run(&vault, "vault.collections", &json!({}))?;
        let mut input = json!({
            "collection": collections["collections"][0]["id"],
            "kind": "login",
            "title": "Synthetic login",
            "username": "tester@example.invalid",
            "origins": ["https://login.example.invalid"],
            "fields": {},
            "secrets": { "password": "synthetic-value" },
        });
        let saved = run(&vault, "vault.save", &input)?;
        assert_eq!(saved["kind"], "login");
        assert_eq!(saved["title"], "Synthetic login");
        assert_eq!(saved["username"], "tester@example.invalid");
        assert_eq!(saved["revision"], 1);
        let id = json!({ "id": saved["id"], "field": "password" });
        let before = std::fs::read(&path)?;

        // A folder where the vault file belongs makes the write fail after its temporary file is written.
        std::fs::rename(&path, &aside)?;
        std::fs::create_dir(&path)?;
        input["title"] = json!("Never saved");
        let refused = run(&vault, "vault.save", &input);
        std::fs::remove_dir(&path)?;
        std::fs::rename(&aside, &path)?;

        let refused = refused.err().ok_or("the save did not fail")?;
        assert_eq!(refused.code, "vault_io");
        assert!(
            std::fs::read(&path)? == before,
            "a failed save changed the file"
        );
        assert_eq!(titles(&vault)?, ["Synthetic login"]);

        let reopened = engine();
        run(&reopened, "vault.unlock", &password)?;
        assert_eq!(titles(&reopened)?, ["Synthetic login"]);
        let read = run(&reopened, "vault.reveal", &id)?;
        assert_eq!(read["value"], "synthetic-value");

        remove_temp_vault(&path);
        Ok(())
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

        remove_temp_vault(&path);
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

        remove_temp_vault(&path);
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

        // Extension channel with exact matching origin succeeds once the window approved it; mismatched/subdomain origin is refused.
        let ext = Caller {
            channel: Channel::Extension,
            conn: 1,
            peer: &NoPeer,
        };
        let page = json!({ "id": id, "url": "https://bank.example/login" });
        for _ in 0..2 {
            let waiting = cmds.dispatch_as(&ext, "vault.totp", &page);
            assert_eq!(
                waiting.err().map(|e| e.code),
                Some("approval_pending".into())
            );
        }
        let asked = cmds
            .dispatch("vault.owner.pending", &json!({}))
            .unwrap_or_default();
        assert_eq!(
            asked.pointer("/requests/0/wanted/0/field"),
            Some(&json!("totp"))
        );
        let request = asked.pointer("/requests/0/request").cloned();
        let decided = cmds.dispatch(
            "vault.owner.decide",
            &json!({ "request": request, "approve": true }),
        );
        assert!(decided.is_ok());
        assert!(cmds.dispatch_as(&ext, "vault.totp", &page).is_ok());
        // One approval is one code.
        let again = cmds.dispatch_as(&ext, "vault.totp", &page);
        assert_eq!(again.err().map(|e| e.code), Some("approval_pending".into()));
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

        remove_temp_vault(&path);
    }
}

/// The 0.3.1 contract: hidden fields, the seeds and attachments no reveal answers, the engine's own fields and
/// `stored` validation.
#[cfg(test)]
mod contract_tests {
    use super::adversarial_tests::setup_commands;
    use super::*;

    /// An RFC 4226 test seed. It is a published test vector, not a real secret.
    const SEED: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    const TOTP_SEED: &str = "JBSWY3DPEHPK3PXP";

    fn refused<T>(result: JobResult<T>) -> Option<String> {
        result.err().map(|e| e.code)
    }

    fn io_refusal(e: std::io::Error) -> JobError {
        refuse("io", e.to_string())
    }

    fn names(value: Option<&Value>) -> Vec<String> {
        value
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn text_of(value: &Value, name: &str) -> JobResult<String> {
        value
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| refuse("invalid", format!("no text `{name}`")))
    }

    fn field_of(value: &Value, name: &str) -> JobResult<Value> {
        value
            .get(name)
            .cloned()
            .ok_or_else(|| refuse("invalid", format!("no `{name}`")))
    }

    /// The plain or secret value of a stored item's `fields`, by name.
    fn stored_field(item: &Value, name: &str) -> JobResult<String> {
        item.get("fields")
            .and_then(|fields| fields.get(name))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| refuse("invalid", format!("no stored field `{name}`")))
    }

    /// The first entry of the array `key`.
    fn first(value: &Value, key: &str) -> JobResult<Value> {
        value
            .get(key)
            .and_then(Value::as_array)
            .and_then(|list| list.first())
            .cloned()
            .ok_or_else(|| refuse("invalid", format!("no entry in `{key}`")))
    }

    /// The entry of the array `key` whose `attr` is `want`.
    fn find<'a>(value: &'a Value, key: &str, attr: &str, want: &str) -> JobResult<&'a Value> {
        value
            .get(key)
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .find(|entry| entry.get(attr).and_then(Value::as_str) == Some(want))
            })
            .ok_or_else(|| refuse("invalid", format!("no `{want}` in `{key}`")))
    }

    fn cleanup(path: &Path) {
        super::adversarial_tests::remove_temp_vault(path);
    }

    /// A login holding a password, a TOTP seed, an HOTP seed and recovery codes.
    fn saved_with_seeds(cmds: &VaultCommands, col: &str) -> JobResult<Value> {
        cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col, "kind": "login", "title": "Seeds", "origins": [], "fields": {},
                "secrets": {
                    "password": "made up",
                    "totp_seed": TOTP_SEED,
                    "hotp_seed": SEED,
                    "recovery_codes": "made up code"
                }
            }),
        )
    }

    /// An HOTP login after one code: its id and its summary, with the counter the engine wrote.
    fn counter_item(cmds: &VaultCommands, col: &str) -> JobResult<(String, Value)> {
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col, "kind": "login", "title": "Counter", "origins": [], "fields": {},
                "secrets": { "password": "made up", "hotp_seed": SEED }
            }),
        )?;
        let id = text_of(&saved, "id")?;
        let revision = field_of(&saved, "revision")?;
        cmds.dispatch(
            "vault.hotp",
            &json!({ "id": id, "expected_revision": revision }),
        )?;
        let stored = cmds.dispatch("vault.get", &json!({ "id": id }))?;
        Ok((id, stored))
    }

    /// A login with one attached file. Returns the vault path, commands, collection, item id and the secret
    /// that holds the file.
    fn attached(tag: &str) -> JobResult<(PathBuf, VaultCommands, String, String, String)> {
        let (path, cmds, col) = setup_commands(tag);
        let saved = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col, "kind": "login", "title": "Attached", "origins": [], "fields": {},
                "secrets": { "password": "made up" }
            }),
        )?;
        let id = text_of(&saved, "id")?;
        let revision = field_of(&saved, "revision")?;
        let folder = path.with_extension("owner");
        std::fs::create_dir_all(&folder).map_err(io_refusal)?;
        let source = folder.join("scan.pdf");
        std::fs::write(&source, b"made up scan").map_err(io_refusal)?;
        let added = cmds.dispatch(
            "vault.attachment.add",
            &json!({ "id": id, "expected_revision": revision, "path": source }),
        )?;
        let file = added
            .get("attachment")
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| refuse("invalid", "no attachment id"))?;
        let secret = format!("{}{file}", crate::attachment::FIELD_PREFIX);
        Ok((path, cmds, col, id, secret))
    }

    #[test]
    fn summaries_and_versions_name_the_secrets_no_row_shows() -> JobResult<()> {
        let (path, cmds, col) = setup_commands("hidden-fields");
        let saved = saved_with_seeds(&cmds, &col)?;
        assert_eq!(
            names(saved.get("hidden_fields")),
            vec!["hotp_seed", "recovery_codes", "totp_seed"]
        );
        let every = json!({ "totp": true, "hotp": true, "recovery": true });
        assert_eq!(saved.get("codes"), Some(&every));
        let id = text_of(&saved, "id")?;
        let revision = field_of(&saved, "revision")?;
        let next = cmds.dispatch(
            "vault.save",
            &json!({
                "id": id, "expected_revision": revision, "collection": col, "kind": "login",
                "title": "Seeds", "origins": [], "fields": {}, "secrets": { "password": "made up two" }
            }),
        )?;
        assert!(names(next.get("hidden_fields")).is_empty());
        let none = json!({ "totp": false, "hotp": false, "recovery": false });
        assert_eq!(next.get("codes"), Some(&none));
        let versions = cmds.dispatch("vault.versions", &json!({ "id": id }))?;
        let old = first(&versions, "versions")?;
        assert_eq!(
            names(old.get("hidden_fields")),
            vec!["hotp_seed", "recovery_codes", "totp_seed"]
        );
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn reveal_refuses_the_seeds_the_engine_reads() -> JobResult<()> {
        let (path, cmds, col) = setup_commands("reveal-seeds");
        let id = text_of(&saved_with_seeds(&cmds, &col)?, "id")?;
        let shown = cmds.dispatch("vault.reveal", &json!({ "id": id, "field": "password" }))?;
        assert_eq!(shown.get("value").and_then(Value::as_str), Some("made up"));
        for field in ["totp_seed", "totp", "hotp_seed", "passkey_record"] {
            let answer = cmds.dispatch("vault.reveal", &json!({ "id": id, "field": field }));
            assert_eq!(refused(answer), Some("not_revealable".to_string()));
        }
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn the_extension_gets_nothing_while_an_agent_is_at_work() -> JobResult<()> {
        struct Busy;
        impl AgentHook for Busy {
            fn call(
                &self,
                _: &Caller<'_>,
                _: &str,
                _: &Value,
                _: &VaultAccess<'_>,
            ) -> JobResult<Value> {
                Ok(Value::Null)
            }
            fn agent_at_work(&self) -> bool {
                true
            }
        }
        let (path, cmds, _) = setup_commands("agent-at-work");
        let cmds = cmds.with_agent(Arc::new(Busy));
        let ext = Caller {
            channel: Channel::Extension,
            conn: 1,
            peer: &NoPeer,
        };
        for method in LOCKED_DOWN_METHODS {
            let answer = cmds.dispatch_as(&ext, method, &json!({}));
            assert_eq!(refused(answer), Some("agent_active".to_string()));
        }
        assert!(cmds.dispatch_as(&ext, "vault.status", &json!({})).is_ok());
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn version_reveal_refuses_the_seeds_the_engine_reads() -> JobResult<()> {
        let (path, cmds, col) = setup_commands("version-seeds");
        let saved = saved_with_seeds(&cmds, &col)?;
        let id = text_of(&saved, "id")?;
        let revision = field_of(&saved, "revision")?;
        cmds.dispatch(
            "vault.save",
            &json!({
                "id": id, "expected_revision": revision, "collection": col, "kind": "login",
                "title": "Seeds", "origins": [], "fields": {}, "secrets": { "password": "made up two" }
            }),
        )?;
        let old = first(
            &cmds.dispatch("vault.versions", &json!({ "id": id }))?,
            "versions",
        )?;
        let earlier = text_of(&old, "revision")?;
        let answer = cmds.dispatch(
            "vault.version.reveal",
            &json!({ "id": id, "revision": earlier, "field": "totp_seed" }),
        );
        assert_eq!(refused(answer), Some("not_revealable".to_string()));
        let password = cmds.dispatch(
            "vault.version.reveal",
            &json!({ "id": id, "revision": earlier, "field": "password" }),
        )?;
        assert_eq!(
            password.get("value").and_then(Value::as_str),
            Some("made up")
        );
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn reveal_refuses_an_attached_file_and_names_it_hidden() -> JobResult<()> {
        let (path, cmds, _col, id, secret) = attached("reveal-file")?;
        let item = cmds.dispatch("vault.get", &json!({ "id": id }))?;
        assert!(names(item.get("hidden_fields")).contains(&secret));
        let answer = cmds.dispatch("vault.reveal", &json!({ "id": id, "field": secret }));
        assert_eq!(refused(answer), Some("not_revealable".to_string()));
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn save_refuses_an_attachment_secret() -> JobResult<()> {
        let (path, cmds, col, id, secret) = attached("save-file")?;
        let mut secrets = Map::new();
        secrets.insert(secret.clone(), json!("made up"));
        let answer = cmds.dispatch(
            "vault.save",
            &json!({
                "id": id, "collection": col, "kind": "login", "title": "Attached", "origins": [],
                "fields": {}, "secrets": secrets
            }),
        );
        assert_eq!(refused(answer), Some("invalid".to_string()));
        let item = cmds.dispatch("vault.get", &json!({ "id": id }))?;
        assert!(names(item.get("hidden_fields")).contains(&secret));
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn edit_refuses_an_attachment_secret_set_or_removed() -> JobResult<()> {
        let (path, cmds, _col, id, secret) = attached("edit-file")?;
        let item = cmds.dispatch("vault.get", &json!({ "id": id }))?;
        let revision = field_of(&item, "revision")?;
        let mut secrets = Map::new();
        secrets.insert(secret.clone(), json!("made up"));
        let set = cmds.dispatch(
            "vault.edit",
            &json!({ "id": id, "expected_revision": revision, "set_secrets": secrets }),
        );
        assert_eq!(refused(set), Some("invalid".to_string()));
        let removed = cmds.dispatch(
            "vault.edit",
            &json!({ "id": id, "expected_revision": revision, "remove_secrets": [secret] }),
        );
        assert_eq!(refused(removed), Some("invalid".to_string()));
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn save_refuses_a_changed_engine_field() -> JobResult<()> {
        let (path, cmds, col) = setup_commands("save-engine");
        let fresh = cmds.dispatch(
            "vault.save",
            &json!({
                "collection": col, "kind": "login", "title": "Counter", "origins": [],
                "fields": { "hotp_counter": "4" }, "secrets": { "password": "made up" }
            }),
        );
        assert_eq!(refused(fresh), Some("invalid".to_string()));
        let (id, stored) = counter_item(&cmds, &col)?;
        let counter = stored_field(&stored, "hotp_counter")?;
        let revision = field_of(&stored, "revision")?;
        let save_with = |fields: Value| {
            cmds.dispatch(
                "vault.save",
                &json!({
                    "id": id, "collection": col, "kind": "login", "title": "Counter", "origins": [],
                    "fields": fields, "secrets": { "password": "made up" },
                    "keep_secrets": ["hotp_seed"], "expected_revision": revision
                }),
            )
        };
        assert_eq!(refused(save_with(json!({}))), Some("invalid".to_string()));
        assert_eq!(
            refused(save_with(json!({ "hotp_counter": "99" }))),
            Some("invalid".to_string())
        );
        assert_eq!(
            refused(save_with(json!({ "recovery_used": "0" }))),
            Some("invalid".to_string())
        );
        save_with(json!({ "hotp_counter": counter }))?;
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn edit_refuses_a_changed_engine_field() -> JobResult<()> {
        let (path, cmds, col) = setup_commands("edit-engine");
        let (id, stored) = counter_item(&cmds, &col)?;
        let counter = stored_field(&stored, "hotp_counter")?;
        let revision = field_of(&stored, "revision")?;
        let edit_with = |fields: Value| {
            cmds.dispatch(
                "vault.edit",
                &json!({ "id": id, "expected_revision": revision, "fields": fields }),
            )
        };
        assert_eq!(refused(edit_with(json!({}))), Some("invalid".to_string()));
        assert_eq!(
            refused(edit_with(json!({ "hotp_counter": "99" }))),
            Some("invalid".to_string())
        );
        assert_eq!(
            refused(edit_with(json!({ "recovery_used": "0" }))),
            Some("invalid".to_string())
        );
        let echoed = edit_with(json!({ "hotp_counter": counter }))?;
        let after = field_of(&echoed, "revision")?;
        cmds.dispatch(
            "vault.edit",
            &json!({ "id": id, "expected_revision": after, "title": "Renamed" }),
        )?;
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn validate_counts_a_stored_secret_as_present() -> JobResult<()> {
        let (path, cmds, _) = setup_commands("validate-stored");
        let bare = json!({ "kind": "api_credential", "fields": {}, "secrets": {} });
        assert_eq!(
            refused(cmds.dispatch("vault.validate", &bare)),
            Some("invalid".to_string())
        );
        let kept = json!({
            "kind": "api_credential", "fields": {}, "secrets": {}, "stored": ["token"]
        });
        cmds.dispatch("vault.validate", &kept)?;
        cleanup(&path);
        Ok(())
    }

    #[test]
    fn templates_mark_generated_passwords_and_the_engine_fields() -> JobResult<()> {
        let (path, cmds, _) = setup_commands("templates");
        let all = cmds.dispatch("vault.templates", &json!({}))?;
        let login = find(&all, "templates", "id", "login")?;
        let password = find(login, "fields", "name", "password")?;
        assert_eq!(
            password.get("generate").and_then(Value::as_bool),
            Some(true)
        );
        let card = find(&all, "templates", "id", "card")?;
        let number = find(card, "fields", "name", "number")?;
        assert_eq!(number.get("generate").and_then(Value::as_bool), Some(false));
        assert_eq!(
            names(login.get("managed_fields")),
            vec!["hotp_counter", "recovery_used"]
        );
        cleanup(&path);
        Ok(())
    }
}
