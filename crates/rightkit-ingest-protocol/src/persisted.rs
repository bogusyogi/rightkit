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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn scratch_dir() -> std::path::PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ingest-persisted-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn defaults() -> Settings {
        Settings {
            output_dir: "/default/out".into(),
            keep_media: true,
            ..Settings::default()
        }
    }

    #[test]
    fn values_decode_like_the_file_reader_without_a_second_read() {
        let values = match serde_json::json!({
            "output_dir": "/mine",
            "keep_media": "yes",
            "unknown_key": 1
        }) {
            Value::Object(map) => map,
            _ => unreachable!(),
        };
        let got = settings_from_values(&values, &defaults());
        assert_eq!(got.output_dir, "/mine", "a valid field is kept");
        assert!(
            got.keep_media,
            "an invalid required field takes the default"
        );
        assert_eq!(
            got.downloads_dir, None,
            "an omitted optional field stays unset"
        );

        let empty = serde_json::Map::new();
        let got = settings_from_values(&empty, &defaults());
        assert_eq!(
            got.output_dir, "/default/out",
            "a missing required field takes the default"
        );
    }

    #[test]
    fn reads_repair_fields_keep_the_file_untouched_and_default_when_missing() {
        // One invalid field falls back; the file is read without writing.
        {
            let dir = scratch_dir();
            let path = dir.join("settings.json");
            let body = r#"{"output_dir":"/mine","keep_media":"yes"}"#;
            std::fs::write(&path, body).unwrap();

            let got = read_persisted_settings(&path, &defaults());

            assert_eq!(got.output_dir, "/mine", "valid field is kept");
            assert!(got.keep_media, "invalid field takes the caller default");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
            let mut names: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            assert_eq!(names, ["settings.json"], "a read leaves no lock or backup");
            let _ = std::fs::remove_dir_all(&dir);
        }

        // A missing file yields the caller defaults and writes nothing.
        {
            let dir = scratch_dir();
            let path = dir.join("settings.json");
            let got = read_persisted_settings(&path, &defaults());
            assert_eq!(got.output_dir, "/default/out");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
