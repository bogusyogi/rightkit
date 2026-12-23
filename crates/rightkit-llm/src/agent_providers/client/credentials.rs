//! `ra-018` decomposition: API key credential resolution (keychain, environment fallback) —
//! moved out of `client.rs`.
//! See `.audit/20260901-daemon-deep-r3/architect/decomposition-plans.md`.

/// Load an API key: the OS keychain first, then an environment variable as a
/// last-resort fallback. Never logs the key value.
///
/// Order matters, and it used to be the other way round (Adrian, 2026-08-04).
/// With env first, a variable exported years ago in a shell profile silently
/// outranked the key the user had just typed into Settings: Settings would
/// report "Saved securely", Remove would appear to do nothing, and every
/// request kept going out under the stale env key. Keys entered in the app are
/// the source of truth; the env var stays only for headless/CI runs where there
/// is no keychain to write to.
pub fn load_api_key(provider_id: &str) -> Option<String> {
    // Without an OS keychain there is no store to consult, so the env var is
    // the only source. A host that supplies its key directly (the mobile
    // runtime passes it in `RuntimeConfig`) never reaches this at all.
    //
    // With the host's `host_credential_store`, the key comes from the host's credential layer
    // alone (`host_credentials`): the OS store on a desktop, the process environment and `.env` on
    // a host with no store; nothing falls back to the environment afterwards.
    #[cfg(feature = "agent_providers-os-keyring")]
    {
        if crate::agent_providers::host::host_options().host_credential_store {
            let host = crate::agent_providers::host_credentials::host();
            return if host.has_store() {
                load_api_key_from_store(provider_id)
            } else {
                host.provider_key(provider_id)
                    .ok()
                    .flatten()
                    .map(|found| found.value)
            };
        }
        if let Some(value) = load_api_key_from_store(provider_id) {
            return Some(value);
        }
    }
    env_api_key(provider_id)
}

/// The environment fallback, used only when nothing is stored.
#[cfg(not(feature = "agent_providers-host-env"))]
pub fn env_api_key(_provider_id: &str) -> Option<String> {
    // The mobile runtime takes its key from the host app, never the environment.
    None
}

