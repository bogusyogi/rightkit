//! IPC wrappers for the image viewer: screen-size and full-size PNG decodes for formats the webview
//! cannot show (TIFF, HEIC), read-only camera details, and the GPS location on request. The bodies
//! live in `crate::image_commands`; each call is granted through the path broker before a byte is
//! read.

use crate::image_commands::{self, ImageViewPayload};
use crate::image_exif::{CameraDetails, GeoPoint};
use crate::WorkspaceError;
use tauri::{AppHandle, Manager};

use super::blocking;
use super::path_broker::PathBroker;

#[tauri::command]
pub async fn image_view(
    path: String,
    max_edge: u32,
    app: AppHandle,
) -> Result<ImageViewPayload, WorkspaceError> {
    blocking(move || image_commands::image_view(app.state::<PathBroker>().inner(), &path, max_edge))
        .await
}

#[tauri::command]
pub async fn image_camera_details(
    path: String,
    app: AppHandle,
) -> Result<CameraDetails, WorkspaceError> {
    blocking(move || image_commands::image_camera_details(app.state::<PathBroker>().inner(), &path))
        .await
}

#[tauri::command]
pub async fn image_location(
    path: String,
    app: AppHandle,
) -> Result<Option<GeoPoint>, WorkspaceError> {
    blocking(move || image_commands::image_location(app.state::<PathBroker>().inner(), &path)).await
}
