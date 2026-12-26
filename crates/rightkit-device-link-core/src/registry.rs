//! The paired-device registry file.
//!
//! The record types live in `rightkit-device-link-types` and are re-exported here. The registry
//! holds public keys, grants and state only; there is no secret in it. Every change is a
//! read-modify-write under an exclusive file lock (`registry.lock` beside the file), so two
//! processes writing at once keep both updates. Every authorization re-reads the file, so a
//! revocation made by another process (the CLI, a UI) takes effect on the next request.
//!
//! A small marker file beside the registry (`<file>.present`) says that a registry was kept here. With
//! it, a missing registry is a loss and an error; without it, a first start. Forgetting every device
//! on purpose goes through [`RegistryStore::reset`], which removes both.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use rightkit_device_link_types::registry::{
    GUEST_IDLE_MS, GUEST_LEASE_DEFAULT_MS, GUEST_LEASE_MAX_MS, GUEST_REFUSED, GUEST_SEEN_WRITE_MS,
    GuestPass, MemberRole, PairedDevice, PairedState, REGISTRY_SCHEMA_VERSION, RedeemedPairing,
    Registry,
};

use super::{DEVICE_LINK_SCHEMA_VERSION, LinkError};

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The registry file. Owner-only, replaced atomically and durably.
#[derive(Clone, Debug)]
pub struct RegistryStore {
    path: PathBuf,
}

impl RegistryStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Where no registry was ever kept, this is an empty registry. A registry that was kept and is
    /// gone, an unreadable file and an unknown version are errors: guessing could drop a revocation.
    pub fn load(&self) -> Result<Registry, LinkError> {
        let Some(registry) = self.read()? else {
            return Ok(Registry::default());
        };
        self.adopt();
        Ok(registry)
    }

    /// The stored registry; `None` where none was ever kept.
    fn read(&self) -> Result<Option<Registry>, LinkError> {
        let mut found = read_file(&self.path)?;
        if found.is_none() && self.is_marked()? {
            // Another process may have written the first registry between the two looks.
            found = read_file(&self.path)?;
            if found.is_none() {
                return Err(LinkError::Store(
                    "the device registry was kept here and is gone".to_string(),
                ));
            }
        }
        let Some(bytes) = found else {
            return Ok(None);
        };
        let registry: Registry =
            serde_json::from_slice(&bytes).map_err(|e| LinkError::Store(e.to_string()))?;
        if registry.schema_version != REGISTRY_SCHEMA_VERSION {
            return Err(LinkError::SchemaVersion(registry.schema_version));
        }
        if registry
            .devices
            .iter()
            .any(|d| d.schema_version == 0 || d.schema_version > DEVICE_LINK_SCHEMA_VERSION)
        {
            return Err(LinkError::Store("unknown record version".to_string()));
        }
        Ok(Some(registry))
    }

    fn marker(&self) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(".present");
        PathBuf::from(name)
    }

    fn is_marked(&self) -> Result<bool, LinkError> {
        self.marker()
            .try_exists()
            .map_err(|e| LinkError::Store(e.to_string()))
    }

    fn mark(&self) -> Result<(), LinkError> {
        if self.is_marked()? {
            return Ok(());
        }
        write_file(&self.marker(), b"1\n")
    }

    /// Mark a registry written before the marker existed. Best effort and under the write lock, so it
    /// cannot put a marker back behind a reset; when it cannot, the next load or update does it.
    fn adopt(&self) {
        if self.is_marked().unwrap_or(true) {
            return;
        }
        if let Ok(_lock) = self.lock(Duration::ZERO)
            && self.path.exists()
        {
            let _ = self.mark();
        }
    }

    /// Forget every device on purpose: the next load is an empty registry, not a lost one. The marker
    /// goes first, so a crash in between leaves the registry whole; call it again then.
    pub fn reset(&self) -> Result<(), LinkError> {
        let _lock = self.lock(LOCK_WAIT)?;
        for path in [&self.marker(), &self.path] {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(LinkError::Store(e.to_string()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn lock(&self, timeout: Duration) -> Result<rightkit_fs::FileLock, LinkError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| LinkError::Store(e.to_string()))?;
        }
        let options = rightkit_fs::LockOptions {
            timeout,
            poll: Duration::from_millis(20),
            label: "device-registry".into(),
        };
        rightkit_fs::FileLock::acquire(&self.path.with_extension("lock"), &options).map_err(|e| {
            match e {
                rightkit_fs::FsError::Locked { .. } | rightkit_fs::FsError::LockTimeout { .. } => {
                    LinkError::Store("the registry is busy in another process".to_string())
                }
                other => LinkError::Store(other.to_string()),
            }
        })
    }

    /// A guest's successful call: renews its idle window and "last seen" in the host app > Guests.
    /// Reads first and writes only when the stored time is older than `GUEST_SEEN_WRITE_MS`, so a
    /// busy guest costs one read per call and one write every five minutes. A pending, revoked or
    /// unknown record is left alone. Returns whether a write happened.
    pub fn note_guest_seen(&self, device_id: &str) -> bool {
        let now = now_ms();
        let stale = self.load().is_ok_and(|registry| {
            registry.devices.iter().any(|d| {
                d.device.device_id == device_id
                    && d.is_unrevoked()
                    && d.guest
                        .as_ref()
                        .is_some_and(|g| g.admits(now) && g.seen_is_stale(now))
            })
        });
        if !stale {
            return false;
        }
        self.update(|registry| {
            if let Some(pass) = registry
                .devices
                .iter_mut()
                .find(|d| d.device.device_id == device_id && d.is_unrevoked())
                .and_then(|d| d.guest.as_mut())
            {
                pass.last_seen_ms = Some(now);
            }
            Ok(())
        })
        .is_ok()
    }

    /// Read, change and write the registry under an exclusive file lock shared by every process
    /// that writes it. Bumps the registry revision on success; a refused change writes nothing.
    /// A lock that stays busy for three seconds is an error, never a write without the lock.
    pub fn update<R>(
        &self,
        change: impl FnOnce(&mut Registry) -> Result<R, LinkError>,
    ) -> Result<R, LinkError> {
        let _lock = self.lock(LOCK_WAIT)?;
        let stored = self.read()?;
        let first = stored.is_none();
        let mut registry = stored.unwrap_or_default();
        let out = change(&mut registry)?;
        registry.revision += 1;
        self.save(&registry, first)?;
        Ok(out)
    }

    /// A marker without a registry reads as a loss, so the first registry is written before its marker.
    /// If that marker then fails, the change still stands and the next load marks it.
    fn save(&self, registry: &Registry, first: bool) -> Result<(), LinkError> {
        let bytes =
            serde_json::to_vec_pretty(registry).map_err(|e| LinkError::Store(e.to_string()))?;
        if first {
            write_file(&self.path, &bytes)?;
            let _ = self.mark();
            return Ok(());
        }
        self.mark()?;
        write_file(&self.path, &bytes)
    }
}

