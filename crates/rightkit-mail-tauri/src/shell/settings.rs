//! The UI preference store: the `rightkit_settings_*` host commands served by `rightkit-tauri-shell`
//! (feature `host-services`) over a `rightkit-app-settings` [`Document`] in the data folder.
//!
//! The app supplies only the file, the namespace and the schema version. Revisions,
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
}

/// Largest serialized value of one key: snippets and saved searches are the big ones.
const MAX_VALUE_BYTES: usize = 256 * 1024;
/// Largest serialized document.
const MAX_DOCUMENT_BYTES: usize = 2 * 1024 * 1024;

/// What one preference key holds.
#[derive(Clone, Copy)]
enum PreferenceKind {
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
type PreferenceKey = (&'static str, PreferenceKind, fn() -> Value);

/// Every preference key: (name, kind, default as the renderer applies it). A missing key means the
/// default; `null` in a patch removes the key. The renderer owns the defaults (`PREFERENCE_DEFAULTS` in
/// `@rightkit/mail-ui`, `src/lib/preferences.ts`); they are listed here only for `describe`.
const PREFERENCE_KEYS: &[PreferenceKey] = &[
    // The shared settings panel's own key (standard diagnostics section).
    ("diagnostics.verbose", PreferenceKind::Bool, || json!(false)),
    ("sound", PreferenceKind::Bool, || json!(false)),
    ("notify", PreferenceKind::Bool, || json!(true)),
    ("expandAll", PreferenceKind::Bool, || json!(false)),
    ("oldestFirst", PreferenceKind::Bool, || json!(false)),
    ("readingPane", PreferenceKind::Bool, || json!(false)),
    ("multiInbox", PreferenceKind::Bool, || json!(false)),
    ("showPro", PreferenceKind::Bool, || json!(false)),
    ("sort", PreferenceKind::OneOf(&["newest", "oldest"]), || {
        json!("newest")
    }),
    (
        "density",
        PreferenceKind::OneOf(&["comfortable", "compact"]),
        || json!("comfortable"),
    ),
    (
        "calView",
        PreferenceKind::OneOf(&["month", "week", "day"]),
        || json!("month"),
    ),
    (
        "driveViewMode",
        PreferenceKind::OneOf(&["grid", "list"]),
        || json!("grid"),
    ),
    ("translateProvider", PreferenceKind::Text, || {
        json!("google")
    }),
    ("defaultAlias", PreferenceKind::Text, || json!("")),
    ("undoDelay", PreferenceKind::Count, || json!(5)),
    ("autoLockMinutes", PreferenceKind::Count, || json!(0)),
    ("recentSearches", PreferenceKind::StringArray, || json!([])),
    ("savedSearches", PreferenceKind::ObjectArray, || json!([])),
    ("hiddenLabels", PreferenceKind::StringArray, || json!([])),
    ("collapsedLabels", PreferenceKind::StringArray, || json!([])),
    ("shownCals", PreferenceKind::StringArray, || json!([])),
    ("snippets", PreferenceKind::ObjectArray, || json!([])),
    ("senderImageTrust", PreferenceKind::TextMap, || json!({})),
    ("domainImageTrust", PreferenceKind::TextMap, || json!({})),
    ("aliasSigs", PreferenceKind::TextMap, || json!({})),
    ("labelColors", PreferenceKind::TextMap, || json!({})),
    ("notifyAccounts", PreferenceKind::BoolMap, || json!({})),
];

fn kind_of(key: &str) -> Option<PreferenceKind> {
    PREFERENCE_KEYS
        .iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, kind, _)| *kind)
}

/// The document's schema: the key list with a type per key, as the shell's [`StaticSchema`].
fn ui_schema(config: &SettingsConfig) -> StaticSchema {
    let keys: Map<String, Value> = PREFERENCE_KEYS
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
        .keys(PREFERENCE_KEYS.iter().map(|(name, _, _)| *name))
        .max_value_bytes(MAX_VALUE_BYTES)
        .max_document_bytes(MAX_DOCUMENT_BYTES)
        .validate_with(|candidate| {
            for (key, value) in candidate {
                let kind = kind_of(key).ok_or_else(|| format!("unknown preference {key:?}"))?;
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
