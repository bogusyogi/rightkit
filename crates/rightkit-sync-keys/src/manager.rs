//! The key manager: generate the account data key, keep versions, rotate, and install a
//! transferred key, all stored in a [`rightkit_credentials::Store`].
//!
//! Layout inside the store's namespace (one namespace per app; one manager per account):
//!
//! * `sync-keys/<account>/current`: decimal version of the current key.
//! * `sync-keys/<account>/v<N>`: the version-N key as 64 lower-case hex characters.
//!
//! Versions are written before the pointer moves, so a crash leaves either the old state or an
//! orphan version that the next `create_if_absent`, `rotate` or `install` adopts. A pointer whose
//! version is missing is [`Error::Corrupt`]; the manager never mints over a key it cannot read.
//! The OS store has no multi-item transaction, so two processes rotating at the same instant are
//! resolved by add-if-absent on the version item (one wins, the other adopts it).

use crate::error::{Error, Result};
use crate::key::{check_component, DataKey, KeyId, KEY_LEN};
use crate::util::{hex_decode, hex_encode};
use rightkit_credentials::{Secret, Store, WriteIntent};
use zeroize::Zeroizing;

/// Key versions run in lines this wide: the first key's from 1, and each key that replaces a
/// lost one starts the next line that nothing was sealed in, from 129, 257 and so on. What is
/// sealed under a lost key is then older than the replacement and its rotations: never taken for
/// a newer key this device has yet to receive, and never met by a later rotation. The version is
/// what tells, so it holds after a restart and on every device the key is transferred to.
const LINE: u32 = 128;

/// Signing out and looking for older keys walk every version number, and a record's clear header
/// is not authenticated, so no line is started above a version past this.
const HIGHEST_REPLACEABLE: u32 = 64 * LINE;

/// The first version of the key line that `version` belongs to.
pub(crate) fn first_version(version: u32) -> u32 {
    version.saturating_sub(1) / LINE * LINE + 1
}

/// What [`KeyManager::install`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallOutcome {
    /// The key (same key id) is already the current key; nothing was written.
    AlreadyCurrent,
    /// The key was newer than the current one (or none existed) and is now current.
    Advanced,
    /// `replace` was set: every earlier version was erased and this key is the only one.
    Replaced,
}

/// What a changed key leaves for this computer to do before it syncs again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reseal {
    /// It made the new key: every record the store holds is sealed again.
    All,
    /// It was given the new key: what it last synced itself is sealed again, and nothing else, as another holder of the old key
    /// may have written the rest.
    Own,
}

/// Manages the data keys of one account in one credential-store namespace.
#[derive(Clone)]
pub struct KeyManager {
    store: Store,
    account_id: String,
}

impl KeyManager {
    /// `store` should be non-interactive (the default); `account_id` is the cloud account id.
    pub fn new(store: Store, account_id: impl Into<String>) -> Result<KeyManager> {
        let account_id = account_id.into();
        check_component("account id", &account_id)?;
        Ok(KeyManager { store, account_id })
    }

    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    fn pointer_name(&self) -> String {
        format!("sync-keys/{}/current", self.account_id)
    }
    fn version_name(&self, version: u32) -> String {
        format!("sync-keys/{}/v{}", self.account_id, version)
    }

    fn wipe_marker_name(&self) -> String {
        format!("sync-keys/{}/wipe-pending", self.account_id)
    }

    fn scope_name(&self) -> String {
        format!("sync-keys/{}/scope", self.account_id)
    }

    fn reseal_name(&self, version: u32) -> String {
        format!("sync-keys/{}/reseal-v{}", self.account_id, version)
    }

    /// The key id this computer's sync state belongs to: the first key it held of the current line. A rotation keeps it, so
    /// what is known of the store (deletions too) outlives the key; a replaced key starts anew.
    pub fn scope_key_id(&self) -> Result<KeyId> {
        let current = self.require_current()?;
        match self.read_text(&self.scope_name())? {
            Some(id) => KeyId::parse(&id),
            None => Ok(current.key_id().clone()),
        }
    }

