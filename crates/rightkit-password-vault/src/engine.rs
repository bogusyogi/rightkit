//! The vault as an engine command set: `vault.*` methods over one vault file, for an app's engine process.
//!
//! The command set owns the vault and its lock state for the life of the process. The master password is never
//! stored. The host's [`DeviceKeyStore`] keeps only the key of this device's sealed lookup index, which providers
//! read to find candidates for a page. Summaries carry no secret values: a secret crosses this boundary only as the
//! answer to `vault.reveal` or `vault.generate`.
//!
//! | Method | Params | Result |
//! | --- | --- | --- |
//! | `vault.status` | | `{exists, unlocked, device_unlock: {state, mechanism, method, less_protected}, keep_unlocked, account?}` |
//! | `vault.create` | `{account_id, password, collection?}` (`account_id`: the level-1 account, which signs up first) | `{account}` |
//! | `vault.unlock` | `{password}` | status |
//! | `vault.unlock_device` | | status (prompts Touch ID / Windows Hello; no password) |
//! | `vault.enroll_device` | | status (vault must be unlocked; prompts) |
//! | `vault.unenroll_device` | | status |
//! | `vault.lock` | | status (the asking surface only; the command line locks every surface) |
//! | `vault.extension.unlock` | `{request, password}` (window only, open or locked; requests are `extension_requests` in the window's `vault.status`) | `{}` |
//! | `vault.extension.refuse` | `{request}` | `{}` |
//! | `vault.extension.decide` | `{request, approve}` (window only; requests are `extension_approvals` in the status of a locked window) | `{approved}` |
//! | `vault.keep_unlocked` | | `{window, extension}` (the extension: `{extension}`) |
//! | `vault.keep_unlocked.set` | `{surface, on}` (the extension: `{on}`) | the same |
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
mod surfaces;

