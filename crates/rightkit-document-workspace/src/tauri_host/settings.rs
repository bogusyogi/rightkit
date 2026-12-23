//! The explorer record commands, and the opening of the older settings document.
//!
//! `settings_get` / `settings_set` read and write the explorer record only (`explorer.json`, any
//! non-settings key), so the older `settings.json` cannot be reached or rewritten through them. The
//! host reads that document through the [`SettingsStore`] from [`settings_store`].

use std::path::PathBuf;

use serde_json::Value;
use tauri::{AppHandle, Manager};

use super::blocking;
use super::DocumentHost;
use crate::settings::SettingsStore;
use crate::WorkspaceError;

/// The store over the app's own folder; without one, every call reports it as unavailable.
pub fn settings_store(app_folder: Option<PathBuf>, namespace: &str) -> SettingsStore {
    match app_folder {
        Some(folder) => SettingsStore::in_app_folder(folder, namespace),
        None => SettingsStore::new(None, namespace),
    }
}

#[tauri::command]
pub async fn settings_get(key: String, app: AppHandle) -> Result<Value, WorkspaceError> {
    let store = app.state::<DocumentHost>().explorer_record;
    blocking(move || store().explorer_get(&key)).await
}

#[tauri::command]
pub async fn settings_set(
    key: String,
    value: String,
    app: AppHandle,
) -> Result<Value, WorkspaceError> {
    let store = app.state::<DocumentHost>().explorer_record;
    blocking(move || store().explorer_set(&key, &value)).await
}
