//! Commands that hand a granted file to the system: edit a picture, reveal in the file manager.

use tauri::{AppHandle, Manager};

use super::blocking;
use super::path_broker::PathBroker;
use crate::{broker_error, WorkspaceError};

/// Runs on the blocking pool: the OS launcher can take seconds, and a sync command would hold the
/// main thread for that time.
#[tauri::command]
pub async fn edit_image_external(path: String, app: AppHandle) -> Result<(), WorkspaceError> {
    blocking(move || {
        let broker = app.state::<PathBroker>();
        let path = broker.require_existing_file(&path).map_err(broker_error)?;
        crate::image_external::edit(&path)
    })
    .await
}

/// The authorized path, as the only root of a reveal/open scope: the shared helper canonicalises it,
/// refuses anything that resolves elsewhere, and (for `open`) refuses a file the system would run.
fn exact_scope(path: &str) -> Result<rightkit_child_process::reveal::PathScope, WorkspaceError> {
    rightkit_child_process::reveal::PathScope::new([path])
        .map_err(|e| WorkspaceError::Other(e.to_string()))
}

/// Runs on the blocking pool for the same reason as `edit_image_external`.
#[tauri::command]
pub async fn reveal_in_file_explorer(path: String, app: AppHandle) -> Result<(), WorkspaceError> {
    blocking(move || {
        let broker = app.state::<PathBroker>();
        let path = broker.require_existing_file(&path).map_err(broker_error)?;
        rightkit_child_process::reveal::reveal(std::path::Path::new(&path), &exact_scope(&path)?)
            .map_err(|e| WorkspaceError::Other(e.to_string()))
    })
    .await
}
