//! The key of an application's encrypted database, held by the platform's secure store.
//!
//! [`DatabaseKey`] binds one [`KeySlot`] for the process and answers with the key as text. The
//! application supplies its names, its lock folder and its waits in [`DatabaseKeySpec`]. macOS and
//! Windows have a store for it; elsewhere every call answers [`NO_SECURE_STORE`].

use std::path::PathBuf;
use std::time::Duration;

use crate::key_slot::{Call, KeySlot, KeySlotPolicy, SharedKeySlot};
use crate::{
    create_rotation_lock_dir, Config, GuardMode, Interaction, Namespace, Secret, Store,
    WindowsTarget,
};

/// The error on a platform without a store for a database key.
pub const NO_SECURE_STORE: &str = "no secure credential store on this platform";

const SUPPORTED: bool = cfg!(any(target_os = "windows", target_os = "macos"));

/// Where the key is stored and how long its calls may take.
#[derive(Clone, Copy, Debug)]
pub struct DatabaseKeySpec {
    pub service: &'static str,
    /// Prefix of the Windows credential target (`<prefix>/<account>`).
    pub windows_prefix: &'static str,
    pub account: &'static str,
    /// The account a rotation keeps its recovery copy under.
    pub recovery_account: &'static str,
    pub key_bytes: usize,
    /// The per-user folder of the rotation locks.
    pub lock_dir: fn() -> PathBuf,
    /// How long a call waits for the slot.
    pub slot_wait: Duration,
    /// How long a call waits for the store's answer.
    pub result_wait: Duration,
    /// How long binding the slot may take.
    pub resolve_wait: Duration,
}

/// The database key of one application, for a `static`.
pub struct DatabaseKey {
    spec: DatabaseKeySpec,
    slot: SharedKeySlot,
}

impl DatabaseKey {
    pub const fn new(spec: DatabaseKeySpec) -> Self {
        Self {
            spec,
            slot: SharedKeySlot::new(),
        }
    }

    fn open_store(&self) -> Result<Store, String> {
        let namespace = Namespace::new(self.spec.service)
            .map_err(|err| format!("credential namespace: {err}"))?
            .windows_target(WindowsTarget::Slash {
                prefix: Some(self.spec.windows_prefix.to_string()),
            });
        let lock_dir = create_rotation_lock_dir((self.spec.lock_dir)())?;
        Ok(Store::open(
            Config::new(namespace)
                .interaction(Interaction::Interactive)
                .guard_mode(GuardMode::Deny)
                .rotation_lock_dir(lock_dir),
        ))
    }

    fn slot(&self) -> Result<KeySlot, String> {
        if !SUPPORTED {
            return Err(NO_SECURE_STORE.to_string());
        }
        self.slot.get_or_bind(|| {
            KeySlot::new(
                self.open_store()?,
                self.spec.account,
                KeySlotPolicy {
                    key_bytes: self.spec.key_bytes,
                    cache_in_process: cfg!(target_os = "macos"),
                    empty_value_is_error: cfg!(target_os = "windows"),
                },
                self.spec.resolve_wait,
            )
            .map_err(|err| format!("credential key slot: {err}"))
        })
    }

    fn call(&self) -> Result<Call, String> {
        Call::new(
            Interaction::Interactive,
            self.spec.slot_wait,
            self.spec.result_wait,
        )
        .map_err(|err| format!("credential key call: {err}"))
    }

    /// The stored key. `Ok(None)` means the store answered that there is none; an error means it
    /// could not be asked, and must not be treated as absence.
    pub fn state(&self) -> Result<Option<String>, String> {
        self.slot()?
            .state(self.call()?)?
            .map(|secret| key_text(&secret))
            .transpose()
    }

    /// The stored key, or a new one when the store answered that there is none.
    pub fn get_or_create(&self) -> Result<String, String> {
        key_text(&self.slot()?.get_or_create(self.call()?)?)
    }

    /// Generate a key without storing it, for a rotation or a rebuild. A failing random source is
    /// an error, never a weaker key.
    pub fn mint(&self) -> Result<String, String> {
        Store::generate_key(self.spec.key_bytes)
            .map_err(|err| format!("generate database key: {err}"))?
            .to_text("generated key")
    }

    /// The key store of the encrypted database, over the same pinned store as this slot.
    #[cfg(feature = "db-adapter")]
    pub fn key_store(
        &self,
    ) -> Result<std::sync::Arc<dyn rightkit_db::encrypted_lifecycle::ProtectedKeyStore>, String>
    {
        let key_store = crate::db_adapter::CredentialsKeyStore::new(
            self.slot()?.store(),
            self.spec.account,
            self.spec.recovery_account,
            Vec::new(),
        )
        .map_err(|err| format!("credential key store: {err}"))?;
        Ok(std::sync::Arc::new(key_store))
    }
}

fn key_text(secret: &Secret) -> Result<String, String> {
    secret.to_text("stored credential")
}

#[cfg(test)]
mod tests {
    use super::*;

    static KEY: DatabaseKey = DatabaseKey::new(DatabaseKeySpec {
        service: "app.example.test",
        windows_prefix: "Example",
        account: "DBKey",
        recovery_account: "DBKey.recovery",
        key_bytes: 32,
        lock_dir: || std::env::temp_dir().join("rightkit-database-key-test"),
        slot_wait: Duration::from_secs(1),
        result_wait: Duration::from_secs(1),
        resolve_wait: Duration::from_secs(1),
    });

    #[test]
    fn minted_keys_are_not_empty_and_differ() {
        let first = KEY.mint().expect("a key");
        assert!(!first.is_empty());
        assert_ne!(first, KEY.mint().expect("a second key"));
    }

    #[test]
    fn new_db_key_is_32_byte_base64_and_unique() {
        let first = KEY.mint().expect("a key");
        let second = KEY.mint().expect("a second key");
        assert_ne!(first, second);
        // Standard base64 of 32 bytes: 44 characters with one padding character.
        assert_eq!(first.len(), 44);
        assert!(first.ends_with('='));
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    #[test]
    fn a_platform_without_a_store_says_so() {
        assert_eq!(KEY.state(), Err(NO_SECURE_STORE.to_string()));
        assert_eq!(KEY.get_or_create(), Err(NO_SECURE_STORE.to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn the_lock_folder_is_made_private_even_when_it_exists() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().expect("temp dir");
        let dir = base.path().join("locks");
        std::fs::create_dir(&dir).expect("create");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("widen");
        create_rotation_lock_dir(&dir).expect("private");
        let mode = std::fs::metadata(&dir)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
