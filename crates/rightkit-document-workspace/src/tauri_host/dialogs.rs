//! Native open/save/folder dialogs and the commands that turn a user's choice or reference into a
//! path grant.

use std::path::Path;

use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use super::html_assets;
use super::path_broker::PathBroker;
use super::DocumentHost;
use crate::document_io::{self, LinkedDocumentPolicy};
use crate::{broker_error, WorkspaceError};
use rightkit_docs::files as documents;

#[tauri::command]
pub async fn open_file_dialog(
    app: AppHandle,
    broker: State<'_, PathBroker>,
    host: State<'_, DocumentHost>,
) -> Result<Option<String>, WorkspaceError> {
    let dialog_app = app.clone();
    let documents_label = host.dialogs.documents;
    let selected = tauri::async_runtime::spawn_blocking(move || {
        dialog_app
            .dialog()
            .file()
            .add_filter(documents_label, documents::openable_extensions())
            .blocking_pick_file()
    })
    .await
    .map_err(|e| WorkspaceError::Dialog(e.to_string()))?;
    match selected {
        Some(path) => broker
            .grant_existing_file_path(
                path.into_path()
                    .map_err(|e| WorkspaceError::Dialog(e.to_string()))?,
            )
            .map(Some)
            .map_err(broker_error),
        None => Ok(None),
    }
}

#[tauri::command]
pub async fn save_file_dialog(
    app: AppHandle,
    default_name: Option<String>,
    format: Option<String>,
    broker: State<'_, PathBroker>,
    host: State<'_, DocumentHost>,
) -> Result<Option<String>, WorkspaceError> {
    let labels = host.dialogs;
    let mut dialog = app.dialog().file();
    dialog = match format.as_deref() {
        Some("md") | Some("mdx") => dialog.add_filter(labels.markdown, &["md", "mdx", "markdown"]),
        Some("html") => dialog.add_filter(labels.html, &["html", "htm"]),
        Some("docx") => dialog.add_filter(labels.word, &["docx"]),
        Some("pdf") => dialog.add_filter(labels.pdf, &["pdf"]),
        Some("image") => dialog.add_filter(labels.image, &["png", "jpg", "jpeg", "webp"]),
        _ => dialog.add_filter(labels.text, documents::text_extensions()),
    };
    if let Some(name) = default_name {
        dialog = dialog.set_file_name(name);
    }
    let picked = tauri::async_runtime::spawn_blocking(move || dialog.blocking_save_file())
        .await
        .map_err(|e| WorkspaceError::Dialog(e.to_string()))?;
    match picked {
        Some(path) => broker
            .grant_save_target_path(
                path.into_path()
                    .map_err(|e| WorkspaceError::Dialog(e.to_string()))?,
            )
            .map(Some)
            .map_err(broker_error),
        None => Ok(None),
    }
}

/// Let the user pick the site root for an HTML document when no project marker was found. The
/// native directory dialog runs off the IPC thread; the pick is only granted when it contains
/// `doc_path` (see `grant_chosen_site_root`). Returns `None` when the dialog is cancelled.
#[tauri::command]
pub async fn choose_site_root(
    app: AppHandle,
    doc_path: String,
    broker: State<'_, PathBroker>,
    host: State<'_, DocumentHost>,
) -> Result<Option<html_assets::SiteRootGrant>, WorkspaceError> {
    let title = host.dialogs.choose_site_root;
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog().file().set_title(title).blocking_pick_folder()
    })
    .await
    .map_err(|e| WorkspaceError::Dialog(e.to_string()))?;
    match picked {
        Some(dir) => {
            let dir = dir
                .into_path()
                .map_err(|e| WorkspaceError::Dialog(e.to_string()))?;
            html_assets::grant_chosen_site_root(&broker, &doc_path, &dir).map(Some)
        }
        None => Ok(None),
    }
}

#[tauri::command]
pub fn grant_known_file_token(
    token: String,
    broker: State<PathBroker>,
) -> Result<Option<String>, WorkspaceError> {
    broker
        .grant_known_token(&token)
        .map(Some)
        .map_err(broker_error)
}

/// Open a document the user referenced from the app itself (a link, the Open URL dialog, a
/// paste). The policy, including the refusal of calls from a page in the preview, is
/// [`crate::document_io::open_linked_document`].
#[tauri::command]
pub async fn open_linked_document(
    request: tauri::ipc::Request<'_>,
    broker: State<'_, PathBroker>,
    from: Option<String>,
    target: String,
    host: State<'_, DocumentHost>,
) -> Result<Option<String>, WorkspaceError> {
    let policy = LinkedDocumentPolicy {
        app_name: host.app_name,
        is_openable: &|path: &Path| {
            html_assets::is_safe_relative_document_link(html_assets::asset_policy(), path)
        },
        site_root: &|doc: &Path| {
            html_assets::infer_site_root(&host.site_policy, doc).map(|(root, _)| root)
        },
        grant: &|path| broker.grant_normalized(path),
    };
    let origin = request
        .headers()
        .get("origin")
        .and_then(|v| v.to_str().ok());
    document_io::open_linked_document(broker.inner(), &policy, origin, from.as_deref(), &target)
        .map(Some)
}

/// Re-grant a path that was just written by `write_document`/`write_document_base64` (save-as,
/// duplicate, or DOCX save-as). Refuses any path that isn't in the recent-write ring, so this
/// cannot be used as a general-purpose file-grant command.
#[tauri::command]
pub fn regrant_saved_target(
    path: String,
    broker: State<PathBroker>,
) -> Result<Option<String>, WorkspaceError> {
    regrant_saved_file(&broker, &path).map(Some)
}

/// The broker answers first: it judges a network path by its text, and asking the disk would
/// already contact its server.
fn regrant_saved_file(broker: &PathBroker, path: &str) -> Result<String, WorkspaceError> {
    let granted = broker.regrant_saved_target(path).map_err(broker_error)?;
    super::path_broker::normalize_existing_file(&granted).map_err(broker_error)?;
    Ok(granted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_network_path_the_app_did_not_write_is_refused_before_the_disk_is_asked() {
        let broker = PathBroker::shared(Default::default(), "the app");
        for path in [r"\\server\share\a.md", "//server/share/a.md"] {
            let refused = regrant_saved_file(&broker, path);
            assert!(
                matches!(refused, Err(WorkspaceError::BrokerDenied(_))),
                "{path}"
            );
        }
    }
}
