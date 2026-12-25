//! The desktop shell's settings adapter. The bridge itself (the key allowlist, size caps, revision
//! check, subscriptions and legacy import) lives in `rightkit_app_settings::bridge`, so the engine
//! and this shell run the same rules. This module keeps what only a webview needs:
//! [`SettingsHostService`], the `rightkit_settings_*` commands, the window subscriptions and the
//! [`EVENT_SETTINGS_CHANGED`] delivery, and the mapping of a [`SettingsError`] to a [`HostError`].
//!
//! The renderer supplies a patch and a revision, never a namespace, path or document: those are
//! fixed when the app builds the [`Document`].

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use rightkit_app_settings::{Document, Error as StoreError};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, Webview, Wry};

use super::policy::{ServiceId, ServiceTrust};
use super::{blocking, HostError, HostServices};
use crate::caller_gate;

pub use rightkit_app_settings::bridge::{
    import_legacy_settings, DefaultOnSetting, ExpectedRevision, SettingsBridge, SettingsChange,
    SettingsDescription, SettingsError, SettingsLimits, SettingsSchema, SettingsSnapshot,
    SettingsSubscription, StaticSchema, Undo, DEFAULT_MAX_DOCUMENT_BYTES, DEFAULT_MAX_VALUE_BYTES,
    MAX_KEY_BYTES,
};

/// The event a settings change reaches subscribed windows on: `{ keys, revision }`, never values.
pub const EVENT_SETTINGS_CHANGED: &str = "rightkit://settings-changed";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl From<SettingsError> for HostError {
    fn from(e: SettingsError) -> Self {
        let out = HostError::new(e.code(), e.to_string());
        match e.details() {
            Some(d) => out.with_details(d),
            None => out,
        }
    }
}

/// The registered settings service: the bridge plus the windows subscribed to its events.
pub struct SettingsHostService {
    bridge: Arc<SettingsBridge>,
    windows: Arc<Mutex<BTreeSet<String>>>,
    emit_failures: Arc<AtomicU64>,
    emitter: Mutex<Option<SettingsSubscription>>,
}

impl SettingsHostService {
    /// The service over the document at `path` under a schema that is only a version.
    ///
    /// # Errors
    ///
    /// The document could not be opened.
    pub fn open_static(
        path: std::path::PathBuf,
        namespace: &str,
        schema_version: u32,
    ) -> Result<Self, StoreError> {
        let document = Document::open_path(path, namespace)?;
        Ok(Self::new(SettingsBridge::new(
            document,
            StaticSchema::new(schema_version),
        )))
    }