pub use surfaces::{EngineUse, ASK_LIFE, SESSION_LEASE};
use surfaces::{Serving, Surfaces};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(feature = "protected-unlock")]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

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

    /// The stored "keep unlocked" settings. `None`, the default, means both are off.
    fn load_keep_unlocked(&self) -> Result<Option<u8>, String> {
        Ok(None)
    }

    /// Stores the "keep unlocked" settings. The default store keeps none, so they cannot be turned on.
    fn save_keep_unlocked(&self, _value: u8) -> Result<(), String> {
        Err("this host keeps no settings".to_string())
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

    fn load_keep_unlocked(&self) -> Result<Option<u8>, String> {
        match self.store.get(&format!("{}-keep-unlocked", self.account)) {
            Ok(found) => Ok(found.and_then(|secret| secret.expose_bytes().first().copied())),
            Err(e) => Err(e.to_string()),
        }
    }

    fn save_keep_unlocked(&self, value: u8) -> Result<(), String> {
        self.store
            .set(
                &format!("{}-keep-unlocked", self.account),
                &rightkit_credentials::Secret::from_bytes(vec![value]),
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
    "vault.keep_unlocked",
    "vault.keep_unlocked.set",
    "vault.extension.unlock",
    "vault.extension.refuse",
    "vault.extension.decide",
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
    surfaces: &'a Mutex<Surfaces>,
    invalidated: Option<&'a AtomicBool>,
}

impl VaultAccess<'_> {
    pub fn path(&self) -> &Path {
        self.path
    }

    /// Runs `f` for the surface this thread serves (the window unless it serves an extension session). While the
    /// keys are held for the other surface only, it answers `locked` and `f` does not run.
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
        surfaces::reconcile(self.surfaces, slot.as_ref());
        let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
        let held = vault.is_unlocked();
        let who = surfaces::serving_now();
        let own = surfaces::owns();
        let admitted = |state: &mut Surfaces| {
            if own {
                state.any()
            } else {
                state.admits(who.as_ref(), Instant::now())
            }
        };
        if held && !admitted(&mut surfaces::state(self.surfaces)) {
            return Err(vault_error(Error::Locked));
        }
        let result = f(vault);
        // Only a secret the person gave turns a locked vault into an open one, and that opens the window.
        if !held && !own && who.is_none() && vault.is_unlocked() {
            surfaces::state(self.surfaces).open_window();
        }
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
    surfaces: Arc<Mutex<Surfaces>>,
}

impl VaultHandle {
    /// Runs `f` as the extension's pop-up in the browser whose paired key is `browser`: every command and vault
    /// access on this thread is judged by `session`, not by the window. `host` is what the native host says started
    /// it (the browser family and the extension id); a kept session comes back only to the same.
    pub fn as_extension<R>(
        &self,
        browser: &str,
        host: &str,
        code: &str,
        session: Option<&str>,
        f: impl FnOnce() -> R,
    ) -> R {
        let who = Serving {
            browser: Some(browser.to_string()),
            host: Some(host.to_string()),
            code: Some(code.to_string()),
            session: session.map(surfaces::digest_of),
        };
        surfaces::serving(who, f)
    }

    /// Whether `session` was given to a browser other than `browser`.
    pub fn session_is_anothers(&self, browser: &str, session: &str) -> bool {
        surfaces::state(&self.surfaces).is_anothers(browser, session)
    }

    /// Ends the sessions of a browser that is no longer paired.
    pub fn end_browser(&self, browser: &str) {
        surfaces::state(&self.surfaces).drop_browser(browser);
    }

    /// Runs `f` as the engine's own module: its vault access is for the keys, not for a surface, so it is refused only
    /// when no surface is open. Not for anything a caller asked for.
    pub fn as_engine<R>(&self, what: EngineUse, f: impl FnOnce() -> R) -> R {
        surfaces::own(what, f)
    }

    /// Whether any surface holds the keys open.
    pub fn any_surface_open(&self) -> bool {
        surfaces::state(&self.surfaces).any()
    }

    /// Whether the asker on this thread is the window and it is open. False while the thread serves the extension.
    pub fn window_open(&self) -> bool {
        surfaces::serving_now().is_none()
            && surfaces::state(&self.surfaces).admits(None, Instant::now())
    }

    /// Runs `f` for the window that asked, on a thread that otherwise works as the engine: its vault access is
    /// judged by the window's lock, as on the caller's own thread.
    pub fn as_caller<R>(&self, f: impl FnOnce() -> R) -> R {
        surfaces::disown(f)
    }

    pub fn access(&self) -> VaultAccess<'_> {
        VaultAccess {
            path: &self.path,
            vault: &self.vault,
            surfaces: &self.surfaces,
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
    /// Before a master password change: finish or give up an earlier one whose outcome is unknown. `true` when that
    /// made the earlier new password the vault's. Called with the vault locked for the caller, as below.
    fn password_settling(&self, vault: &mut Vault) -> JobResult<bool> {
        let _ = vault;
        Ok(false)
    }
    /// A master password change is about to be written. The sync host records it in `vault` and registers the new
    /// Worker proof key here; an error stops the change. Called with the vault locked for the caller: it must not call
    /// back into the engine.
    fn password_changing(
        &self,
        vault: &mut Vault,
        pending: &crate::PendingPassword,
    ) -> JobResult<()> {
        let _ = (vault, pending);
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
    /// Taken only while the vault lock is held, or alone.
    surfaces: Arc<Mutex<Surfaces>>,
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
            // A setting that cannot be read is off.
            surfaces: Arc::new(Mutex::new(Surfaces::kept(
                keys.load_keep_unlocked().ok().flatten(),
            ))),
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
            surfaces: Arc::clone(&self.surfaces),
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
        surfaces::state(&self.surfaces).close_all_surfaces();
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
        self.surface_status(slot, &mut out)?;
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
            "vault.unlock" | "vault.unlock_device" | "vault.extension.unlock" if ok => {
                EventKind::Unlocked
            }
            "vault.unlock" | "vault.unlock_device" | "vault.extension.unlock" => {
                EventKind::UnlockFailed
            }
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
        if caller.channel != Channel::Extension {
            return self.run_checked(caller, method, params);
        }
        let who = Serving {
            browser: None,
            host: None,
            code: None,
            session: params
                .get("session")
                .and_then(Value::as_str)
                .map(surfaces::digest_of),
        };
        surfaces::serving(who, || self.run_checked(caller, method, params))
    }

    fn run_checked(&self, caller: &Caller<'_>, method: &str, params: &Value) -> JobResult<Value> {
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
        if surfaces::serving_now().is_some()
            && caller.channel != Channel::Extension
            && !surfaces::POPUP_METHODS.contains(&method)
        {
            return Err(forbidden("the extension may not call that method"));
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
                            surfaces: &self.surfaces,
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
        surfaces::reconcile(&self.surfaces, slot.as_ref());
        let result = self.run_with_slot(caller, &mut slot, method, params);
        self.drop_if_invalidated(&mut slot);
        self.drop_unheld(&mut slot);
        result
    }

    fn run_with_slot(
        &self,
        caller: &Caller<'_>,
        slot: &mut Option<Vault>,
        method: &str,
        params: &Value,
    ) -> JobResult<Value> {
        self.admit(caller, slot, method)?;
        match method {
            "vault.status" => {
                let mut status = self.status(slot)?;
                if caller.channel == Channel::Window && surfaces::serving_now().is_none() {
                    self.add_extension_requests(&mut status);
                }
                Ok(status)
            }
            "vault.extension.ask" => self.ask_extension(slot),
            "vault.extension.unlock" | "vault.extension.refuse" => {
                self.answer_extension(caller, slot, method, params)
            }
            "vault.extension.decide" => self.decide_extension(caller, slot, params),
            "vault.keep_unlocked" | "vault.keep_unlocked.set" => {
                self.keep_unlocked(caller, method, params)
            }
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
                surfaces::state(&self.surfaces).open_window();
                Ok(json!({ "account": account }))
            }
            "vault.unlock" => {
                let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
                vault
                    .unlock(text(params, "password")?)
                    .map_err(vault_error)?;
                self.attach_index(vault);
                surfaces::state(&self.surfaces).open_window();
                self.status(slot)
            }
            "vault.lock" => {
                // Under the vault lock, so a device unlock that finishes later sees that a lock happened.
                match surfaces::serving_now() {
                    Some(who) => self.lock_session_in(slot, &who),
                    None if caller.channel == Channel::Window => self.lock_window_in(slot),
                    None => self.lock_all_in(slot),
                }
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
                let current = text(params, "current_password")?;
                let next = text(params, "new_password")?;
                let settled = match &self.agent {
                    Some(hook) => hook.password_settling(vault)?,
                    None => false,
                };
                // Still pending means there is no Worker to ask: the password typed as current decides.
                vault
                    .resolve_password_change(current)
                    .map_err(vault_error)?;
                // The same change asked again after its answer was lost has just been finished.
                if !(settled && vault.confirm_password(next).is_ok()) {
                    let pending = vault
                        .prepare_password_change(current, next)
                        .map_err(vault_error)?;
                    if let Some(hook) = &self.agent {
                        hook.password_changing(vault, &pending)?;
                    }
                    vault.commit_password(pending).map_err(vault_error)?;
                }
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
                        "code",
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
        json!({ "state": "unsupported", "mechanism": "none", "method": "none",
            "less_protected": false })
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
        surfaces::reconcile(&self.surfaces, slot.as_ref());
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
        let mut method = "none";
        let state = match (&self.device_namespace, slot) {
            (None, _) => DeviceState::Unsupported,
            (Some(_), None) => DeviceState::Unavailable,
            (Some(namespace), Some(vault)) => {
                match crate::device::DeviceUnlock::new(namespace, &self.path, vault.account()) {
                    Ok(device) => {
                        method = device.method().as_str();
                        device.state()
                    }
                    Err(_) => DeviceState::Unavailable,
                }
            }
        };
        let supported = state != DeviceState::Unsupported;
        json!({
            "state": state.as_str(),
            "mechanism": if supported { MECHANISM } else { "none" },
            "method": if supported { method } else { "none" },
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
        let mut session = None;
        match method {
            "vault.unenroll_device" => {
                device.unenroll().map_err(device_error)?;
            }
            "vault.enroll_device" => {
                // A copy of the root key, taken under the lock and used with none held. Locked vault: `locked`.
                let root = self.with_slot(|slot| {
                    // The keys may be held for the extension alone.
                    if !surfaces::state(&self.surfaces).admits(None, Instant::now())
                        && slot.as_ref().is_some_and(Vault::is_unlocked)
                    {
                        return Err(vault_error(Error::Locked));
                    }
                    slot.as_ref()
                        .ok_or_else(|| vault_error(Error::NotFound))?
                        .export_root()
                        .map_err(vault_error)
                })?;
                device.enroll_root(&root).map_err(device_error)?;
            }
            _ => {
                // Verified every time, also when the keys are already held for the other surface.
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
                    let same = vault.is_unlocked()
                        && crate::keys::keys_equal(
                            &vault.export_root().map_err(vault_error)?,
                            &root,
                        );
                    if !same {
                        device.open(vault, root).map_err(device_error)?;
                        self.attach_index(vault);
                    }
                    let asker = surfaces::serving_now()
                        .and_then(|who| Some((who.browser?, who.host?, who.code?)));
                    match asker {
                        Some((browser, host, code)) => {
                            session = Some(surfaces::state(&self.surfaces).add(
                                &browser,
                                &host,
                                &code,
                                Instant::now(),
                            )?);
                        }
                        None => surfaces::state(&self.surfaces).open_window(),
                    }
                    Ok(())
                })?;
            }
        }
        let mut status = self.with_slot(|slot| {
            let who = surfaces::serving_now().map(|who| Serving {
                session: session.as_deref().map(surfaces::digest_of).or(who.session),
                ..who
            });
            match who {
                Some(who) => surfaces::serving(who, || self.status(slot)),
                None => self.status(slot),
            }
        })?;
        if let (Some(session), Some(map)) = (session, status.as_object_mut()) {
            map.insert("session".into(), Value::String(session));
        }
        Ok(status)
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

    pub(super) fn setup_commands(tag: &str) -> (PathBuf, VaultCommands, String) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rightkit-pv-ext-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("vault.rkpv");
        let cmds = VaultCommands::new(
            path.clone(),
            KdfParams::minimum(),
            Box::new(MemKeyStore(Mutex::new(None))),
        );
        assert!(cmds
            .dispatch(
                "vault.create",
                &json!({ "account_id": "acct_synthetic", "password": "correct-horse-battery-staple" }),
            )
            .is_ok());
        let col_id = cmds
            .dispatch("vault.collections", &json!({}))
            .ok()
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

    pub(super) fn remove_temp_vault(path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    fn cleanup(path: &Path) {
        remove_temp_vault(path);
    }

    fn refused<T>(result: JobResult<T>) -> Option<String> {
        result.err().map(|e| e.code)
    }

    fn open_extension(cmds: &VaultCommands) -> String {
        let session = surfaces::open_extension_for_test(cmds, "one");
        assert!(session.is_ok());
        session.unwrap_or_default()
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
        let session = open_extension(&cmds);
        let page = json!({ "id": id, "url": "https://bank.example/login", "session": session });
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
            &json!({ "id": id, "url": "https://evil.bank.example/login", "session": session }),
        );
        assert_eq!(
            evil_ext.err().map(|e| e.code),
            Some("origin_mismatch".into())
        );
        let missing_url =
            cmds.dispatch_as(&ext, "vault.totp", &json!({ "id": id, "session": session }));
        assert_eq!(missing_url.err().map(|e| e.code), Some("invalid".into()));

        remove_temp_vault(&path);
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
}
