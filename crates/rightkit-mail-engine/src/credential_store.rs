// OS credential store (Windows Credential Manager / macOS Keychain) through
// RightKit's `rightkit-credentials`. Holds the SQLCipher database key plus OAuth
// refresh tokens, license and provider keys. `rightkit-mail-store` mints the DB key.
//
// Item names are frozen: existing installs must keep reading them. Every
// logical name is "<name_prefix><rest>" (`host::CredentialNames`).
//   Windows: target "<windows_prefix>/<rest>" (Slash namespace).
//   macOS:   service `keychain_service`, account = the full logical name.

use rightkit_credentials::db_adapter::CredentialsKeyStore;
use rightkit_credentials::{
    create_rotation_lock_dir, Config, Interaction, Namespace, Store, WindowsTarget,
};
use rightkit_fs::{FileLock, LockOptions};
use rightkit_mail_store::host::{KeyStoreError, ProtectedKeyStore};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::host::host;

/// Open an OS-backed store for `service` in the app's item namespace. The one place the
/// Namespace/Config/guard setup lives for this crate (`engine_api::os_keys` reuses it).
pub(crate) fn open_store(service: &str) -> Result<Store, String> {
    let namespace = Namespace::new(service)
        .map_err(|error| format!("credential store name refused: {error}"))?
        .windows_target(WindowsTarget::Slash {
            prefix: Some(host().credentials.windows_prefix.to_string()),
        });
    let mut config = Config::new(namespace).rotation_lock_dir(locks_dir());
    // Each write function below asks as well: a store may have been opened before the hold.
    if crate::outside::held() {
        config = config.read_only();
    } else if cfg!(target_os = "macos") {
        // The system asks to unlock the Keychain or to allow the read, as it did for 0.1.x,
        // instead of refusing without a word. A held run has nobody to answer.
        config = config.interaction(Interaction::Interactive);
    }
    Ok(Store::open(config))
}

/// A durable OS store refuses key rotation without a user-private lock directory shared by every
/// process that rotates (shell and core): the data folder's `locks` subfolder.
fn locks_dir() -> PathBuf {
    crate::db::data_dir().join(host().files.locks_dir)
}

/// The shared store. A held run gets a view that never prompts, even when the store was opened
/// before the hold.
pub(crate) fn store() -> Result<&'static Store, String> {
    static HELD: OnceLock<Store> = OnceLock::new();
    let store = shared_store()?;
    if crate::outside::held() {
        return Ok(HELD.get_or_init(|| store.non_interactive()));
    }
    Ok(store)
}

fn shared_store() -> Result<&'static Store, String> {
    static STORE: OnceLock<Store> = OnceLock::new();
    if let Some(store) = STORE.get() {
        return Ok(store);
    }
    let opened = open_store(host().credentials.keychain_service)?;
    Ok(STORE.get_or_init(|| opened))
}

/// The credential name of an account's OAuth refresh token.
pub(crate) fn oauth_name(account_id: &str) -> String {
    format!("{}{account_id}", host().credentials.oauth_prefix)
}

/// Map a logical "<name_prefix><rest>" name to the store account.
pub(crate) fn account(cred_name: &str) -> Result<&str, String> {
    let prefix = host().credentials.name_prefix;
    let rest = cred_name
        .strip_prefix(prefix)
        .filter(|rest| !rest.is_empty())
        .ok_or_else(|| format!("credential name must start with {prefix}"))?;
    if cfg!(windows) {
        Ok(rest)
    } else {
        Ok(cred_name)
    }
}

pub fn read_named_result(cred_name: &str) -> Result<Option<String>, String> {
    let secret = store()?
        .get(account(cred_name)?)
        .map_err(|error| format!("credential read failed: {error}"))?;
    secret
        .map(|secret| {
            secret
                .expose_str()
                .map(str::to_string)
                .map_err(|error| format!("credential read failed: {error}"))
        })
        .transpose()
}