#[cfg(feature = "agent_providers-host-env")]
pub fn env_api_key(provider_id: &str) -> Option<String> {
    let env_vars: &[&str] = match provider_id {
        "openai" => &["OPENAI_API_KEY"],
        "commandcode" => &["COMMAND_CODE_API_KEY", "COMMANDCODE_API_KEY"],
        "openrouter" => &["OPENROUTER_API_KEY"],
        "opencode" | "opencode-go" => &["OPENCODE_API_KEY"],
        "minimax" => &["MINIMAX_API_KEY"],
        "tinyfish" => &["TINYFISH_API_KEY"],
        _ => return None,
    };
    env_vars.iter().find_map(|env_var| {
        let value = std::env::var(env_var).ok()?;
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

#[cfg(feature = "agent_providers-os-keyring")]
fn load_api_key_from_store(provider_id: &str) -> Option<String> {
    crate::agent_providers::key_migration::read_key(
        &crate::agent_providers::keystore::OsKeyStore,
        provider_id,
    )
}

// ---------------------------------------------------------------------------
// API-key accounts (multi-account model)
//
// An API-key account is a registry entry (label, provider; see
// `rightkit_agent_config::accounts`) plus one secret in the OS credential store. The
// secret is keyed by account id, never by provider alone, so several accounts
// per provider coexist. Nothing here reads the environment: an account either
// has its stored key or it has none (no fallback to another account or to an
// env var), so a session bound to an account can never silently bill another.
// ---------------------------------------------------------------------------

use crate::agent_providers::keystore::{KeyStoreBackend, KeyStoreError};

/// Credential-store service name for API-key accounts until the host calls
/// `crate::agent_providers::host::set_keychain_service`; [`account_key_service`] is the one in force.
pub const ACCOUNT_KEY_SERVICE: &str = "rightkit-agent";

/// The credential-store service API-key account secrets are stored under now.
pub fn account_key_service() -> &'static str {
    crate::agent_providers::host::keychain_service()
}

/// Credential-store entry name for an account id such as
/// `api_key/openai/work`. Returns `None` for any id that is not a well-formed
/// API-key account id.
pub fn account_key_name(account_id: &str) -> Option<String> {
    if rightkit_agent_config::accounts::account_kind_of(account_id)?
        != rightkit_agent_config::accounts::AccountKind::ApiKey
    {
        return None;
    }
    let mut parts = account_id.split('/').skip(1);
    Some(format!("account_key.{}.{}", parts.next()?, parts.next()?))
}

fn bad_account(account_id: &str) -> KeyStoreError {
    KeyStoreError::Keyring(format!("not an API-key account id: {account_id}"))
}

/// Store the secret for an API-key account through `backend`.
pub fn store_account_key_with(
    backend: &dyn KeyStoreBackend,
    account_id: &str,
    key: &str,
) -> Result<(), KeyStoreError> {
    let name = account_key_name(account_id).ok_or_else(|| bad_account(account_id))?;
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(KeyStoreError::Keyring("API key is empty".into()));
    }
    backend.set(account_key_service(), &name, trimmed)
}

/// Load the secret for an API-key account. `Ok(None)` when none is stored.
pub fn load_account_key_with(
    backend: &dyn KeyStoreBackend,
    account_id: &str,
) -> Result<Option<String>, KeyStoreError> {
    let name = account_key_name(account_id).ok_or_else(|| bad_account(account_id))?;
    match backend.get(account_key_service(), &name) {
        Ok(v) => Ok(Some(v)),
        Err(KeyStoreError::NotFound { .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether a secret is stored, without returning it.
pub fn account_key_present_with(
    backend: &dyn KeyStoreBackend,
    account_id: &str,
) -> Result<bool, KeyStoreError> {
    Ok(load_account_key_with(backend, account_id)?.is_some())
}

/// Delete the secret for an API-key account. A missing entry is success.
pub fn delete_account_key_with(
    backend: &dyn KeyStoreBackend,
    account_id: &str,
) -> Result<(), KeyStoreError> {
    let name = account_key_name(account_id).ok_or_else(|| bad_account(account_id))?;
    match backend.delete(account_key_service(), &name) {
        Ok(()) | Err(KeyStoreError::NotFound { .. }) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Runs `op` against the backend the account functions use: the OS keychain, or, with the host's
/// `host_credential_store`, the host's credential layer (OS store, or the key file on a host
/// with none).
#[cfg(feature = "agent_providers-os-keyring")]
fn with_account_backend<T>(op: impl FnOnce(&dyn KeyStoreBackend) -> T) -> T {
    if crate::agent_providers::host::host_options().host_credential_store {
        op(&crate::agent_providers::host_credentials::HostKeyStore::current())
    } else {
        op(&crate::agent_providers::keystore::OsKeyStore)
    }
}

#[cfg(feature = "agent_providers-os-keyring")]
pub fn store_account_key(account_id: &str, key: &str) -> Result<(), KeyStoreError> {
    with_account_backend(|backend| store_account_key_with(backend, account_id, key))
}

#[cfg(feature = "agent_providers-os-keyring")]
pub fn load_account_key(account_id: &str) -> Result<Option<String>, KeyStoreError> {
    with_account_backend(|backend| load_account_key_with(backend, account_id))
}

#[cfg(feature = "agent_providers-os-keyring")]
pub fn account_key_present(account_id: &str) -> Result<bool, KeyStoreError> {
    with_account_backend(|backend| account_key_present_with(backend, account_id))
}

#[cfg(feature = "agent_providers-os-keyring")]
pub fn delete_account_key(account_id: &str) -> Result<(), KeyStoreError> {
    with_account_backend(|backend| delete_account_key_with(backend, account_id))
}

#[cfg(test)]
mod account_key_tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// In-process keychain fake; the account-key functions under test take any backend.
    #[derive(Default)]
    struct FakeKeyStore {
        entries: Mutex<HashMap<(String, String), String>>,
    }

    impl KeyStoreBackend for FakeKeyStore {
        fn get(&self, service: &str, key: &str) -> Result<String, KeyStoreError> {
            self.entries
                .lock()
                .unwrap()
                .get(&(service.to_string(), key.to_string()))
                .cloned()
                .ok_or_else(|| KeyStoreError::NotFound {
                    service: service.to_string(),
                    key: key.to_string(),
                })
        }

        fn set(&self, service: &str, key: &str, value: &str) -> Result<(), KeyStoreError> {
            self.entries
                .lock()
                .unwrap()
                .insert((service.to_string(), key.to_string()), value.to_string());
            Ok(())
        }

        fn delete(&self, service: &str, key: &str) -> Result<(), KeyStoreError> {
            match self
                .entries
                .lock()
                .unwrap()
                .remove(&(service.to_string(), key.to_string()))
            {
                Some(_) => Ok(()),
                None => Err(KeyStoreError::NotFound {
                    service: service.to_string(),
                    key: key.to_string(),
                }),
            }
        }
    }

    #[test]
    fn keys_are_per_account_not_per_provider() {
        let kv = FakeKeyStore::default();
        store_account_key_with(&kv, "api_key/openai/a", " sk-a ").unwrap();
        store_account_key_with(&kv, "api_key/openai/b", "sk-b").unwrap();
        assert_eq!(
            load_account_key_with(&kv, "api_key/openai/a")
                .unwrap()
                .as_deref(),
            Some("sk-a")
        );
        assert_eq!(
            load_account_key_with(&kv, "api_key/openai/b")
                .unwrap()
                .as_deref(),
            Some("sk-b")
        );
        assert_eq!(
            load_account_key_with(&kv, "api_key/openai/c").unwrap(),
            None
        );
    }

    #[test]
    fn delete_is_idempotent_and_presence_hides_value() {
        let kv = FakeKeyStore::default();
        store_account_key_with(&kv, "api_key/openai/a", "sk-a").unwrap();
        assert!(account_key_present_with(&kv, "api_key/openai/a").unwrap());
        delete_account_key_with(&kv, "api_key/openai/a").unwrap();
        delete_account_key_with(&kv, "api_key/openai/a").unwrap();
        assert!(!account_key_present_with(&kv, "api_key/openai/a").unwrap());
    }

    #[test]
    fn rejects_non_api_key_ids_and_empty_keys() {
        let kv = FakeKeyStore::default();
        assert!(store_account_key_with(&kv, "subscription/claude/x", "k").is_err());
        assert!(store_account_key_with(&kv, "garbage", "k").is_err());
        assert!(store_account_key_with(&kv, "api_key/openai/a", "  ").is_err());
        assert!(account_key_name("api_key/openai/a/../b").is_none());
    }
}
