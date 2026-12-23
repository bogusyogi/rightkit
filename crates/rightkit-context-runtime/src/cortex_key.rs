use std::path::Path;

use rightkit_credentials::{Config, Interaction, Namespace, Secret, Store};

/// Where a host keeps the main store's key and what turns sealing on.
pub struct KeySettings<'a> {
    /// Credential namespace the key is kept under. Changing it loses a sealed store's key.
    pub service: &'a str,
    /// Environment variable that asks for the store to be encrypted (`on`, `1`, `true`, `yes`).
    pub switch: &'a str,
}

struct HeldKey([u8; 32]);

impl rightkit_memory_store::db::StoreKeyProvider for HeldKey {
    fn key_for(&self, label: &str) -> Option<[u8; 32]> {
        (label == rightkit_memory_store::db::MAIN_KEY_LABEL).then_some(self.0)
    }
}

fn switched_on(switch: &str) -> bool {
    matches!(
        std::env::var(switch).ok().as_deref(),
        Some("on" | "1" | "true" | "yes")
    )
}

fn account(state_root: &Path) -> String {
    let root = state_root
        .canonicalize()
        .unwrap_or_else(|_| state_root.to_path_buf());
    let digest = rightkit_fs::digest::sha256_bytes(root.to_string_lossy().as_bytes());
    format!("cortex-main-{}", &digest[..32])
}

fn credentials(service: &str) -> Result<Store, String> {
    let namespace =
        Namespace::new(service).map_err(|error| format!("cortex key namespace: {error}"))?;
    Ok(Store::open(
        Config::new(namespace).interaction(Interaction::NonInteractive),
    ))
}

fn decode(secret: &Secret) -> Option<[u8; 32]> {
    let text = secret.expose_str().ok()?;
    if text.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (index, slot) in key.iter_mut().enumerate() {
        *slot = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(key)
}

fn read_key(store: &Store, account: &str) -> Result<Option<[u8; 32]>, String> {
    match store.get(account) {
        Ok(Some(secret)) => decode(&secret).map(Some).ok_or_else(|| {
            "cortex_key_corrupt: the stored Cortex key is not a 256-bit key".to_owned()
        }),
        Ok(None) => Ok(None),
        Err(error) => Err(format!("cortex_key_unavailable: {error}")),
    }
}

fn mint_key(store: &Store, account: &str) -> Result<[u8; 32], String> {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|_| "cortex_key_entropy_unavailable".to_owned())?;
    let text = rightkit_fs::digest::hex(&key);
    store
        .add_if_absent(account, &Secret::from_string(text))
        .map_err(|error| format!("cortex_key_unavailable: {error}"))?;
    read_key(store, account)?
        .ok_or_else(|| "cortex_key_unavailable: the minted key did not read back".to_owned())
}

/// Give the memory store its key before any store is opened. Nothing happens while the switch is
/// off and the store is plain; a sealed store whose key is missing is an error, never a new key.
pub fn install(
    settings: &KeySettings<'_>,
    state_root: &Path,
    main_store: &Path,
) -> Result<(), String> {
    let on = switched_on(settings.switch);
    let sealed = rightkit_memory_store::db::store_is_sealed(main_store);
    if !on && !sealed {
        return Ok(());
    }
    let store = credentials(settings.service)?;
    let account = account(state_root);
    let key = match read_key(&store, &account)? {
        Some(key) => key,
        None if sealed => {
            return Err(
                "cortex_key_missing: the Cortex store is encrypted and its key is not in the OS credential store; nothing was opened and no key was made"
                    .to_owned(),
            )
        }
        None => mint_key(&store, &account)?,
    };
    rightkit_memory_store::db::install_key_provider(Box::new(HeldKey(key)));
    if on {
        rightkit_memory_store::db::seal_plaintext_store(main_store, &key)?;
    } else {
        rightkit_memory_store::db::settle_interrupted_seal(main_store, &key)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_64_digit_hex_secret_is_a_key() {
        let key = decode(&Secret::from_string("0a".repeat(32))).unwrap();
        assert_eq!(key, [10u8; 32]);
        assert!(decode(&Secret::from_string("0a".repeat(31))).is_none());
        assert!(decode(&Secret::from_string("zz".repeat(32))).is_none());
    }

    #[test]
    fn one_state_root_has_one_account() {
        let root = Path::new("a-state-root-that-does-not-exist");
        assert_eq!(account(root), account(root));
        assert!(account(root).starts_with("cortex-main-"));
    }
}