/// Compatibility read for callers whose existing behavior treats unavailable
/// credentials as absent. Security-sensitive identity/license paths must use
/// `read_named_result` so operational failures remain distinguishable.
pub fn read_named(cred_name: &str) -> Option<String> {
    read_named_result(cred_name).ok().flatten()
}

pub fn write_named(cred_name: &str, value: &str) -> Result<(), String> {
    crate::outside::refuse("credential write")?;
    let account = account(cred_name)?;
    // The store rejects empty secrets; an empty value means "no credential".
    if value.is_empty() {
        return delete_named(cred_name);
    }
    store()?
        .set_str(account, value)
        .map_err(|error| format!("credential write failed: {error}"))
}

/// Idempotent: deleting an absent item succeeds.
pub fn delete_named(cred_name: &str) -> Result<(), String> {
    crate::outside::refuse("credential delete")?;
    store()?
        .delete(account(cred_name)?)
        .map(|_| ())
        .map_err(|error| format!("credential delete failed: {error}"))
}

/// The key of the encrypted attachment and image caches, minted on first use. The mint holds a
/// lock file and reads again under it, so two processes settle on one stored key.
pub(crate) fn cache_key() -> Result<[u8; 32], String> {
    let name = format!("{}content_cache_key", host().credentials.name_prefix);
    let stored = || -> Result<Option<[u8; 32]>, String> {
        Ok(read_named_result(&name)?
            .and_then(|text| rightkit_crypto::base64_decode(&text).ok())
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok()))
    };
    if let Some(key) = stored()? {
        return Ok(key);
    }
    create_rotation_lock_dir(locks_dir()).map_err(|e| format!("cache key lock: {e}"))?;
    let options = LockOptions::wait(Duration::from_secs(10)).labeled("content-cache-key");
    let _lock = FileLock::acquire(&locks_dir().join("content-cache-key.lock"), &options)
        .map_err(|e| format!("cache key lock: {e}"))?;
    if let Some(key) = stored()? {
        return Ok(key);
    }
    let mut fresh = [0u8; 32];
    rightkit_crypto::random_fill(&mut fresh).map_err(|_| "no random source".to_string())?;
    write_named(&name, &rightkit_crypto::base64_encode(&fresh))?;
    stored()?.ok_or_else(|| "cache key was not stored".to_string())
}

/// The key slots of the encrypted database: the primary key, a change under way and the recovery
/// copy. `rightkit-db` decides every step; a held process gets a store that only reads.
pub(crate) fn db_key_store() -> Result<Arc<dyn ProtectedKeyStore>, KeyStoreError> {
    let names = &host().credentials;
    // The rotation lock refuses a folder other users can read; 0.1.x may have left one.
    create_rotation_lock_dir(locks_dir()).map_err(KeyStoreError::other)?;
    let slot = |name| account(name).map_err(KeyStoreError::other);
    // Opened here, not shared: `open_store` applies the hold in force now.
    let slots = CredentialsKeyStore::new(
        open_store(names.keychain_service).map_err(KeyStoreError::other)?,
        slot(names.db_key)?,
        slot(names.db_key_recovery)?,
        db_key_legacy_staging(),
    )?;
    Ok(Arc::new(slots))
}

/// Where 0.1.x staged a new key: a change it left unfinished is recovered from there.
pub(crate) fn db_key_legacy_staging() -> Vec<String> {
    account(host().credentials.db_key_legacy_pending)
        .map(|name| vec![name.to_string()])
        .unwrap_or_default()
}

/// Whether a database key change is unfinished. A slot that cannot be read is an error.
pub fn db_key_change_pending() -> Result<bool, String> {
    let names = &host().credentials;
    let pending = store()?
        .pending_rotation(account(names.db_key)?)
        .map_err(|error| format!("credential read failed: {error}"))?;
    // 0.1.x can stop after making its staged key the primary one and before removing it.
    let legacy = read_named_result(names.db_key_legacy_pending)?;
    let unfinished = legacy.is_some() && legacy != read_named_result(names.db_key)?;
    Ok(pending.is_some() || unfinished)
}