const LOCK_WAIT: Duration = Duration::from_secs(3);

fn read_file(path: &Path) -> Result<Option<Vec<u8>>, LinkError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(LinkError::Store(e.to_string())),
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), LinkError> {
    rightkit_fs::atomic_write_with_options(
        path,
        rightkit_fs::AtomicWriteOptions {
            privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
            ..Default::default()
        },
        |file| std::io::Write::write_all(file, bytes),
    )
    .map_err(|e| LinkError::Store(e.to_string()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::test_support::{identity, parsed, record, temp_dir};

    fn paired() -> RegistryStore {
        let store = RegistryStore::new(temp_dir().join("registry.json"));
        store
            .update(|registry| {
                registry
                    .devices
                    .push(parsed(&record(&identity(1), json!({}))));
                Ok(())
            })
            .unwrap();
        store
    }

    #[test]
    fn a_first_start_is_empty_and_stays_so() {
        let store = RegistryStore::new(temp_dir().join("registry.json"));
        assert!(store.load().unwrap().devices.is_empty());
        assert!(store.load().unwrap().devices.is_empty());
    }

    #[test]
    fn a_lock_that_cannot_be_taken_is_not_reported_as_busy() {
        let store = RegistryStore::new(temp_dir().join("registry.json"));
        std::fs::create_dir_all(store.path.with_extension("lock")).unwrap();
        let message = match store.update(|_| Ok(())) {
            Err(LinkError::Store(message)) => message,
            _ => panic!("the update did not fail on the lock"),
        };
        assert!(!message.contains("busy"), "{message}");
    }

    #[test]
    fn a_registry_that_is_gone_is_an_error_and_is_not_written_over() {
        let store = paired();
        std::fs::remove_file(&store.path).unwrap();
        assert!(store.load().is_err());
        assert!(store.update(|_| Ok(())).is_err());
        assert!(!store.path.exists());
    }

    #[test]
    fn a_broken_or_half_written_registry_is_an_error_and_is_not_written_over() {
        let store = paired();
        let whole = std::fs::read(&store.path).unwrap();
        for bytes in [&b"not a registry"[..], &whole[..whole.len() / 2], &b""[..]] {
            std::fs::write(&store.path, bytes).unwrap();
            assert!(store.load().is_err());
            assert!(store.update(|_| Ok(())).is_err());
            assert_eq!(std::fs::read(&store.path).unwrap(), bytes);
        }
    }

    #[test]
    fn a_registry_from_before_the_marker_loads_and_is_marked() {
        let store = paired();
        std::fs::remove_file(store.marker()).unwrap();
        assert_eq!(store.load().unwrap().devices.len(), 1);
        assert!(store.marker().exists());
        std::fs::remove_file(&store.path).unwrap();
        assert!(store.load().is_err());
    }

    #[test]
    fn an_update_keeps_and_marks_a_registry_from_before_the_marker() {
        let store = paired();
        std::fs::remove_file(store.marker()).unwrap();
        store.update(|_| Ok(())).unwrap();
        assert!(store.marker().exists());
        assert_eq!(store.load().unwrap().devices.len(), 1);
    }

    #[test]
    fn a_reset_is_a_first_start_even_after_a_loss() {
        for lost in [false, true] {
            let store = paired();
            if lost {
                std::fs::remove_file(&store.path).unwrap();
            }
            store.reset().unwrap();
            assert!(store.load().unwrap().devices.is_empty());
            store.update(|_| Ok(())).unwrap();
            assert_eq!(store.load().unwrap().revision, 1);
        }
    }
}
