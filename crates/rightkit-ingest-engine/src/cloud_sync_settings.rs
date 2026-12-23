//! `cloud_sync_settings` (#27) — local files beside the sync engine; moved from
//! the shell's `cloud_sync::ledger`.
//!
//! The sync bookkeeping itself (change token, tombstones, remote versions,
//! offline queue, request extras) is `rightkit-sync`'s own `Ledger`, persisted
//! in [`ENGINE_LEDGER_FILE_NAME`]. This module keeps only what is the app's:
//!
//! * `icloud-sync.json` ([`SyncSettings`]) — the on/off consent toggle plus this
//!   Mac's device identity, unchanged.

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_host::install_test_host;

    #[test]
    fn first_load_is_off_and_persists_a_stable_identity() {
        install_test_host();
        let dir = tempfile::tempdir().unwrap();
        let first = SyncSettings::load(dir.path());
        assert!(!first.enabled, "sync is off until the user turns it on");
        assert!(!first.device_id.is_empty() && !first.device_name.is_empty());
        let again = SyncSettings::load(dir.path());
        assert_eq!(again.device_id, first.device_id);
        assert_eq!(again.device_name, first.device_name);
    }

    #[test]
    fn saved_toggle_survives_a_reload() {
        install_test_host();
        let dir = tempfile::tempdir().unwrap();
        let mut settings = SyncSettings::load(dir.path());
        settings.enabled = true;
        settings.save(dir.path());
        assert!(SyncSettings::load(dir.path()).enabled);
        assert!(dir.path().join(settings_file_name()).is_file());
    }

    #[test]
    fn a_save_replaces_the_file_whole() {
        install_test_host();
        let dir = tempfile::tempdir().unwrap();
        let mut settings = SyncSettings::load(dir.path());
        settings.device_name = "first".into();
        settings.save(dir.path());
        settings.device_name = "second".into();
        settings.save(dir.path());
        let text = std::fs::read_to_string(dir.path().join(settings_file_name())).unwrap();
        assert!(text.contains("second") && !text.contains("first"));
        assert_eq!(SyncSettings::load(dir.path()).device_name, "second");
    }

    #[test]
    fn unreadable_settings_fall_back_to_off_with_a_new_identity() {
        install_test_host();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(settings_file_name()), b"{not json").unwrap();
        let settings = SyncSettings::load(dir.path());
        assert!(!settings.enabled);
        assert!(!settings.device_id.is_empty());
    }

    #[test]
    fn wire_names_are_camel_case() {
        let json = serde_json::to_value(SyncSettings {
            enabled: true,
            device_id: "d".into(),
            device_name: "n".into(),
        })
        .unwrap();
        assert_eq!(json["deviceId"], "d");
        assert_eq!(json["deviceName"], "n");
    }
}
