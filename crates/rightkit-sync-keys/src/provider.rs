//! The seam to an encrypting sync backend.
//!
//! `rightkit-sync` gains an `EncryptingBackend` that seals record fields with XChaCha20-Poly1305.
//! It needs two things from the key side: "the key to seal with now, and its id" and "the key
//! with this id, to open an older record". [`KeyProvider`] is exactly that. This crate does not
//! depend on `rightkit-sync` (and `rightkit-sync` does not depend on this crate): whichever side
//! defines the final trait, a four-line adapter bridges them, for example
//!
//! ```text
//! struct Adapter(rightkit_sync_keys::ZoneKeys);
//! impl rightkit_sync::cipher::VersionedKeyProvider for Adapter {   // the sync crate's trait
//!     fn current_versioned(&self) -> SyncResult<(u32, CipherKey)> {
//!         let k = self.0.current_key().map_err(to_sync_error)?;
//!         Ok((k.version(), CipherKey::from_bytes(*k.as_bytes())))
//!     }
//!     fn key_for_version(&self, version: u32) -> SyncResult<Option<CipherKey>> {
//!         let k = self.0.key_by_version(version).map_err(to_sync_error)?;
//!         Ok(k.map(|k| CipherKey::from_bytes(*k.as_bytes())))
//!     }
//! }
//! ```
//!
//! (`rightkit-sync`'s cipher seals the `u32` version, not the key id. Two different keys at one
//! version number cannot be told apart from corruption there; the key id reaches the engine only
//! through the account scope.)
//!
//! Sealing: put `key_id().as_str()` in the blob header next to the nonce and include it in the
//! associated data; opening: parse it, ask [`KeyProvider::key_by_id`], and treat `Ok(None)` as
//! "undecodable record" (the engine's quarantine path), never as a failure of the whole pass.
//! The account scope for the engine's `AuthProvider::account_scope` is
//! [`ZoneKeys::account_scope`].

use crate::error::Result;
use crate::key::{account_scope, check_component, DataKey, KeyId, ZoneKey};
use crate::manager::KeyManager;

/// Source of zone keys for one `(app, zone)`.
pub trait KeyProvider: Send + Sync {
    /// The key to seal new records with. [`crate::Error::NotEnrolled`] when sync keys are not
    /// set up on this device.
    fn current_key(&self) -> Result<ZoneKey>;
    /// The key with this id, current or older. `Ok(None)` when this device does not hold it.
    fn key_by_id(&self, key_id: &KeyId) -> Result<Option<ZoneKey>>;
    /// The key at this version, current or older. `rightkit-sync`'s cipher seals a version number
    /// (`u32` through `rightkit_sync::cipher::VersionedKeyProvider`) and looks the key up by it, so
    /// an adapter needs this. `Ok(None)` when this device does not hold that version. The default
    /// answers with an error rather than `None`, so a provider that never implemented it fails
    /// loudly instead of looking like a device that lacks every old key. Both providers here
    /// implement it.
    fn key_by_version(&self, version: u32) -> Result<Option<ZoneKey>> {
        let _ = version;
        Err(crate::Error::Invalid {
            what: "key provider",
            reason: "lookup by version is not implemented".into(),
        })
    }
}

/// [`KeyProvider`] over a [`KeyManager`] (keys in the OS credential store).
#[derive(Clone)]
pub struct ZoneKeys {
    manager: KeyManager,
    app: String,
    zone: String,
}

impl ZoneKeys {
    pub fn new(
        manager: KeyManager,
        app: impl Into<String>,
        zone: impl Into<String>,
    ) -> Result<Self> {
        let (app, zone) = (app.into(), zone.into());
        check_component("app", &app)?;
        check_component("zone", &zone)?;
        Ok(Self { manager, app, zone })
    }

    pub fn manager(&self) -> &KeyManager {
        &self.manager
    }

    /// Whether a record sealed under `version` is still taken. Once the store is sealed again after a change of the key, an
    /// older version only says that a computer without the new key wrote it, a removed one included.
    fn takes(&self, version: u32) -> Result<bool> {
        Ok(version >= self.manager.require_current()?.version()
            || self.manager.resealing()?.is_some())
    }

    /// The scope string of this computer's sync state (changes on reset, not on rotation).
    pub fn account_scope(&self) -> Result<String> {
        let key_id = self.manager.scope_key_id()?;
        account_scope(&self.app, &self.zone, self.manager.account_id(), &key_id)
    }
}

impl KeyProvider for ZoneKeys {
    fn current_key(&self) -> Result<ZoneKey> {
        self.manager
            .require_current()?
            .zone_key(&self.app, &self.zone)
    }
    fn key_by_id(&self, key_id: &KeyId) -> Result<Option<ZoneKey>> {
        match self.manager.find_by_id(key_id)? {
            Some(k) if self.takes(k.version())? => Ok(Some(k.zone_key(&self.app, &self.zone)?)),
            _ => Ok(None),
        }
    }
    fn key_by_version(&self, version: u32) -> Result<Option<ZoneKey>> {
        if !self.takes(version)? {
            return Ok(None);
        }
        match self.manager.get_version(version)? {
            Some(k) => Ok(Some(k.zone_key(&self.app, &self.zone)?)),
            None => Ok(None),
        }
    }
}

/// A fixed set of keys, for tests of code that takes a [`KeyProvider`] and for tools that
/// already hold a key in memory. The highest version is current.
#[derive(Clone)]
pub struct StaticKeys {
    keys: Vec<DataKey>,
    app: String,
    zone: String,
}

impl StaticKeys {
    pub fn new(
        keys: Vec<DataKey>,
        app: impl Into<String>,
        zone: impl Into<String>,
    ) -> Result<Self> {
        let (app, zone) = (app.into(), zone.into());
        check_component("app", &app)?;
        check_component("zone", &zone)?;
        Ok(Self { keys, app, zone })
    }
}

impl KeyProvider for StaticKeys {
    fn current_key(&self) -> Result<ZoneKey> {
        self.keys
            .iter()
            .max_by_key(|k| k.version())
            .ok_or(crate::Error::NotEnrolled)?
            .zone_key(&self.app, &self.zone)
    }
    fn key_by_id(&self, key_id: &KeyId) -> Result<Option<ZoneKey>> {
        match self.keys.iter().find(|k| k.key_id() == key_id) {
            Some(k) => Ok(Some(k.zone_key(&self.app, &self.zone)?)),
            None => Ok(None),
        }
    }
    fn key_by_version(&self, version: u32) -> Result<Option<ZoneKey>> {
        match self.keys.iter().find(|k| k.version() == version) {
            Some(k) => Ok(Some(k.zone_key(&self.app, &self.zone)?)),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Error;

    #[test]
    fn static_keys_pick_the_highest_version() {
        let (a, b) = (DataKey::generate(1).unwrap(), DataKey::generate(2).unwrap());
        let s = StaticKeys::new(vec![a.clone(), b.clone()], "app", "zone").unwrap();
        assert_eq!(s.current_key().unwrap().key_id(), b.key_id());
        assert_eq!(s.key_by_id(a.key_id()).unwrap().unwrap().version(), 1);
        let unknown = DataKey::generate(3).unwrap();
        assert!(s.key_by_id(unknown.key_id()).unwrap().is_none());
        assert_eq!(
            StaticKeys::new(vec![], "app", "zone")
                .unwrap()
                .current_key()
                .unwrap_err(),
            Error::NotEnrolled
        );
    }
}
