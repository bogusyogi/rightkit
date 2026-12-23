//! [`PeerTrust`] over the device link's paired-device registry: only an active record is a peer,
//! an introduction can add a device but never revive a revoked one, and a revocation strips the
//! record's grants.

use std::path::PathBuf;

use rightkit_device_link_core::{
    DEVICE_LINK_SCHEMA_VERSION, DevicePlatform, DeviceRef, PairedDevice, PairedState,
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
    fn peer(&self, endpoint: &[u8; 32]) -> Option<PeerInfo> {
        let key = hex(endpoint);
        let registry = self.store.load().ok()?;
        registry
            .devices
            .iter()
            .find(|d| d.is_active() && d.public_key == key)
            .and_then(Self::info)
    }

    fn peer_by_device(&self, device_id: &str) -> Option<PeerInfo> {
        let registry = self.store.load().ok()?;
        registry
            .devices
            .iter()
            .find(|d| d.is_active() && d.device.device_id == device_id)
            .and_then(Self::info)
    }

    fn members(&self) -> Vec<PeerInfo> {
        self.store
            .load()
            .map(|registry| {
                registry
                    .devices
                    .iter()
                    .filter(|d| d.is_active())
                    .filter_map(Self::info)
                    .collect()
            })
            .unwrap_or_default()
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
