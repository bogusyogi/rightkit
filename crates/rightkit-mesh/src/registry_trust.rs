//! [`PeerTrust`] over the device link's paired-device registry: only an active record is a peer,
//! an introduction can add a device but never revive a revoked one, and a revocation strips the
//! record's grants.

use std::path::PathBuf;

use rightkit_device_link_core::{
    DEVICE_LINK_SCHEMA_VERSION, DevicePlatform, DeviceRef, PairedDevice, PairedState, Registry,
    RegistryStore, device_id_for_key,
};
use rightkit_device_link_types::DEVICE_REF_SCHEMA_VERSION;
use rightkit_fs::digest::hex;

use crate::circle::Introduction;
use crate::error::MeshError;
use crate::identity::{IntroOutcome, PeerInfo, PeerTrust};

fn unhex<const N: usize>(text: &str) -> Result<[u8; N], MeshError> {
    let canonical =
        text.len() == N * 2 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !canonical {
        return Err(MeshError::Malformed("hex"));
    }
    rightkit_fs::digest::unhex(text)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(MeshError::Malformed("hex"))
}

#[derive(Clone, Debug)]
pub struct RegistryTrust {
    store: RegistryStore,
}

impl RegistryTrust {
    pub fn new(registry_path: PathBuf) -> Self {
        Self {
            store: RegistryStore::new(registry_path),
        }
    }

    fn registry(&self) -> Result<Registry, MeshError> {
        self.store
            .load()
            .map_err(|e| MeshError::Store(e.to_string()))
    }

    /// The active paired devices and the ids of the revoked ones, from one read of the registry. A
    /// device in neither list, such as a lapsed guest, is only not there now.
    pub fn members_and_ended(&self) -> Result<(Vec<PeerInfo>, Vec<String>), MeshError> {
        let registry = self.registry()?;
        let active = registry.devices.iter().filter(|d| d.is_active());
        let ended = registry.devices.iter().filter(|d| !d.is_unrevoked());
        Ok((
            active.filter_map(Self::info).collect(),
            ended.map(|d| d.device.device_id.clone()).collect(),
        ))
    }

    fn info(record: &PairedDevice) -> Option<PeerInfo> {
        let endpoint = unhex::<32>(&record.public_key).ok()?;
        let platform = serde_json::to_value(record.device.platform)
            .ok()?
            .as_str()?
            .to_string();
        Some(PeerInfo {
            endpoint,
            device_id: record.device.device_id.clone(),
            platform,
            display_name: record.device.display_name.clone(),
            guest: record.is_guest(),
        })
    }
}

impl PeerTrust for RegistryTrust {
    fn peer(&self, endpoint: &[u8; 32]) -> Result<Option<PeerInfo>, MeshError> {
        let key = hex(endpoint);
        Ok(self
            .registry()?
            .devices
            .iter()
            .find(|d| d.is_active() && d.public_key == key)
            .and_then(Self::info))
    }

    fn peer_by_device(&self, device_id: &str) -> Result<Option<PeerInfo>, MeshError> {
        Ok(self
            .registry()?
            .devices
            .iter()
            .find(|d| d.is_active() && d.device.device_id == device_id)
            .and_then(Self::info))
    }

    fn members(&self) -> Result<Vec<PeerInfo>, MeshError> {
        Ok(self
            .registry()?
            .devices
            .iter()
            .filter(|d| d.is_active())
            .filter_map(Self::info)
            .collect())
    }

    fn is_revoked(&self, endpoint: &[u8; 32]) -> Result<bool, MeshError> {
        let key = hex(endpoint);
        let registry = self.registry()?;
        let mut records = registry
            .devices
            .iter()
            .filter(|d| d.public_key == key)
            .peekable();
        Ok(records.peek().is_some() && records.all(|d| !d.is_unrevoked()))
    }

    fn apply_introduction(
        &self,
        _from: &PeerInfo,
        introduction: &Introduction,
    ) -> Result<IntroOutcome, MeshError> {
        let key = unhex::<32>(&introduction.endpoint)?;
        if device_id_for_key(&key) != introduction.device_id {
            return Err(MeshError::Malformed(
                "device id does not derive from the key",
            ));
        }
        let platform: DevicePlatform =
            serde_json::from_value(serde_json::Value::String(introduction.platform.clone()))
                .map_err(|_| MeshError::Malformed("platform the registry cannot hold yet"))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.store
            .update(|registry| {
                if let Some(existing) = registry.get(&introduction.device_id) {
                    return Ok(if existing.is_unrevoked() {
                        IntroOutcome::AlreadyMember
                    } else {
                        IntroOutcome::Revoked
                    });
                }
                registry.devices.push(PairedDevice {
                    schema_version: DEVICE_LINK_SCHEMA_VERSION,
                    pairing_id: format!(
                        "intro:{}:{}",
                        introduction.pairing_id, introduction.device_id
                    ),
                    device: DeviceRef {
                        schema_version: DEVICE_REF_SCHEMA_VERSION,
                        device_id: introduction.device_id.clone(),
                        platform,
                        display_name: introduction.display_name.clone(),
                    },
                    public_key: introduction.endpoint.clone(),
                    paired_at_ms: now,
                    revision: 1,
                    state: PairedState::Active,
                    grants: Vec::new(),
                    grants_expire_at_ms: None,
                    manage_peers: false,
                    admit: false,
                    admit_check_key: None,
                    endorsement: None,
                    grant_pair: None,
                    pairing_check: None,
                    guest: None,
                    admit_denied: false,
                    transport_id: None,
                    confirmed_ms: Some(0),
                    peer_tls_pin: None,
                    peer_link_port: None,
                    introduced_by: Some(introduction.introduced_by.clone()),
                    introduction_id: None,
                    relay: None,
                    role: Default::default(),
                });
                Ok(IntroOutcome::Added)
            })
            .map_err(|e| MeshError::Store(e.to_string()))
    }

