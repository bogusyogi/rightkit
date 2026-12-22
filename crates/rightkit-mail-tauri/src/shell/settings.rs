//! The UI preference store: the `rightkit_settings_*` host commands served by `rightkit-tauri-shell`
//! (feature `host-services`) over a `rightkit-app-settings` [`Document`] in the data folder.
//!
//! The app supplies only the file, the namespace, the limits and the keys. Revisions,
//! compare-and-set, size limits, change events and the newer-schema refusal are the owners'.

use std::sync::{Arc, OnceLock};

use rightkit_app_settings::Document;
use rightkit_tauri_shell::host::{SettingsBridge, SettingsHostService, StaticSchema};
use serde_json::{json, Map, Value};

/// The preference document the app keeps.
pub struct SettingsConfig {
    /// The document file, in the data folder.
    pub file_name: &'static str,
    pub namespace: &'static str,
    /// The version the app writes the document under; a higher stored version is refused, never
    /// overwritten.
    pub schema_version: u32,
    /// Largest serialized value of one key.
    pub max_value_bytes: usize,
    /// Largest serialized document.
    pub max_document_bytes: usize,
    pub keys: &'static [PreferenceKey],
}

/// What one preference key holds.
#[derive(Clone, Copy)]
pub enum PreferenceKind {
    Bool,
    /// A finite number `>= 0`.
    Count,
    /// Free text.
    Text,
    /// One of these strings.
    OneOf(&'static [&'static str]),
    StringArray,
    /// Array of JSON objects.
    ObjectArray,
    /// Object whose values are all booleans.
    BoolMap,
    /// Object whose values are all strings.
    TextMap,
}

impl PreferenceKind {
    fn accepts(self, v: &Value) -> bool {
        match self {
            PreferenceKind::Bool => v.is_boolean(),
            PreferenceKind::Count => v.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0),
            PreferenceKind::Text => v.is_string(),
            PreferenceKind::OneOf(allowed) => v.as_str().is_some_and(|s| allowed.contains(&s)),
            PreferenceKind::StringArray => {
                v.as_array().is_some_and(|a| a.iter().all(Value::is_string))
            }
            PreferenceKind::ObjectArray => {
                v.as_array().is_some_and(|a| a.iter().all(Value::is_object))
            }
            PreferenceKind::BoolMap => v
                .as_object()
                .is_some_and(|m| m.values().all(Value::is_boolean)),
            PreferenceKind::TextMap => v
                .as_object()
                .is_some_and(|m| m.values().all(Value::is_string)),
        }
    }

    fn name(self) -> &'static str {
        match self {
            PreferenceKind::Bool => "boolean",
            PreferenceKind::Count => "number",
            PreferenceKind::Text => "text",
            PreferenceKind::OneOf(_) => "choice",
            PreferenceKind::StringArray => "string array",
            PreferenceKind::ObjectArray => "object array",
            PreferenceKind::BoolMap => "boolean map",
            PreferenceKind::TextMap => "text map",
        }
    }
}

/// One setting: its key, its kind and its default.
pub type PreferenceKey = (&'static str, PreferenceKind, fn() -> Value);

fn kind_of(keys: &[PreferenceKey], key: &str) -> Option<PreferenceKind> {
    keys.iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, kind, _)| *kind)
}

/// The app's schema: the key list with a type per key, as the shell's [`StaticSchema`].
fn ui_schema(config: &SettingsConfig) -> StaticSchema {
    let declared = config.keys;
    let keys: Map<String, Value> = declared
        .iter()
        .map(|(name, kind, default)| {
            (
                (*name).to_string(),
                json!({ "type": kind.name(), "default": default() }),
            )
        })
        .collect();
    StaticSchema::new(config.schema_version)
        .descriptor(json!({ "keys": keys }))
        .keys(declared.iter().map(|(name, _, _)| *name))
        .max_value_bytes(config.max_value_bytes)
        .max_document_bytes(config.max_document_bytes)
        .validate_with(move |candidate| {
            for (key, value) in candidate {
                let kind =
                    kind_of(declared, key).ok_or_else(|| format!("unknown preference {key:?}"))?;
                if !kind.accepts(value) {
                    return Err(format!("preference {key:?} must be a {}", kind.name()));
                }
            }
            Ok(())
        })
}

/// The bridge of the registered settings service, for native code that obeys a preference.
static BRIDGE: OnceLock<Arc<SettingsBridge>> = OnceLock::new();

/// The stored value of one preference. `None` when it was never set or cannot be read.
pub(crate) fn preference(key: &str) -> Option<Value> {
    BRIDGE.get()?.get().ok()?.values.get(key).cloned()
}

/// The settings host service the shell registers: the document under the schema above. A fresh
/// install has no file; the first patch creates it.
pub(super) fn settings_service(config: &SettingsConfig) -> Result<SettingsHostService, String> {
    let document = Document::open_path(
        rightkit_mail_store::db::data_dir().join(config.file_name),
        config.namespace,
    )
    .map_err(|_| "the UI settings document could not be opened".to_string())?;
    let service = SettingsHostService::new(SettingsBridge::new(document, ui_schema(config)));
    if BRIDGE.set(Arc::clone(service.bridge())).is_err() {
        rightkit_mail_engine::write_startup_diag("settings service registered twice");
    }
    Ok(service)
}
