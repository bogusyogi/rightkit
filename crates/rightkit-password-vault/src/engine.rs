//! The vault as an engine command set: `vault.*` methods over one vault file, for an app's engine process.
//!
//! The command set owns the vault and its lock state for the life of the process. The device Secret Key
//! lives wherever the host's [`SecretKeyStore`] keeps it; the password is never stored. Summaries carry no
//! secret values: a secret crosses this boundary only as the answer to `vault.reveal` or `vault.generate`,
//! and at `vault.create`, which returns the Secret Key once for the Emergency Kit.
//!
//! | Method | Params | Result |
//! | --- | --- | --- |
//! | `vault.status` | | `{exists, unlocked, has_secret_key, account?}` |
//! | `vault.create` | `{password, collection?}` | `{account, secret_key}` |
//! | `vault.unlock` | `{password, secret_key?}` | status |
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

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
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
}

pub const METHODS: &[&str] = &[
    "vault.status",
    "vault.create",
    "vault.unlock",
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
            keys,
            vault: Mutex::new(None),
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
        if let Some(vault) = slot {
            out.insert("account".into(), Value::String(vault.account().to_string()));
        }
        Ok(Value::Object(out))
    }

    pub(crate) fn dispatch(&self, method: &str, params: &Value) -> JobResult<Value> {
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
            *slot = None;
        }
    }
}
