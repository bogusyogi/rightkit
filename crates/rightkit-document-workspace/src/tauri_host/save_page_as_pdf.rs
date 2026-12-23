//! "Save as PDF": writes the calling window's page, laid out by its print CSS, to a file.
//!
//! The engine work is the shell's (`rightkit_tauri_shell::save_pdf`). What stays here is the
//! authorization: the target must be a path the user picked in the save dialog
//! (`save_file_dialog` grants it), and it must end in `.pdf`.

use rightkit_tauri_shell::save_pdf::{save_webview_pdf_to_granted, PdfPageOptions};
use tauri::{AppHandle, Manager, WebviewWindow};

use super::blocking;
use super::path_broker::PathBroker;
use super::DocumentHost;
use crate::WorkspaceError;

#[tauri::command]
pub async fn save_page_as_pdf(
    target_path: String,
    window: WebviewWindow,
    app: AppHandle,
) -> Result<(), WorkspaceError> {
    blocking(move || {
        let broker = app.state::<PathBroker>();
        let unrecorded = save_webview_pdf_to_granted(
            &window,
            broker.upstream(),
            &target_path,
            PdfPageOptions::default(),
        )
        .map_err(|error| WorkspaceError::Dialog(error.message().to_string()))?;
        app.state::<DocumentHost>().log.note_failure(
            "pdf_write_target_not_recorded",
            unrecorded.map_or(Ok(()), Err),
        );
        Ok(())
    })
    .await
}