    /// [`Self::open_static`] where the renderer may set or reset only the top-level `keys`. An empty list
    /// allows none.
    ///
    /// # Errors
    ///
    /// The document could not be opened.
    pub fn open_keyed<I, S>(
        path: std::path::PathBuf,
        namespace: &str,
        schema_version: u32,
        keys: I,
    ) -> Result<Self, StoreError>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let document = Document::open_path(path, namespace)?;
        Ok(Self::new(SettingsBridge::new(
            document,
            StaticSchema::new(schema_version).keys(keys),
        )))
    }

    pub fn new(bridge: SettingsBridge) -> Self {
        Self {
            bridge: Arc::new(bridge),
            windows: Arc::new(Mutex::new(BTreeSet::new())),
            emit_failures: Arc::new(AtomicU64::new(0)),
            emitter: Mutex::new(None),
        }
    }

    pub fn bridge(&self) -> &Arc<SettingsBridge> {
        &self.bridge
    }

    /// Windows that asked for [`EVENT_SETTINGS_CHANGED`].
    pub fn subscribed_windows(&self) -> Vec<String> {
        lock(&self.windows).iter().cloned().collect()
    }

    /// Events the shell failed to deliver to a window (window gone, runtime shutting down). A
    /// delivery failure never fails a commit.
    pub fn emit_failures(&self) -> u64 {
        self.emit_failures.load(Ordering::Relaxed)
    }

    pub(crate) fn subscribe_window(&self, label: &str) {
        lock(&self.windows).insert(label.to_owned());
    }

    pub(crate) fn unsubscribe_window(&self, label: &str) {
        lock(&self.windows).remove(label);
    }

    /// Emit [`EVENT_SETTINGS_CHANGED`] to every subscribed window the service still trusts.
    pub(crate) fn attach_emitter(&self, app: AppHandle<Wry>, trust: Option<ServiceTrust>) {
        let windows = Arc::clone(&self.windows);
        let failures = Arc::clone(&self.emit_failures);
        let subscription = self.bridge.subscribe(move |change| {
            let targets: Vec<String> = lock(&windows)
                .iter()
                .filter(|label| trust.as_ref().is_some_and(|t| t.trusts_label(label)))
                .cloned()
                .collect();
            for label in targets {
                // Subscriptions survive navigation; authorize current native caller
                // before delivering document keys or revision to that webview.
                let Some(webview) = app.get_webview(&label) else {
                    continue;
                };
                if super::authorize(&webview, ServiceId::SETTINGS, "subscribe").is_err() {
                    continue;
                }
                if app
                    .emit_to(label, EVENT_SETTINGS_CHANGED, change.clone())
                    .is_err()
                {
                    failures.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
        *lock(&self.emitter) = Some(subscription);
    }
}

/// Gather the caller from the invocation context and resolve the settings service for `action`.
fn settings_service(
    webview: &Webview<Wry>,
    action: &str,
) -> Result<Arc<SettingsHostService>, HostError> {
    let app = webview.app_handle();
    let host = super::managed(app)?;
    let owned = caller_gate::gather(webview)?;
    host.service_for::<SettingsHostService>(ServiceId::SETTINGS, action, &owned.facts())
}

/// The settings bridge `facts` may use for `action`; the first call of every settings command.
pub fn settings_for(
    host: &HostServices,
    action: &str,
    facts: &caller_gate::CallerFacts<'_>,
) -> Result<Arc<SettingsHostService>, HostError> {
    host.service_for::<SettingsHostService>(ServiceId::SETTINGS, action, facts)
}

/// The schema's description and the live state.
#[tauri::command]
pub async fn rightkit_settings_describe(
    webview: Webview<Wry>,
) -> Result<SettingsDescription, HostError> {
    let service = settings_service(&webview, "describe")?;
    blocking(move || Ok(service.bridge().describe())).await
}

/// The committed document and its revision.
#[tauri::command]
pub async fn rightkit_settings_get(webview: Webview<Wry>) -> Result<SettingsSnapshot, HostError> {
    let service = settings_service(&webview, "get")?;
    blocking(move || service.bridge().get().map_err(HostError::from)).await
}

/// Merge `patch` into the document. `expected_revision` (`expectedRevision` from JS) makes the
/// write a compare-and-swap.
#[tauri::command]
pub async fn rightkit_settings_patch(
    webview: Webview<Wry>,
    patch: Value,
    expected_revision: Option<ExpectedRevision>,
) -> Result<SettingsSnapshot, HostError> {
    let service = settings_service(&webview, "patch")?;
    blocking(move || {
        service
            .bridge()
            .patch_expecting(&patch, expected_revision)
            .map_err(HostError::from)
    })
    .await
}

/// Remove `keys` from the document.
#[tauri::command]
pub async fn rightkit_settings_reset(
    webview: Webview<Wry>,
    keys: Vec<String>,
    expected_revision: Option<ExpectedRevision>,
) -> Result<SettingsSnapshot, HostError> {
    let service = settings_service(&webview, "reset")?;
    blocking(move || {
        service
            .bridge()
            .reset_expecting(&keys, expected_revision)
            .map_err(HostError::from)
    })
    .await
}

/// Subscribe the invoking window (its native label, not an argument) to
/// [`EVENT_SETTINGS_CHANGED`]. Answers the current revision: the number for a counter, the
/// `revisionText` string for a flat file (a bare answer has no field to put it in).
#[tauri::command]
pub async fn rightkit_settings_subscribe(webview: Webview<Wry>) -> Result<Value, HostError> {
    let service = settings_service(&webview, "subscribe")?;
    service.subscribe_window(webview.label());
    blocking(move || {
        service
            .bridge()
            .get()
            .map(
                |snapshot| match (snapshot.revision, snapshot.revision_text) {
                    (Some(n), _) => Value::from(n),
                    (None, text) => text.map_or(Value::Null, Value::from),
                },
            )
            .map_err(HostError::from)
    })
    .await
}

/// Stop sending [`EVENT_SETTINGS_CHANGED`] to the invoking window.
#[tauri::command]
pub async fn rightkit_settings_unsubscribe(webview: Webview<Wry>) -> Result<(), HostError> {
    let service = settings_service(&webview, "subscribe")?;
    service.unsubscribe_window(webview.label());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn open_keyed_refuses_a_key_outside_its_list() {
        let dir = tempfile::tempdir().expect("dir");
        let service =
            SettingsHostService::open_keyed(dir.path().join("settings.json"), "demo", 1, ["theme"])
                .expect("service");
        assert!(service.bridge().patch(&json!({"other": 1}), None).is_err());
        assert!(service
            .bridge()
            .patch(&json!({"theme": "dark"}), None)
            .is_ok());
    }
}