    /// What is left to seal again under the current key, and that key's version.
    pub(crate) fn resealing(&self) -> Result<Option<(u32, Reseal)>> {
        let Some(version) = self.read_pointer()? else {
            return Ok(None);
        };
        Ok(self.reseal_mark(version)?.map(|what| (version, what)))
    }

    fn reseal_mark(&self, version: u32) -> Result<Option<Reseal>> {
        Ok(self.read_text(&self.reseal_name(version))?.map(|text| {
            if text == "all" {
                Reseal::All
            } else {
                Reseal::Own
            }
        }))
    }

    /// The store is sealed under `version`. What a newer key left to do has a mark of its own, which stays.
    pub(crate) fn resealed(&self, version: u32) -> Result<()> {
        self.store.delete(&self.reseal_name(version))?;
        Ok(())
    }

    /// Moves the pointer from `current` to `next`, a newer key of its line. The mark of `next` is there first. What `current` still
    /// left to do for the whole store goes over to it.
    fn succeed(&self, current: &DataKey, next: u32, reseal: Reseal) -> Result<()> {
        let scope = Secret::from_string(current.key_id().as_str().to_owned());
        self.store
            .put(&self.scope_name(), &scope, WriteIntent::CreateOnly)?;
        let unfinished = self.reseal_mark(current.version())?;
        let what = match (reseal, unfinished) {
            (Reseal::All, _) | (_, Some(Reseal::All)) => "all",
            (Reseal::Own, _) => "own",
        };
        self.store.set_str(&self.reseal_name(next), what)?;
        self.write_pointer(next)?;
        self.resealed(current.version())
    }

    fn obeyed_name(&self) -> String {
        format!("sync-keys/{}/revokes-obeyed", self.account_id)
    }

    /// Durable "a revoke wipe was started" mark (survives `forget_all`, which leaves it alone). `revoke` names the revoke.
    pub(crate) fn mark_wipe_pending(&self, revoke: &str) -> Result<()> {
        self.store.set_str(&self.wipe_marker_name(), revoke)?;
        Ok(())
    }

    /// The revoke whose wipe is under way.
    pub(crate) fn pending_revoke(&self) -> Result<Option<String>> {
        self.read_text(&self.wipe_marker_name())
    }

    fn read_text(&self, name: &str) -> Result<Option<String>> {
        let Some(secret) = self.store.get(name)? else {
            return Ok(None);
        };
        let text = secret.expose_str().map_err(|_| Error::Corrupt)?;
        Ok(Some(text.to_string()))
    }

    /// Whether this device already wiped for `revoke`. Survives `forget_all`: its record stays in the account, and a device approved
    /// again must not obey it a second time.
    pub(crate) fn has_obeyed(&self, revoke: &str) -> Result<bool> {
        let obeyed = self.read_text(&self.obeyed_name())?.unwrap_or_default();
        Ok(obeyed.lines().any(|line| line == revoke))
    }

    pub(crate) fn record_obeyed(&self, revoke: &str) -> Result<()> {
        if self.has_obeyed(revoke)? {
            return Ok(());
        }
        let obeyed = self.read_text(&self.obeyed_name())?.unwrap_or_default();
        self.store
            .set_str(&self.obeyed_name(), &format!("{obeyed}{revoke}\n"))?;
        Ok(())
    }

    pub(crate) fn wipe_pending(&self) -> Result<bool> {
        Ok(self.store.exists(&self.wipe_marker_name())?)
    }

    pub(crate) fn clear_wipe_pending(&self) -> Result<()> {
        self.store.delete(&self.wipe_marker_name())?;
        Ok(())
    }

    fn read_pointer(&self) -> Result<Option<u32>> {
        let Some(secret) = self.store.get(&self.pointer_name())? else {
            return Ok(None);
        };
        let text = secret.expose_str().map_err(|_| Error::Corrupt)?;
        let v: u32 = text.parse().map_err(|_| Error::Corrupt)?;
        if v == 0 {
            return Err(Error::Corrupt);
        }
        Ok(Some(v))
    }

