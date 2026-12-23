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
    use crate::Settings;
    use serde_json::{json, Map, Value};
    use std::path::{Path, PathBuf};

    /// A fresh folder under the process test root, named per test so parallel tests never share one.
    fn dir_for(name: &str) -> PathBuf {
        let dir = crate::test_support::test_root()
            .join("persisted")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn defaults() -> Settings {
        Settings {
            output_dir: "/defaults".into(),
            keep_media: false,
            ..Settings::default()
        }
    }

    fn obj(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            other => panic!("not an object: {other}"),
        }
    }

    fn write_file(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_missing_settings_file_yields_the_defaults() {
        let dir = dir_for("missing");
        let got = read_persisted_settings(&dir.join("settings.json"), &defaults());
        assert_eq!(
            serde_json::to_value(&got).unwrap(),
            serde_json::to_value(defaults()).unwrap()
        );
    }

    #[test]
    fn file_values_override_the_defaults_and_omitted_keys_keep_their_serde_defaults() {
        let dir = dir_for("flat");
        let path = dir.join("settings.json");
        write_file(
            &path,
            r#"{"output_dir":"/file/out","keep_media":true,"cookies_path":"/c.txt","article_fit_copy":false}"#,
        );
        let got = read_persisted_settings(&path, &defaults());
        assert_eq!(got.output_dir, "/file/out");
        assert!(got.keep_media);
        assert_eq!(got.cookies_path.as_deref(), Some("/c.txt"));
        assert!(!got.article_fit_copy);
        assert_eq!(got.model_idle_minutes, 1);
        assert_eq!(got.downloads_dir, None);
    }

    #[test]
    fn a_field_of_the_wrong_type_falls_back_alone() {
        let dir = dir_for("wrong-type");
        let path = dir.join("settings.json");
        write_file(
            &path,
            r#"{"output_dir":"/file/out","keep_media":"yes","article_fit_copy":false}"#,
        );
        let got = read_persisted_settings(&path, &defaults());
        // The whole file is not discarded: output_dir and article_fit_copy keep the file's values.
        assert_eq!(got.output_dir, "/file/out");
        assert!(!got.keep_media);
        assert!(!got.article_fit_copy);
    }

    #[test]
    fn an_unparseable_file_with_no_backup_yields_the_defaults_and_is_left_alone() {
        let dir = dir_for("corrupt");
        let path = dir.join("settings.json");
        write_file(&path, "{not json");
        let got = read_persisted_settings(&path, &defaults());
        assert_eq!(got.output_dir, "/defaults");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{not json");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "a read must create no sidecar or quarantine file"
        );
    }

    #[test]
    fn a_damaged_main_file_recovers_from_a_valid_backup() {
        let dir = dir_for("backup");
        let path = dir.join("settings.json");
        write_file(&path, "{broken");
        write_file(
            &dir.join("settings.json.bak"),
            r#"{"output_dir":"/from/bak","keep_media":true}"#,
        );
        let got = read_persisted_settings(&path, &defaults());
        assert_eq!(got.output_dir, "/from/bak");
        assert!(got.keep_media);
    }

    #[test]
    fn keys_the_settings_type_does_not_declare_are_ignored_and_stay_on_disk() {
        let dir = dir_for("unknown-keys");
        let path = dir.join("settings.json");
        let text = r#"{"output_dir":"/o","keep_media":true,"future_flag":{"x":1}}"#;
        write_file(&path, text);
        let got = read_persisted_settings(&path, &defaults());
        assert_eq!(got.output_dir, "/o");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn a_versioned_envelope_is_refused_and_yields_the_defaults() {
        let dir = dir_for("envelope");
        let path = dir.join("settings.json");
        write_file(
            &path,
            r#"{"schemaVersion":1,"values":{"output_dir":"/env","keep_media":true}}"#,
        );
        let got = read_persisted_settings(&path, &defaults());
        assert_eq!(got.output_dir, "/defaults");
    }

    #[test]
    fn settings_from_values_takes_the_present_fields_and_defaults_the_rest() {
        let got = settings_from_values(
            &obj(json!({"output_dir": "/m", "keep_media": true, "unknown": 1})),
            &defaults(),
        );
        assert_eq!(got.output_dir, "/m");
        assert!(got.keep_media);
        assert!(got.article_fit_copy);
        assert_eq!(got.model_idle_minutes, 1);
    }

    #[test]
    fn settings_from_values_drops_a_mistyped_field_alone() {
        let got = settings_from_values(
            &obj(json!({"output_dir": "/m", "keep_media": true, "article_fit_copy": "nope"})),
            &defaults(),
        );
        assert_eq!(got.output_dir, "/m");
        assert!(got.keep_media);
        assert!(got.article_fit_copy);
    }

    #[test]
    fn settings_from_values_restores_a_required_field_that_is_mistyped_or_absent() {
        let mistyped = settings_from_values(
            &obj(json!({"output_dir": 5, "keep_media": true})),
            &defaults(),
        );
        assert_eq!(mistyped.output_dir, "/defaults");
        assert!(mistyped.keep_media);

        let absent = settings_from_values(&obj(json!({"keep_media": true})), &defaults());
        assert_eq!(absent.output_dir, "/defaults");
    }

    #[test]
    fn settings_from_values_keeps_model_idle_minutes_only_within_u32() {
        let idle = |value: Value| {
            settings_from_values(
                &obj(json!({"output_dir": "/m", "keep_media": true, "model_idle_minutes": value})),
                &defaults(),
            )
            .model_idle_minutes
        };
        assert_eq!(idle(json!(0)), 0);
        assert_eq!(idle(json!(u32::MAX)), u32::MAX);
        assert_eq!(idle(json!(-1)), 1);
        assert_eq!(idle(json!(u64::from(u32::MAX) + 1)), 1);
    }
}