    fn apply_revoke(
        &self,
        from: &PeerInfo,
        target_device_id: &str,
        now_ms: u64,
    ) -> Result<(), MeshError> {
        self.store
            .update(|registry| {
                let found = registry
                    .devices
                    .iter_mut()
                    .find(|d| d.device.device_id == target_device_id);
                if let Some(record) = found.filter(|record| record.is_unrevoked()) {
                    record.state = PairedState::Revoked {
                        at_ms: now_ms,
                        by: from.device_id.clone(),
                    };
                    record.grants.clear();
                    record.grants_expire_at_ms = None;
                    record.manage_peers = false;
                    record.revision += 1;
                }
                Ok(())
            })
            .map_err(|e| MeshError::Store(e.to_string()))
    }
}

/// Registry files for the tests of everything that reads trust.
#[cfg(test)]
pub(crate) mod faults {
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};

    use serde_json::json;

    use super::*;

    pub(crate) const PAIRED: [u8; 32] = [1; 32];
    pub(crate) const REVOKED: [u8; 32] = [2; 32];
    pub(crate) const UNKNOWN: [u8; 32] = [3; 32];

    pub(crate) const FAULTS: [&str; 3] = ["broken", "missing", "half-written"];

    /// A folder with a registry that holds [`PAIRED`] and [`REVOKED`].
    pub(crate) fn registry() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rk-mesh-trust-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("registry.json");
        RegistryStore::new(path.clone())
            .update(|registry| {
                registry.devices.push(record(&PAIRED, PairedState::Active));
                registry.devices.push(record(
                    &REVOKED,
                    PairedState::Revoked {
                        at_ms: 1,
                        by: "local".to_string(),
                    },
                ));
                Ok(())
            })
            .unwrap();
        path
    }

    fn record(key: &[u8; 32], state: PairedState) -> PairedDevice {
        let device_id = device_id_for_key(key);
        serde_json::from_value(json!({
            "schema_version": 1,
            "pairing_id": format!("pairing-{device_id}"),
            "device": DeviceRef {
                schema_version: DEVICE_REF_SCHEMA_VERSION,
                device_id,
                platform: DevicePlatform::Linux,
                display_name: None,
            },
            "public_key": hex(key),
            "paired_at_ms": 1,
            "revision": 1,
            "state": state,
            "grants": [],
            "grants_expire_at_ms": null,
            "manage_peers": false,
        }))
        .unwrap()
    }

    pub(crate) fn damage(path: &Path, fault: &str) {
        match fault {
            "broken" => std::fs::write(path, b"not a registry").unwrap(),
            "missing" => std::fs::remove_file(path).unwrap(),
            _ => {
                let whole = std::fs::read(path).unwrap();
                std::fs::write(path, &whole[..whole.len() / 2]).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::faults::{FAULTS, PAIRED, REVOKED, UNKNOWN, damage, registry};
    use super::*;

    #[test]
    fn a_readable_registry_answers_for_active_revoked_and_unknown_keys() {
        let trust = RegistryTrust::new(registry());
        assert_eq!(trust.members().unwrap().len(), 1);
        let (members, ended) = trust.members_and_ended().unwrap();
        assert_eq!((members.len(), ended.len()), (1, 1));
        assert!(trust.peer(&PAIRED).unwrap().is_some());
        assert!(trust.peer(&REVOKED).unwrap().is_none());
        assert!(trust.peer(&UNKNOWN).unwrap().is_none());
        assert!(!trust.is_revoked(&PAIRED).unwrap());
        assert!(trust.is_revoked(&REVOKED).unwrap());
        assert!(!trust.is_revoked(&UNKNOWN).unwrap());
    }

    #[test]
    fn an_unreadable_registry_is_an_error_and_never_no_devices() {
        for fault in FAULTS {
            let path = registry();
            let trust = RegistryTrust::new(path.clone());
            damage(&path, fault);
            assert!(trust.members().is_err(), "{fault}");
            assert!(trust.peer(&PAIRED).is_err(), "{fault}");
            assert!(
                trust.peer_by_device(&device_id_for_key(&PAIRED)).is_err(),
                "{fault}"
            );
            assert!(trust.is_revoked(&REVOKED).is_err(), "{fault}");
        }
    }
}
