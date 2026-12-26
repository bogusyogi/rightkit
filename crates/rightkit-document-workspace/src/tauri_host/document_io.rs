//! Document read, write, copy, revoke, sibling-image and watch commands over
//! `crate::document_io`.

use crate::document_io::{self, WriteBody, WrittenDocument};
use crate::{Db, DocsBackend, FileFingerprint, RawDocument, WorkspaceError, WriteDocumentResult};
use tauri::{AppHandle, Manager};

use super::blocking;
use super::path_broker::PathBroker;
use super::remote_images::MarkdownRemoteImages;
use super::watcher::AppWatcher;
use super::DocumentHost;

#[tauri::command]
pub async fn read_document(path: String, app: AppHandle) -> Result<RawDocument, WorkspaceError> {
    blocking(move || {
        document_io::read_document(
            app.state::<Db>().inner(),
            app.state::<PathBroker>().inner(),
            &DocsBackend,
            &path,
        )
    })
    .await
}

#[tauri::command]
pub async fn write_document(
    path: String,
    content: String,
    encoding: Option<String>,
    expected_source_sha256: Option<String>,
    app: AppHandle,
) -> Result<WriteDocumentResult, WorkspaceError> {
    blocking(move || {
        document_io::write_document(
            app.state::<PathBroker>().inner(),
            &DocsBackend,
            &path,
            &content,
            encoding,
            expected_source_sha256.as_deref(),
        )
    })
    .await
}

/// Raw bodies carry the bytes in the IPC body and the path in a header
/// ([`DocumentHost::write_path_header`], hex-encoded UTF-8), so the DOCX never passes through a JS
/// base64 encode. A JSON `{path, contentBase64}` body is still accepted. Either form may carry the
/// digest of the file the edit started from; a file that changed since is left as it is.
#[tauri::command]
pub async fn write_document_base64(
    request: tauri::ipc::Request<'_>,
    app: AppHandle,
) -> Result<WrittenDocument, WorkspaceError> {
    let body = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => WriteBody::Raw(bytes),
        tauri::ipc::InvokeBody::Json(value) => WriteBody::Json(value),
    };
    let headers = request.headers();
    let path_header = app.state::<DocumentHost>().write_path_header;
    let request = document_io::parse_write_request(body, path_header, |name| {
        headers.get(name).and_then(|v| v.to_str().ok())
    })
    .map_err(WorkspaceError::Io)?;
    blocking(move || {
        document_io::save_document(app.state::<PathBroker>().inner(), &DocsBackend, request)
    })
    .await
}

#[tauri::command]
pub async fn copy_document(
    source_path: String,
    target_path: String,
    app: AppHandle,
) -> Result<(), WorkspaceError> {
    blocking(move || {
        document_io::copy_document(
            app.state::<PathBroker>().inner(),
            &DocsBackend,
            &source_path,
            &target_path,
        )
    })
    .await
}

#[tauri::command]
pub async fn revoke_path(path: String, app: AppHandle) -> Result<(), WorkspaceError> {
    blocking(move || {
        let broker = app.state::<PathBroker>();
        document_io::revoke_path(broker.inner(), &path)?;
        app.state::<MarkdownRemoteImages>()
            .revoke_closed_document(broker.inner());
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn list_sibling_images(
    path: String,
    app: AppHandle,
) -> Result<Vec<String>, WorkspaceError> {
    blocking(move || {
        document_io::list_sibling_images(app.state::<PathBroker>().inner(), &DocsBackend, &path)
    })
    .await
}

/// `digest` also reads the whole file for its SHA-256.
#[tauri::command]
pub async fn file_fingerprint(
    path: String,
    digest: Option<bool>,
    app: AppHandle,
) -> Result<FileFingerprint, WorkspaceError> {
    blocking(move || {
        document_io::file_fingerprint(
            app.state::<PathBroker>().inner(),
            &DocsBackend,
            &path,
            digest.unwrap_or(false),
        )
    })
    .await
}

#[tauri::command]
pub async fn watch_file(app: AppHandle, path: String) -> Result<(), WorkspaceError> {
    blocking(move || {
        document_io::watch_file(app.state::<PathBroker>().inner(), &AppWatcher(&app), &path)
    })
    .await
}

#[tauri::command]
pub async fn watch_files(app: AppHandle, paths: Vec<String>) -> Result<(), WorkspaceError> {
    blocking(move || {
        document_io::watch_files(app.state::<PathBroker>().inner(), &AppWatcher(&app), &paths)
    })
    .await
}
