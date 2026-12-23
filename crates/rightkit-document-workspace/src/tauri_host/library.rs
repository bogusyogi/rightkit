//! Recent files, pins, view state and tab session commands over `crate::library`.

use crate::library::{self, RecentEntry};
use crate::{Db, DocsBackend, PinEntry, WorkspaceError};
use tauri::{AppHandle, Manager};

use super::blocking;
use super::path_broker::PathBroker;
use super::DocumentHost;

#[tauri::command]
pub async fn list_recent(
    limit: Option<i64>,
    app: AppHandle,
) -> Result<Vec<RecentEntry>, WorkspaceError> {
    blocking(move || {
        library::list_recent(
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            limit,
        )
    })
    .await
}

#[tauri::command]
pub async fn clear_recent(app: AppHandle) -> Result<(), WorkspaceError> {
    blocking(move || library::clear_recent(app.state::<Db>().inner())).await
}

#[tauri::command]
pub async fn purge_user_paths(app: AppHandle) -> Result<(), WorkspaceError> {
    blocking(move || library::purge_user_paths(app.state::<Db>().inner())).await
}

#[tauri::command]
pub async fn is_pinned_path(path: String, app: AppHandle) -> Result<bool, WorkspaceError> {
    blocking(move || {
        library::is_pinned_path(
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            &path,
        )
    })
    .await
}

#[tauri::command]
pub async fn toggle_pin(
    path: String,
    display_name: String,
    format: String,
    app: AppHandle,
) -> Result<bool, WorkspaceError> {
    let _ = format;
    blocking(move || {
        library::toggle_pin(
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            &DocsBackend,
            &path,
            &display_name,
        )
    })
    .await
}

#[tauri::command]
pub async fn list_pins(app: AppHandle) -> Result<Vec<PinEntry>, WorkspaceError> {
    blocking(move || {
        library::list_pins(app.state::<Db>().inner(), app.state::<PathBroker>().inner())
    })
    .await
}

#[tauri::command]
pub async fn toggle_pin_dir(
    path: String,
    display_name: String,
    app: AppHandle,
) -> Result<bool, WorkspaceError> {
    blocking(move || {
        library::toggle_pin_dir(
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            app.state::<DocumentHost>().app_name,
            &path,
            &display_name,
        )
    })
    .await
}

#[tauri::command]
pub async fn record_recent(
    path: String,
    display_name: String,
    _format: String,
    app: AppHandle,
) -> Result<(), WorkspaceError> {
    blocking(move || {
        library::record_recent(
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            &DocsBackend,
            &path,
            &display_name,
        )
    })
    .await
}

#[tauri::command]
pub async fn save_view_state(
    path: String,
    last_view: String,
    view_meta: Option<String>,
    app: AppHandle,
) -> Result<(), WorkspaceError> {
    blocking(move || {
        library::save_view_state(
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            &DocsBackend,
            &path,
            &last_view,
            view_meta.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn save_session(tabs: Vec<(String, bool)>, app: AppHandle) -> Result<(), WorkspaceError> {
    blocking(move || {
        library::save_session(
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            tabs,
        )
    })
    .await
}

#[tauri::command]
pub async fn load_session(app: AppHandle) -> Result<Vec<(String, bool)>, WorkspaceError> {
    blocking(move || {
        library::load_session(app.state::<Db>().inner(), app.state::<PathBroker>().inner())
    })
    .await
}

#[tauri::command]
pub async fn clear_session(app: AppHandle) -> Result<(), WorkspaceError> {
    blocking(move || library::clear_session(app.state::<Db>().inner())).await
}
