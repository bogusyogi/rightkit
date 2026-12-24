//! The durable settings document and the explorer record, stored as `rightkit-app-settings`
//! envelopes under `<data_dir>/<namespace>/` (or directly in the app's own folder, `in_app_folder`).

use std::path::PathBuf;
use std::sync::OnceLock;

use rightkit_app_settings::{Document, Error as SettingsError, Schema, StoreOptions};
use serde_json::{json, Map, Value};

use crate::error::WorkspaceError;

/// The settings key the frontend stores its document under.
pub const SETTINGS_KEY: &str = "vr.settings.v1";
/// The version the frontend stores the document under. The frontend's `migrate()` works on
/// marker fields inside the object, so this stays 1: existing `settings.json` envelopes and older
/// builds read the file unchanged.
const DOCUMENT_VERSION: u32 = 1;

/// The version of the native settings document served over the shell's settings bridge; the bridge
/// refuses a document stored under a higher one. The frontend's `migrate()` works on fields inside
/// the object, so this stays 1.
pub const BRIDGE_SCHEMA_VERSION: u32 = 1;

/// The top-level keys the renderer may set or reset in that document: the `Settings` fields of
/// `settings/settings.tsx` in `@rightkit/document-core` (a unit test compares this list with its
/// `DEFAULTS`).
pub const BRIDGE_KEYS: &[&str] = &[
    "themeId",
    "primaryAccentId",
    "secondaryAccentId",
    "customPrimary",
    "customSecondary",
    "fontFamily",
    "fontSizePx",
    "sourceFontSizePx",
    "lineHeight",
    "readingWidthPx",
    "readingWidthMode",
    "markdownReadingWidthPx",
    "markdownFontSizePx",
    "markdownLineHeight",
    "contrast",
    "motion",
    "wordWrap",
    "spellcheck",
    "formatOnSave",
    "markdownSafeHtml",
    "autoSave",
    "restoreSession",
    "diagnostics",
    "autoCheckUpdates",
    "legalAcceptanceVersion",
    "legalAcceptedAt",
    "legalEligibilityBasis",
    "legalMaterialSha256",
];

