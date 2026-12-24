//! The settings document's store options and its saved changes (feature `settings-store`). The
//! host owns the file, the schema namespace, the open bounds and the handle.
//!
//! Moved from HeardRight `settings.rs` and `store_options.rs`.

use rightkit_app_settings::{FileFormat, QuarantineName, Schema, StoreHandle, StoreOptions};
use rightkit_transcript_library::history::HistoryRetention;
use serde_json::Value;

use super::{apply_patch_to, migrate, SettingsBlob, CURRENT_SCHEMA_VERSION};

/// `SettingsBlob::default()` after [`migrate`]: what a missing or unreadable file means.
pub fn default_blob() -> SettingsBlob {
    rightkit_app_settings::migrated_default::<SettingsBlob>(migrate)
}

/// The store options of the settings document under the host's schema `namespace`.
pub fn store_options(namespace: &str) -> StoreOptions {
    StoreOptions::new(Schema::new(namespace, CURRENT_SCHEMA_VERSION))
        .format(FileFormat::Flat)
        .trailing_newline(true)
        .quarantine_name(QuarantineName::Fixed(".corrupt".to_string()))
        .defaults_provider(|| serde_json::to_value(default_blob()).unwrap_or(Value::Null))
        .typed_flat_migration::<SettingsBlob>(migrate)
}

/// The saved changes of the settings document. Each one is a single cross-process transaction.
pub trait DictationSettingsWrites {
    /// Apply a renderer patch ([`apply_patch_to`]) and answer the saved document with its
    /// revision. With `expected`, a stale revision is refused.
    fn apply_patch_at(
        &self,
        patch: &Value,
        expected: Option<u64>,
    ) -> Result<(SettingsBlob, u64), String>;

    /// [`SettingsBlob::claim_screenshot_prompt`], saved.
    fn claim_screenshot_prompt(&self) -> Result<bool, String>;

    /// [`SettingsBlob::claim_cancel_hint`], saved.
    fn claim_cancel_hint(&self) -> Result<bool, String>;

    fn set_history_retention(&self, value: HistoryRetention) -> Result<(), String>;
}

impl DictationSettingsWrites for StoreHandle<SettingsBlob> {
    fn apply_patch_at(
        &self,
        patch: &Value,
        expected: Option<u64>,
    ) -> Result<(SettingsBlob, u64), String> {
        self.edit_at(expected, |blob| apply_patch_to(blob, patch))
    }

    fn claim_screenshot_prompt(&self) -> Result<bool, String> {
        self.transact(|blob| Ok(blob.claim_screenshot_prompt()))
    }

    fn claim_cancel_hint(&self) -> Result<bool, String> {
        self.transact(|blob| Ok(blob.claim_cancel_hint()))
    }

    fn set_history_retention(&self, value: HistoryRetention) -> Result<(), String> {
        self.transact(|blob| {
            blob.history_retention = Some(value);
            Ok(())
        })
    }
}
