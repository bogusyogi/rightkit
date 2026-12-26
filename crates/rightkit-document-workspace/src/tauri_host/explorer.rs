//! Explorer sidebar commands: the listing, location, watch and reveal bodies are
//! `crate::explorer`; this file extracts the Tauri state.

use crate::explorer::{self, ExplorerListing, ExplorerLocation, HomeLocation};
use crate::{Db, DocsBackend, WorkspaceError};
use tauri::{AppHandle, Manager};

use super::blocking;
use super::path_broker::PathBroker;
use super::watcher::AppWatcher;
use super::DocumentHost;

#[tauri::command]
pub async fn explorer_locations(app: AppHandle) -> Result<Vec<ExplorerLocation>, WorkspaceError> {
    // The host says which home this is, so an isolated build never lists the real one.
    blocking(move || {
        let host = app.state::<DocumentHost>();
        Ok(explorer::explorer_locations(&HomeLocation {
            home: host.home.clone(),
            isolated: host.home.is_none(),
        }))
    })
    .await
}

/// `keep` is the NAME of one child to list even past the entry cap.
#[tauri::command]
pub async fn explorer_list_dir(
    dir: String,
    keep: Option<String>,
    app: AppHandle,
) -> Result<ExplorerListing, WorkspaceError> {
    blocking(move || {
        let host = app.state::<DocumentHost>();
        explorer::explorer_list_dir(
            host.app_name,
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            &DocsBackend,
            &dir,
            keep.as_deref(),
            &|detail| {
                (host.log.detail)(
                    "explorer:list-dir:timing",
                    rightkit_logs::Level::Info,
                    detail,
                )
            },
        )
    })
    .await
}

/// Listing a folder grants nothing; opening one listed file grants that file.
#[tauri::command]
pub async fn explorer_open_file(path: String, app: AppHandle) -> Result<String, WorkspaceError> {
    blocking(move || {
        explorer::explorer_open_file(
            app.state::<DocumentHost>().app_name,
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            &DocsBackend,
            &path,
        )
    })
    .await
}

#[tauri::command]
pub async fn explorer_watch_dir(dir: String, app: AppHandle) -> Result<(), WorkspaceError> {
    blocking(move || {
        explorer::explorer_watch_dir(
            app.state::<DocumentHost>().app_name,
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            &AppWatcher(&app),
            &dir,
        )
    })
    .await
}

#[tauri::command]
pub async fn explorer_unwatch_dir(dir: String, app: AppHandle) -> Result<(), WorkspaceError> {
    blocking(move || {
        explorer::explorer_unwatch_dir(
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            &AppWatcher(&app),
            &dir,
        );
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn explorer_reveal(path: String, app: AppHandle) -> Result<(), WorkspaceError> {
    blocking(move || {
        explorer::explorer_reveal(
            app.state::<DocumentHost>().app_name,
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            &path,
        )
    })
    .await
}