    fn read_version(&self, version: u32) -> Result<Option<DataKey>> {
        let Some(secret) = self.store.get(&self.version_name(version))? else {
            return Ok(None);
        };
        let text = secret.expose_str().map_err(|_| Error::Corrupt)?;
        let raw = Zeroizing::new(hex_decode(text).ok_or(Error::Corrupt)?);
        if raw.len() != KEY_LEN {
            return Err(Error::Corrupt);
        }
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        bytes.copy_from_slice(&raw);
        Ok(Some(DataKey::from_bytes(version, bytes)?))
    }

    /// `Ok(true)` when written; `Ok(false)` for `CreateOnly` over an existing item.
    fn write_version(&self, key: &DataKey, intent: WriteIntent) -> Result<bool> {
        let hex = Zeroizing::new(hex_encode(key.expose_bytes()));
        let secret = Secret::from_string(hex.as_str());
        Ok(self
            .store
            .put(&self.version_name(key.version()), &secret, intent)?)
    }

    fn write_pointer(&self, version: u32) -> Result<()> {
        self.store
            .set_str(&self.pointer_name(), &version.to_string())?;
        Ok(())
    }

    /// Passive presence check: a data key is enrolled on this device. Never reads key bytes.
    pub fn is_enrolled(&self) -> Result<bool> {
        Ok(self.store.exists(&self.pointer_name())?)
    }

    /// The current key, or `None` when this device holds none. A store failure is an error, never
    /// "none". A pointer without its key is [`Error::Corrupt`].
    pub fn current(&self) -> Result<Option<DataKey>> {
        let Some(version) = self.read_pointer()? else {
            return Ok(None);
        };
        match self.read_version(version)? {
            Some(k) => Ok(Some(k)),
            None => Err(Error::Corrupt),
        }
    }

    /// [`KeyManager::current`], or [`Error::NotEnrolled`].
    pub fn require_current(&self) -> Result<DataKey> {
        self.current()?.ok_or(Error::NotEnrolled)
    }

    /// A specific version, if this device holds it.
    pub fn get_version(&self, version: u32) -> Result<Option<DataKey>> {
        self.read_version(version)
    }

