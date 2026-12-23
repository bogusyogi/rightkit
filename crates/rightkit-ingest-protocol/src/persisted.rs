//! The one reader of the shell-written flat `settings.json`, shared by the
//! Tauri shell and the engine's headless paths so both interpret the same file
//! the same way. Read-only: it never locks, renames, writes, or creates a
//! backup, so the second process leaves no side effects.

use std::path::Path;

use rightkit_app_settings::{read_with_options, FileFormat, ReadOptions};
use serde_json::Value;

use crate::Settings;

/// Read persisted settings from `path`, using `defaults` for everything the
/// file cannot supply. Each caller passes its own defaults (the shell's
/// environment-derived ones, the engine's standalone or workspace ones).
///
/// Policy (identical for every caller), all provided by
/// `rightkit_app_settings::read_with_options` (rightkit-app-settings 0.3.0, store.rs):
/// - Missing file, unreadable file, non-flat (envelope) file, or JSON that does
///   not parse with no usable `.bak`: `defaults`.
/// - Main file missing or unparseable but `settings.json.bak` valid: the `.bak`
///   values (this is the crate's recovery order).
/// - A required field that is missing, or any field with the wrong type: that
///   field alone takes its value from `defaults`; every other persisted field
///   is kept. An optional field the file merely omits stays unset
///   (`fill_optional(false)`).
/// - Keys `Settings` does not declare are ignored here and left on disk.
pub fn read_persisted_settings(path: &Path, defaults: &Settings) -> Settings {
    let Ok(defaults_value) = serde_json::to_value(defaults) else {
        return defaults.clone();
    };
    if !matches!(defaults_value, Value::Object(_)) {
        return defaults.clone();
    }
    read_with_options::<Settings>(
        path,
        &defaults_value,
        ReadOptions::new(FileFormat::Flat).fill_optional(false),
    )
    .unwrap_or_else(|_| defaults.clone())
}

/// The settings a flat file's committed values describe, decoded from ONE owner read
/// (`SettingsBackend::load`, whose `Stored` carries the values and their revision together), so
/// a caller can pair them with that revision exactly.
///
/// Same policy as [`read_persisted_settings`]: required fields (`output_dir`, `keep_media`)
/// missing or invalid take their value from `defaults`; any other field with the wrong type is
/// dropped alone; every field the file omits stays unset or at its serde default; keys `Settings`
/// does not declare are ignored.
pub fn settings_from_values(
    values: &serde_json::Map<String, Value>,
    defaults: &Settings,
) -> Settings {
    let Ok(Value::Object(default_object)) = serde_json::to_value(defaults) else {
        return defaults.clone();
    };
    let mut merged = serde_json::Map::new();
    for required in ["output_dir", "keep_media"] {
        if let Some(value) = default_object.get(required) {
            merged.insert(required.to_string(), value.clone());
        }
    }
    for (key, value) in values {
        let previous = merged.insert(key.clone(), value.clone());
        if serde_json::from_value::<Settings>(Value::Object(merged.clone())).is_err() {
            // This field does not fit: keep what was there before it.
            match previous {
                Some(previous) => merged.insert(key.clone(), previous),
                None => merged.remove(key),
            };
        }
    }
    serde_json::from_value(Value::Object(merged)).unwrap_or_else(|_| defaults.clone())
}
