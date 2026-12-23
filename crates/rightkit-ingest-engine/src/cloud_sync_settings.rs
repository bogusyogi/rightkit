//! `cloud_sync_settings` (#27) — local files beside the sync engine; moved from
//! the shell's `cloud_sync::ledger`.
//!
//! The sync bookkeeping itself (change token, tombstones, remote versions,
//! offline queue, request extras) is `rightkit-sync`'s own `Ledger`, persisted
//! in [`ENGINE_LEDGER_FILE_NAME`]. This module keeps only what is the app's:
//!
//! * `icloud-sync.json` ([`SyncSettings`]) — the on/off consent toggle plus this
//!   Mac's device identity, unchanged. The shell's `pro_bridge` reads
//!   [`settings_file_name`] to tell "no local choice yet" from "chose off".

use std::path::Path;

use serde::{Deserialize, Serialize};

/// `rightkit-sync`'s ledger document.
pub const ENGINE_LEDGER_FILE_NAME: &str = "icloud-sync-engine-ledger.json";

/// The host's file name for [`SyncSettings`].
pub fn settings_file_name() -> &'static str {
    rightkit_ingest_protocol::host::host().cloud.settings_file
}

/// On/off + identity, kept separate from the ledger so the sync state can be
/// thrown away without losing the user's toggle or this Mac's device id.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSettings {
    pub enabled: bool,
    /// This Mac's CloudKit `Device` id — stable across relaunch.
    pub device_id: String,
    /// Human-readable name shown on the iPhone ("Studio Mac").
    pub device_name: String,
}

impl SyncSettings {
    pub fn load(dir: &Path) -> Self {
        let url = dir.join(settings_file_name());
        if let Ok(bytes) = std::fs::read(&url) {
            if let Ok(settings) = serde_json::from_slice::<SyncSettings>(&bytes) {
                return settings;
            }
        }
        let settings = Self {
            enabled: false,
            device_id: crate::cloud_sync_schema::new_id(),
            device_name: host_name(),
        };
        settings.save(dir);
        settings
    }

    pub fn save(&self, dir: &Path) {
        let _ = std::fs::create_dir_all(dir);
        let url = dir.join(settings_file_name());
        if let Ok(data) = serde_json::to_vec_pretty(self) {
            // Atomic replace through the RightKit owner; a failed save keeps the old file.
            let _ = rightkit_fs::atomic_write(&url, &data);
        }
    }
}

fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            rightkit_ingest_protocol::host::host()
                .cloud
                .default_device_name
                .to_string()
        })
}