    /// Every key this device can read, newest version first. An unreadable older one is left out.
    pub(crate) fn held(&self) -> Result<Vec<DataKey>> {
        let mut keys = vec![self.require_current()?];
        for version in (1..keys[0].version()).rev() {
            match self.read_version(version) {
                Ok(key) => keys.extend(key),
                Err(Error::Corrupt) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(keys)
    }

    /// The held key (current or an older version) with this id, scanning versions newest first.
    pub fn find_by_id(&self, id: &KeyId) -> Result<Option<DataKey>> {
        let Some(current) = self.read_pointer()? else {
            return Ok(None);
        };
        for v in (1..=current).rev() {
            if let Some(k) = self.read_version(v)? {
                if k.key_id() == id {
                    return Ok(Some(k));
                }
            }
        }
        Ok(None)
    }

    /// First-device enable: return the current key, generating version 1 when none exists.
    /// `Ok((key, true))` when this call generated it. Concurrent callers adopt the winner.
    pub fn create_if_absent(&self) -> Result<(DataKey, bool)> {
        self.create_at(1)
    }

    /// [`KeyManager::create_if_absent`] for a key that replaces one the owner gave up as lost.
    /// `above` is the highest version any stored record says it is sealed under: the new key
    /// starts the first line past it, and never below 129. A key this device holds is returned
    /// unchanged, as there.
    pub fn create_replacement(&self, above: u32) -> Result<(DataKey, bool)> {
        if above > HIGHEST_REPLACEABLE {
            return Err(Error::Invalid {
                what: "key version",
                reason: "a stored record names a version no key can have reached".into(),
            });
        }
        self.create_at(first_version(above.max(LINE)) + LINE)
    }

    fn create_at(&self, version: u32) -> Result<(DataKey, bool)> {
        if let Some(k) = self.current()? {
            return Ok((k, false));
        }
        // No pointer. An orphan of this version (an interrupted first enable) is adopted, never
        // replaced.
        let fresh = DataKey::generate(version)?;
        let created = self.write_version(&fresh, WriteIntent::CreateOnly)?;
        if !created && self.read_version(version)?.is_none() {
            return Err(Error::Corrupt);
        }
        // Pointer last, create-only: a concurrent first enable keeps the earlier pointer.
        let _ = self.store.put(
            &self.pointer_name(),
            &Secret::from_string(version.to_string()),
            WriteIntent::CreateOnly,
        )?;
        let key = self.current()?.ok_or(Error::Corrupt)?;
        let ours = created && key.key_id() == fresh.key_id();
        Ok((key, ours))
    }

    /// Rotation: generate version `current + 1`, store it, and make it current. Older versions
    /// stay until [`KeyManager::retire`], but [`crate::ZoneKeys`] opens records with them only until the
    /// sync runtime has sealed the store again under the new key. The account scope stays. Other
    /// devices do not hold the new key; approve each of them again with the transfer protocol.
    ///
    /// If version `current + 1` already exists (an interrupted or concurrent rotation) that key
    /// is adopted and made current instead of generating another.
    pub fn rotate(&self) -> Result<DataKey> {
        let current = self.require_current()?;
        let next = current
            .version()
            .checked_add(1)
            .ok_or_else(|| Error::Invalid {
                what: "key version",
                reason: "version counter exhausted".into(),
            })?;
        let fresh = DataKey::generate(next)?;
        let key = if self.write_version(&fresh, WriteIntent::CreateOnly)? {
            fresh
        } else {
            self.read_version(next)?.ok_or(Error::Corrupt)?
        };
        self.succeed(&current, next, Reseal::All)?;
        Ok(key)
    }

    /// Store a key received from another device (see [`crate::transfer`]).
    ///
    /// * Same key id as the current key: [`InstallOutcome::AlreadyCurrent`].
    /// * A higher version than the current key, or no current key: becomes current
    ///   ([`InstallOutcome::Advanced`]).
    /// * Anything else is [`Error::VersionConflict`] unless `replace` is set. `replace` is for the
    ///   reset path (the account was reset and the user confirmed it): every held version is
    ///   erased first, so no old key survives.
    pub fn install(&self, key: &DataKey, replace: bool) -> Result<InstallOutcome> {
        let current = match self.read_pointer()? {
            None => None,
            Some(v) => self.read_version(v)?,
        };
        if let Some(cur) = &current {
            if cur.key_id() == key.key_id() {
                return Ok(InstallOutcome::AlreadyCurrent);
            }
        }
        let advance = current.as_ref().is_none_or(|c| key.version() > c.version());
        if advance && !replace {
            if !self.write_version(key, WriteIntent::CreateOnly)? {
                // The slot is taken: fine only if it holds this very key.
                let held = self.read_version(key.version())?.ok_or(Error::Corrupt)?;
                if held.key_id() != key.key_id() {
                    return Err(Error::VersionConflict {
                        version: key.version(),
                    });
                }
            }
            if let Some(cur) = &current {
                if first_version(cur.version()) == first_version(key.version()) {
                    self.succeed(cur, key.version(), Reseal::Own)?;
                    return Ok(InstallOutcome::Advanced);
                }
                self.store.delete(&self.scope_name())?;
                self.resealed(cur.version())?;
            }
            self.write_pointer(key.version())?;
            return Ok(InstallOutcome::Advanced);
        }
        if !replace {
            return Err(Error::VersionConflict {
                version: key.version(),
            });
        }
        self.forget_all()?;
        self.write_version(key, WriteIntent::Replace)?;
        self.write_pointer(key.version())?;
        Ok(InstallOutcome::Replaced)
    }

    /// Erase an older version. The current version cannot be retired.
    pub fn retire(&self, version: u32) -> Result<bool> {
        if self.read_pointer()? == Some(version) {
            return Err(Error::Invalid {
                what: "key version",
                reason: "the current version cannot be retired".into(),
            });
        }
        Ok(self.store.delete(&self.version_name(version))?)
    }

    /// Sign-out or reset: erase every version and the pointer. Versions go first and the pointer
    /// last, so an interrupted call leaves a pointer without keys (reported as
    /// [`Error::Corrupt`], and repaired by calling this again), never keys without a pointer.
    pub fn forget_all(&self) -> Result<()> {
        if let Some(current) = self.read_pointer()? {
            for v in 1..=current {
                self.store.delete(&self.version_name(v))?;
                self.resealed(v)?;
            }
        }
        self.store.delete(&self.scope_name())?;
        self.store.delete(&self.pointer_name())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_backend::MemoryBackend;
    use rightkit_credentials::{Config, Namespace};
    use std::sync::Arc;

    fn manager(account: &str) -> KeyManager {
        let ns = Namespace::new("test.rightkit.sync-keys").unwrap();
        let store = Store::open(Config::new(ns).backend(Arc::new(MemoryBackend::new())));
        KeyManager::new(store, account).unwrap()
    }

    /// Two managers over one backend: two processes sharing one OS store.
    fn pair(account: &str) -> (KeyManager, KeyManager) {
        let ns = Namespace::new("test.rightkit.sync-keys").unwrap();
        let backend: Arc<MemoryBackend> = Arc::new(MemoryBackend::new());
        let a = Store::open(Config::new(ns.clone()).backend(backend.clone()));
        let b = Store::open(Config::new(ns).backend(backend));
        (
            KeyManager::new(a, account).unwrap(),
            KeyManager::new(b, account).unwrap(),
        )
    }

    fn acct(tag: &str) -> String {
        format!(
            "acct-{tag}-{}",
            hex_encode(&crate::util::random_array::<6>().unwrap())
        )
    }

    #[test]
    fn concurrent_first_enable_converges_on_one_key() {
        let (a, b) = pair(&acct("race"));
        let (ka, _) = a.create_if_absent().unwrap();
        let (kb, created) = b.create_if_absent().unwrap();
        assert!(!created);
        assert_eq!(ka.key_id(), kb.key_id());
    }

    #[test]
    fn rotate_without_a_key_is_not_enrolled() {
        assert_eq!(
            manager(&acct("norot")).rotate().unwrap_err(),
            Error::NotEnrolled
        );
    }

    #[test]
    fn rotation_adopts_an_interrupted_rotation() {
        let m = manager(&acct("orphan"));
        let (_k1, _) = m.create_if_absent().unwrap();
        // A rotation that wrote v2 but crashed before moving the pointer.
        let orphan = DataKey::generate(2).unwrap();
        assert!(m.write_version(&orphan, WriteIntent::CreateOnly).unwrap());
        let adopted = m.rotate().unwrap();
        assert_eq!(adopted.key_id(), orphan.key_id());
        assert_eq!(m.require_current().unwrap().key_id(), orphan.key_id());
    }

    #[test]
    fn pointer_without_key_is_corrupt_and_forget_all_repairs_it() {
        let m = manager(&acct("corrupt"));
        m.create_if_absent().unwrap();
        m.store.delete(&m.version_name(1)).unwrap();
        assert_eq!(m.current().unwrap_err(), Error::Corrupt);
        assert_eq!(m.create_if_absent().unwrap_err(), Error::Corrupt);
        m.forget_all().unwrap();
        assert!(!m.is_enrolled().unwrap());
        assert!(m.create_if_absent().unwrap().1);
    }

    #[test]
    fn malformed_stored_key_is_corrupt() {
        let m = manager(&acct("badhex"));
        m.create_if_absent().unwrap();
        m.store.set_str(&m.version_name(1), "not-hex").unwrap();
        assert_eq!(m.current().unwrap_err(), Error::Corrupt);
        m.store.set_str(&m.version_name(1), "00ff").unwrap();
        assert_eq!(m.current().unwrap_err(), Error::Corrupt);
    }

    #[test]
    fn what_is_left_to_seal_again_belongs_to_one_key_and_passes_to_the_next() {
        let m = manager(&acct("left"));
        m.create_if_absent().unwrap();
        assert_eq!(m.resealing().unwrap(), None);
        m.rotate().unwrap();
        assert_eq!(m.resealing().unwrap(), Some((2, Reseal::All)));
        // Given a newer key before the store was sealed again, it still has the whole store to do.
        m.install(&DataKey::generate(3).unwrap(), false).unwrap();
        assert_eq!(m.resealing().unwrap(), Some((3, Reseal::All)));
        m.resealed(2).unwrap();
        assert_eq!(m.resealing().unwrap(), Some((3, Reseal::All)));
        m.resealed(3).unwrap();
        m.install(&DataKey::generate(4).unwrap(), false).unwrap();
        assert_eq!(m.resealing().unwrap(), Some((4, Reseal::Own)));
    }
    #[test]
    fn install_advances_is_idempotent_and_refuses_conflicts() {
        let m = manager(&acct("install"));
        let k3 = DataKey::generate(3).unwrap();
        assert_eq!(m.install(&k3, false).unwrap(), InstallOutcome::Advanced);
        assert_eq!(m.require_current().unwrap().version(), 3);
        assert_eq!(
            m.install(&k3, false).unwrap(),
            InstallOutcome::AlreadyCurrent
        );
        // A different key at an older or equal version is refused without `replace`.
        let other = DataKey::generate(3).unwrap();
        assert_eq!(
            m.install(&other, false).unwrap_err(),
            Error::VersionConflict { version: 3 }
        );
        assert_eq!(m.require_current().unwrap().key_id(), k3.key_id());
        // A newer key advances and keeps the old one.
        let k4 = DataKey::generate(4).unwrap();
        assert_eq!(m.install(&k4, false).unwrap(), InstallOutcome::Advanced);
        assert!(m.get_version(3).unwrap().is_some());
    }

    #[test]
    fn a_replacement_key_stays_marked_across_a_restart_a_transfer_and_a_rotation() {
        let account = acct("replacement");
        let (first, restarted) = pair(&account);
        let (key, made) = first.create_replacement(0).unwrap();
        assert!(made);
        assert_eq!(key.version(), 129);
        assert_eq!(restarted.require_current().unwrap().version(), 129);

        // A paired computer: what it installs is what the approver sends, version and bytes.
        let paired = manager(&account);
        assert_eq!(
            paired.install(&key, false).unwrap(),
            InstallOutcome::Advanced
        );
        assert_eq!(paired.rotate().unwrap().version(), 130);
        assert!(paired.get_version(2).unwrap().is_none());

        // A key already held is never replaced.
        let held = manager(&acct("held"));
        held.create_if_absent().unwrap();
        let (kept, made) = held.create_replacement(0).unwrap();
        assert!(!made);
        assert_eq!(kept.version(), 1);
    }

    #[test]
    fn a_second_replacement_starts_above_the_rotated_first_one() {
        let first = manager(&acct("replaced-once"));
        assert_eq!(first.create_replacement(1).unwrap().0.version(), 129);
        assert_eq!(first.rotate().unwrap().version(), 130);
        // That one is lost as well, with records sealed under 130.
        let second = manager(&acct("replaced-twice"));
        let (key, made) = second.create_replacement(130).unwrap();
        assert!(made);
        assert_eq!(key.version(), 257);
        // Above 255 the version still crosses a transfer whole.
        let paired = manager(&acct("replaced-twice"));
        assert_eq!(
            paired.install(&key, false).unwrap(),
            InstallOutcome::Advanced
        );
        assert_eq!(paired.require_current().unwrap().version(), 257);
        for (above, start) in [(128, 129), (129, 257), (256, 257), (257, 385)] {
            let next = manager(&acct("line-edge"));
            assert_eq!(next.create_replacement(above).unwrap().0.version(), start);
        }
        assert_eq!(
            [1, 128, 129, 256, 257].map(first_version),
            [1, 1, 129, 129, 257]
        );
        let none = manager(&acct("forged-header"));
        assert!(none.create_replacement(u32::MAX).is_err());
        assert!(!none.is_enrolled().unwrap());
    }

    #[test]
    fn bad_account_ids_are_rejected() {
        let ns = Namespace::new("test.rightkit.sync-keys").unwrap();
        let store = Store::open(Config::new(ns).backend(Arc::new(MemoryBackend::new())));
        assert!(KeyManager::new(store.clone(), "").is_err());
        assert!(KeyManager::new(store, "a\nb").is_err());
    }
}
