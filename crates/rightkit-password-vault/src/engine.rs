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
//! | `vault.reveal` | `{id, field}` | `{value}` |
//! | `vault.save` | `{id?, collection, kind, title, username?, origins?, fields?, secrets?}` | summary |
//! | `vault.delete` | `{id}` | `{deleted}` |
//! | `vault.generate` | `{length?, lower?, upper?, digits?, symbols?}` | `{value}` |
//!
//! Device unlock (feature `protected-unlock`; without it the three device methods answer `device_unsupported`).
//! `device_unlock.state` is `unsupported`, `available`, `enrolled`, `invalidated` or `unavailable`; `less_protected` is
//! true where the OS key is derived from a signature (Windows). The device methods refuse with `device_unsupported`,
//! `device_no_verification`, `device_not_enabled`, `device_cancelled`, `device_denied`, `device_invalidated` (use
//! `vault.unlock`; the stale record is already removed), `device_unavailable`, `device_busy` or `device_error`. They
//! are not CLI methods: the CLI never unlocks. The OS prompt is shown with no vault lock held, so `vault.lock` and the
//! session events are never queued behind a person; a lock that happens during the prompt wins.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
#[cfg(feature = "protected-unlock")]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub use rightkit_job_queue::{CommandSet, JobError, JobResult, Sink};
use serde_json::{json, Map, Value};
use zeroize::Zeroizing;

use crate::{
    Collection, Error, ItemDraft, ItemKind, ItemSummary, KdfParams, PasswordOptions, SecretKey,
    SecretString, Vault,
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
    "vault.save",
    "vault.delete",
    "vault.generate",
];

pub struct VaultCommands {
    path: PathBuf,
    kdf: KdfParams,
    keys: Box<dyn SecretKeyStore>,
    vault: Mutex<Option<Vault>>,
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
            vault: Mutex::new(None),
            #[cfg(feature = "protected-unlock")]
            device_gate: Mutex::new(()),
            #[cfg(feature = "protected-unlock")]
            lock_epoch: AtomicU64::new(0),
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
    })
}

fn collection_json(c: &Collection) -> Value {
    json!({ "id": c.id, "name": c.name, "items": c.items })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl VaultCommands {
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
                };
                let password = crate::generate_password(options).map_err(vault_error)?;
                Ok(json!({ "value": password.expose() }))
            }
            _ => {
                let vault = slot.as_mut().ok_or_else(|| vault_error(Error::NotFound))?;
                match method {
                    "vault.change_password" => {
                        let key = self.stored_key()?.ok_or_else(|| {
                            refuse("secret_key_needed", "this device has no Secret Key")
                        })?;
                        vault
                            .change_password(text(params, "new_password")?, &key)
                            .map_err(vault_error)?;
                        self.status(&slot)
                    }
                    "vault.collections" => Ok(
                        json!({ "collections": vault.collections().map_err(vault_error)?.iter().map(collection_json).collect::<Vec<_>>() }),
                    ),
                    "vault.collection.add" => Ok(collection_json(
                        &vault
                            .add_collection(text(params, "name")?)
                            .map_err(vault_error)?,
                    )),
                    "vault.list" => Ok(
                        json!({ "items": vault.list().map_err(vault_error)?.iter().map(summary_json).collect::<Vec<_>>() }),
                    ),
                    "vault.get" => Ok(summary_json(
                        &vault.get(text(params, "id")?).map_err(vault_error)?,
                    )),
                    "vault.matches" => Ok(
                        json!({ "items": vault.matches_for(text(params, "url")?).map_err(vault_error)?.iter().map(summary_json).collect::<Vec<_>>() }),
                    ),
                    "vault.reveal" => {
                        let secret = vault
                            .reveal(text(params, "id")?, text(params, "field")?)
                            .map_err(vault_error)?;
                        Ok(json!({ "value": secret.expose() }))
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
                        let draft = ItemDraft {
                            id: params.get("id").and_then(Value::as_str).map(str::to_string),
                            collection: text(params, "collection")?.to_string(),
                            kind: parse_kind(text(params, "kind")?)?,
                            title: text(params, "title")?.to_string(),
                            username: params
                                .get("username")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            origins,
                            fields: text_map(params, "fields")?,
                            secrets: text_map(params, "secrets")?
                                .into_iter()
                                .map(|(k, v)| (k, SecretString::new(v)))
                                .collect(),
                        };
                        Ok(summary_json(
                            &vault.save(draft, now()).map_err(vault_error)?,
                        ))
                    }
                    "vault.delete" => {
                        vault.delete(text(params, "id")?).map_err(vault_error)?;
                        Ok(json!({ "deleted": true }))
                    }
                    other => Err(refuse("unknown_method", format!("unknown method: {other}"))),
                }
            }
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
        let namespace = self.device_namespace.as_ref().ok_or_else(|| {
            refuse(
                "device_unsupported",
                "this host keeps no device unlock key",
            )
        })?;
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
            *slot = None;
        }
    }
}