fn parse_object(raw: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// The outcome of [`SettingsStore::set`].
#[derive(Debug)]
pub struct SettingsWrite {
    /// The answer to hand back to the renderer.
    pub answer: Value,
    /// The committed settings object when the settings document (not the explorer record) was
    /// written, so the host can apply side effects such as the diagnostics gate.
    pub committed: Option<Value>,
}

impl SettingsWrite {
    /// The diagnostics choice in the committed settings document (default on), or `None` when the
    /// write did not touch the settings document.
    pub fn diagnostics_enabled(&self) -> Option<bool> {
        self.committed.as_ref().map(|settings| {
            settings
                .get("diagnostics")
                .and_then(Value::as_bool)
                .unwrap_or(true)
        })
    }
}

/// The settings document (`<data_dir>/<namespace>/settings.json`) and the explorer sidebar's
/// record (`explorer.json`, an object of key to text). The TypeScript side owns the settings
/// shape, so the store keeps one opaque JSON object. Only a successful open is cached; a failed
/// open is reported on every call and retried.
pub struct SettingsStore {
    /// The folder holding `settings.json` and `explorer.json` (`None` when unavailable).
    folder: Option<PathBuf>,
    namespace: String,
    document: OnceLock<Document>,
    explorer: OnceLock<Document>,
}

impl SettingsStore {
    /// `data_dir` is the host's per-user data directory (`None` when unavailable) and
    /// `namespace` the app's folder name beneath it.
    pub fn new(data_dir: Option<PathBuf>, namespace: impl Into<String>) -> Self {
        let namespace = namespace.into();
        Self {
            folder: data_dir.map(|dir| dir.join(&namespace)),
            namespace,
            document: OnceLock::new(),
            explorer: OnceLock::new(),
        }
    }

    /// The store in the app's own data folder, as rightkit-fs resolves it (`AppDirs::data`):
    /// `settings.json` and `explorer.json` live directly in `app_folder`, so the host keeps no
    /// parent-folder resolver of its own (viewright#57). `namespace` names the document schema.
    pub fn in_app_folder(app_folder: PathBuf, namespace: impl Into<String>) -> Self {
        Self {
            folder: Some(app_folder),
            namespace: namespace.into(),
            document: OnceLock::new(),
            explorer: OnceLock::new(),
        }
    }

    fn document_path(&self, name: &str) -> Result<PathBuf, WorkspaceError> {
        let folder = self
            .folder
            .as_ref()
            .ok_or_else(|| WorkspaceError::Other("settings directory is unavailable".into()))?;
        Ok(folder.join(name))
    }

    fn options(&self) -> StoreOptions {
        StoreOptions::new(Schema::new(self.namespace.clone(), DOCUMENT_VERSION))
    }

    fn explorer_document(&self) -> Result<&Document, WorkspaceError> {
        if let Some(document) = self.explorer.get() {
            return Ok(document);
        }
        let opened =
            Document::open_path_with(self.document_path("explorer.json")?, &self.options())
                .map_err(settings_error)?;
        Ok(self.explorer.get_or_init(|| opened))
    }

    /// Open the settings document once. An open failure is returned to the caller; no second
    /// store is opened and no in-memory fallback is used.
    fn document(&self) -> Result<&Document, WorkspaceError> {
        if let Some(document) = self.document.get() {
            return Ok(document);
        }
        let opened =
            Document::open_path_with(self.document_path("settings.json")?, &self.options())
                .map_err(settings_error)?;
        Ok(self.document.get_or_init(|| opened))
    }

    /// The diagnostics choice for the native log gate before the settings document is opened
    /// (early startup events): an absent or unreadable choice means on (the default).
    pub fn persisted_diagnostics_enabled(&self) -> bool {
        let Ok(path) = self.document_path("settings.json") else {
            return true;
        };
        match Document::open_path_with(path, &self.options()) {
            Ok(document) => diagnostics_of(&document),
            Err(_) => true,
        }
    }

    /// Open the settings document and answer the diagnostics choice, so the opt-out is in force
    /// before the first native event. If the document cannot be opened, recording stays off.
    pub fn startup_diagnostics_enabled(&self) -> bool {
        match self.document() {
            Ok(document) => diagnostics_of(document),
            Err(_) => false,
        }
    }

    /// Read a durable value. The [`SETTINGS_KEY`] key is the settings document (JSON string, or
    /// `null` when nothing has ever been saved). With `with_revision`, the document read answers
    /// `{ value, revision }` where `revision` is the committed revision from the store (`0` when
    /// nothing is stored). Other keys (the explorer record) read the explorer document.
    pub fn get(&self, key: &str, with_revision: Option<bool>) -> Result<Value, WorkspaceError> {
        if key == SETTINGS_KEY {
            let state = self.document()?.get().map_err(settings_error)?;
            let revision = state.as_ref().map_or(0, |state| state.revision);
            let value = state
                .filter(|state| state.value.as_object().is_some_and(|map| !map.is_empty()))
                .map(|state| state.value.to_string());
            if with_revision == Some(true) {
                return Ok(json!({ "value": value, "revision": revision }));
            }
            return Ok(value.map_or(Value::Null, Value::String));
        }
        let state = self.explorer_document()?.get().map_err(settings_error)?;
        Ok(state
            .and_then(|state| {
                state
                    .value
                    .get(key)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .map_or(Value::Null, Value::String))
    }

    /// Persist a value: the settings document, or (any other key) the explorer document.
    ///
    /// For the settings document, `expected_revision` makes the commit a compare-and-swap on the
    /// store's committed revision (a stale one fails as a write conflict, nothing is written),
    /// and `merge` applies `value` as a top-level patch (`null` removes a key) inside the store's
    /// write lock instead of replacing the whole document. The answer is `{ value, revision }`
    /// with the committed document; other keys answer `null`.
    pub fn set(
        &self,
        key: &str,
        value: &str,
        expected_revision: Option<u64>,
        merge: Option<bool>,
    ) -> Result<SettingsWrite, WorkspaceError> {
        if key == SETTINGS_KEY {
            let map = parse_object(value)
                .ok_or_else(|| WorkspaceError::Other("settings must be a JSON object".into()))?;
            let document = self.document()?;
            let state = if merge == Some(true) {
                document.patch(DOCUMENT_VERSION, &Value::Object(map), expected_revision)
            } else {
                document.put(DOCUMENT_VERSION, Value::Object(map), expected_revision)
            }
            .map_err(settings_error)?;
            let committed = state.value.to_string();
            return Ok(SettingsWrite {
                answer: json!({ "value": committed, "revision": state.revision }),
                committed: Some(state.value),
            });
        }
        self.explorer_document()?
            .patch(DOCUMENT_VERSION, &json!({ key: value }), None)
            .map_err(settings_error)?;
        Ok(SettingsWrite {
            answer: Value::Null,
            committed: None,
        })
    }

    /// The stored settings object. `Ok(None)` when nothing is stored or the stored value is not a
    /// JSON object (nothing to import); `Err` when the document could not be read (a lock or I/O
    /// error), which must not be mistaken for "nothing to import".
    pub fn stored_object(&self) -> Result<Option<Map<String, Value>>, String> {
        let got = self
            .get(SETTINGS_KEY, None)
            .map_err(|error| error.to_string())?;
        Ok(match got {
            Value::String(raw) => parse_object(&raw),
            _ => None,
        })
    }

    /// Read a value of the explorer record. The settings key is refused, for a host whose settings
    /// document is served by another command set and must not be reached through this one.
    pub fn explorer_get(&self, key: &str) -> Result<Value, WorkspaceError> {
        refuse_settings_key(key)?;
        self.get(key, None)
    }

    /// Write a value of the explorer record, refusing the settings key like [`Self::explorer_get`].
    pub fn explorer_set(&self, key: &str, value: &str) -> Result<Value, WorkspaceError> {
        refuse_settings_key(key)?;
        Ok(self.set(key, value, None, None)?.answer)
    }
}

fn refuse_settings_key(key: &str) -> Result<(), WorkspaceError> {
    if key == SETTINGS_KEY {
        return Err(WorkspaceError::Other(
            "the settings document is served by the rightkit_settings commands".into(),
        ));
    }
    Ok(())
}

/// Write an older settings object into `document` as its top-level keys, only when `document`
/// holds nothing yet. Atomic with that check (`Document::import_if_missing` runs inside the write
/// lock), so the import happens once and a document that exists is never overwritten. Reads the
/// document back and fails unless it equals what was imported. `None` or an empty object imports
/// nothing and writes nothing. Returns whether a document was written.
pub fn import_missing_document(
    document: &Document,
    version: u32,
    legacy: Option<Map<String, Value>>,
) -> Result<bool, String> {
    let Some(legacy) = legacy.filter(|fields| !fields.is_empty()) else {
        return Ok(false);
    };
    let expected = Value::Object(legacy.clone());
    let wrote = document
        .import_if_missing(version, || Ok(Some(Value::Object(legacy))))
        .map_err(|e| format!("importing the older settings failed: {e}"))?;
    if wrote {
        let stored = document
            .get()
            .map_err(|e| format!("reading the imported settings back failed: {e}"))?;
        if stored.map(|state| state.value) != Some(expected) {
            return Err("the imported settings did not read back equal".into());
        }
    }
    Ok(wrote)
}

fn diagnostics_of(document: &Document) -> bool {
    document
        .get()
        .ok()
        .flatten()
        .and_then(|state| state.value.get("diagnostics").and_then(Value::as_bool))
        .unwrap_or(true)
}

fn settings_error(error: SettingsError) -> WorkspaceError {
    match error {
        // Another writer committed first (compare-and-swap on the committed revision). The
        // frontend maps this to the settings store's `revision_conflict` and reloads.
        SettingsError::Conflict { expected, actual } => WorkspaceError::WriteConflict(format!(
            "settings revision conflict: expected {expected}, found {actual}"
        )),
        other => WorkspaceError::Other(format!("settings store: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The native side refuses a key it does not list, so a setting missing here would never be
    /// saved. The renderer's defaults are read from the `@rightkit/document-core` source.
    #[test]
    fn the_bridge_key_list_matches_the_renderer_defaults() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/document-core/src/settings/settings.tsx");
        let source = std::fs::read_to_string(&file)
            .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
        let block = source
            .split("const DEFAULTS: Settings = {")
            .nth(1)
            .and_then(|rest| rest.split("\n};").next())
            .expect("the DEFAULTS block of settings.tsx");
        let mut declared: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//"))
            .map(|line| {
                line.split_once(':')
                    .map(|(name, _)| name)
                    .filter(|name| {
                        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric())
                    })
                    .unwrap_or_else(|| panic!("a line of DEFAULTS this test cannot read: {line}"))
            })
            .collect();
        declared.sort_unstable();
        let mut listed = BRIDGE_KEYS.to_vec();
        listed.sort_unstable();
        assert_eq!(listed, declared);
    }

    #[test]
    fn settings_round_trip_with_revision() {
        let dir =
            std::env::temp_dir().join(format!("rightkit-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("test-app")).unwrap();
        let store = SettingsStore::new(Some(dir.clone()), "test-app");
        assert_eq!(store.get(SETTINGS_KEY, None).unwrap(), Value::Null);
        let write = store
            .set(SETTINGS_KEY, r#"{"diagnostics":false}"#, None, None)
            .unwrap();
        assert_eq!(write.diagnostics_enabled(), Some(false));
        let read = store.get(SETTINGS_KEY, Some(true)).unwrap();
        assert_eq!(read["revision"], write.answer["revision"]);
        assert!(!store.persisted_diagnostics_enabled());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_data_dir_is_an_error() {
        let store = SettingsStore::new(None, "test-app");
        assert!(store.get(SETTINGS_KEY, None).is_err());
        assert!(store.persisted_diagnostics_enabled());
        assert!(!store.startup_diagnostics_enabled());
    }

    #[test]
    fn explorer_record_round_trips() {
        let dir =
            std::env::temp_dir().join(format!("rightkit-explorer-rec-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("test-app")).unwrap();
        let store = SettingsStore::new(Some(dir.clone()), "test-app");
        let write = store.set("k", "v", None, None).unwrap();
        assert!(write.committed.is_none());
        assert_eq!(store.get("k", None).unwrap(), Value::String("v".into()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn in_app_folder_writes_directly_into_the_app_folder() {
        let parent =
            std::env::temp_dir().join(format!("rightkit-settings-app-{}", std::process::id()));
        let app_folder = parent.join("test-app");
        std::fs::create_dir_all(&app_folder).unwrap();
        let store = SettingsStore::in_app_folder(app_folder.clone(), "test-app");
        store
            .set(SETTINGS_KEY, r#"{"diagnostics":false}"#, None, None)
            .unwrap();
        assert!(app_folder.join("settings.json").is_file());
        assert!(!app_folder.join("test-app").exists());
        // The same document as `new(parent, namespace)` opens: one file, two ways to name it.
        let via_parent = SettingsStore::new(Some(parent.clone()), "test-app");
        assert!(!via_parent.persisted_diagnostics_enabled());
        let _ = std::fs::remove_dir_all(parent);
    }
}
