use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::identity::DeviceIdentity;
use crate::link::{DeviceLink, ReplayStore};
use crate::registry::{PairedDevice, RegistryStore};
use crate::{DevicePlatform, relay_admit};

pub fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-link-{}", relay_admit::nonce().unwrap()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn identity(seed: u8) -> DeviceIdentity {
    DeviceIdentity::from_seed(&[seed; 32], DevicePlatform::Linux, None).unwrap()
}

/// A registry record for `peer`; `extra` overrides or adds fields.
pub fn record(peer: &DeviceIdentity, extra: Value) -> Value {
    let mut record = json!({
        "schema_version": 1,
        "pairing_id": format!("pairing-{}", peer.device_id()),
        "device": peer.device(),
        "public_key": peer.public_key_hex(),
        "paired_at_ms": 1,
        "revision": 1,
        "state": { "state": "active" },
        "grants": ["reversible"],
        "grants_expire_at_ms": null,
        "manage_peers": false,
    });
    for (key, value) in extra.as_object().unwrap() {
        record[key] = value.clone();
    }
    record
}

pub fn parsed(record: &Value) -> PairedDevice {
    serde_json::from_value(record.clone()).unwrap()
}

pub fn link(
    dir: &Path,
    own: DeviceIdentity,
    records: &[Value],
    replay: Arc<dyn ReplayStore>,
) -> DeviceLink {
    let path = dir.join("registry.json");
    let registry = json!({ "schema_version": 1, "revision": 1, "devices": records });
    std::fs::write(&path, serde_json::to_vec(&registry).unwrap()).unwrap();
    DeviceLink::new(own, RegistryStore::new(path), replay)
}
