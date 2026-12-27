//! Tauri adapter layer for the PDF editor.
//!
//! Everything here is host wiring: `PathBroker` authorization, `tauri::State` extraction, the
//! blocking pool, the diagnostics log and the document writer. The prepare, preview and commit flow
//! lives in `rightkit_pdf::host::save_flow`.
//!
//! These five commands are a frozen IPC surface.

use std::path::Path;

use tauri::{AppHandle, Manager, State};

use super::path_broker::PathBroker;
use super::{DocumentHost, LogSink};

use crate::{authorize_existing_for_read, PathGrants};

use rightkit_pdf::font::FontCatalog;
use rightkit_pdf::host::save_flow::{self, SaveHost};
use rightkit_pdf::model::PdfFontCatalogEntry;

pub use rightkit_pdf::compose::ComposePdfPreviewRequest;
pub use rightkit_pdf::model::{PdfEditError, PdfPageGraph};
pub use rightkit_pdf::save::{
    PdfCommitResult, PdfSaveTokenStore, PreparePdfSaveRequestMeta, PreparedPdfSaveMeta,
};

fn log_pdf(log: LogSink) -> impl Fn(&str, &str) {
    move |event: &str, detail: &str| (log.detail)(event, rightkit_logs::Level::Info, detail)
}

/// Authorizes a PDF the page names for reading. Shared with pdf_tools; a refused grant is a file
/// that may not be read, not malformed content.
pub(super) fn readable(path: &str, grants: &dyn PathGrants) -> Result<String, PdfEditError> {
    authorize_existing_for_read(path, grants).map_err(|_| PdfEditError::FileNotReadable)
}

/// Inspects one page of the PDF at `path`, producing its authoritative source graph.
#[tauri::command]
pub async fn inspect_pdf_page(
    path: String,
    page: u32,
    broker: State<'_, PathBroker>,
    host: State<'_, DocumentHost>,
) -> Result<PdfPageGraph, PdfEditError> {
    let read_path = readable(&path, broker.inner())?;
    let log = host.log;
    tauri::async_runtime::spawn_blocking(move || {
        save_flow::inspect_page_file(Path::new(&read_path), page, &log_pdf(log))
    })
    .await
    .map_err(|_| PdfEditError::VerificationFailed)?
}

/// The fonts the PDF editor offers. Takes no Tauri state: the catalog is a
/// process-wide `OnceLock` inside `rightkit-pdf`. Its first-call font enumeration can be slow, so
/// the lookup runs off the async runtime's core workers.
#[tauri::command]
pub async fn list_pdf_fonts() -> Result<Vec<PdfFontCatalogEntry>, PdfEditError> {
    tauri::async_runtime::spawn_blocking(|| Ok(FontCatalog::shared().list_entries()))
        .await
        .map_err(|_| PdfEditError::VerificationFailed)?
}

/// Recomposes unsaved edits against fresh disk bytes for preview; writes nothing.
///
/// Deliberately `Vec<u8>` (a JSON byte array), not a raw `tauri::ipc::Response`: the raw response
/// path fails during stream decoding on WKWebView.
#[tauri::command]
pub async fn compose_pdf_preview(
    request: ComposePdfPreviewRequest,
    broker: State<'_, PathBroker>,
    host: State<'_, DocumentHost>,
) -> Result<Vec<u8>, PdfEditError> {
    let read_path = readable(&request.source_path, broker.inner())?;
    let log = host.log;
    tauri::async_runtime::spawn_blocking(move || {
        save_flow::compose_preview(Path::new(&read_path), &request, &log_pdf(log))
    })
    .await
    .map_err(|_| PdfEditError::VerificationFailed)?
}

/// Composes, verifies and stages a save under a token. Returns metadata plus candidate bytes.
#[tauri::command]
pub async fn prepare_pdf_save(
    request: PreparePdfSaveRequestMeta,
    broker: State<'_, PathBroker>,
    app: AppHandle,
) -> Result<PreparedPdfSaveMeta, PdfEditError> {
    let log = app.state::<DocumentHost>().log;
    let annotation_bytes = save_flow::decode_annotation(&request, &log_pdf(log))?;
    let read_path = readable(&request.source_path, broker.inner())?;
    tauri::async_runtime::spawn_blocking(move || {
        let tokens = app.state::<PdfSaveTokenStore>();
        save_flow::prepare_save(
            &tokens,
            Path::new(&read_path),
            &request,
            &annotation_bytes,
            &log_pdf(log),
        )
    })
    .await
    .map_err(|_| PdfEditError::VerificationFailed)?
}

/// The broker's grants and the document writer, as the commit needs them.
struct BrokerSaveHost<'a>(&'a PathBroker, LogSink);

impl SaveHost for BrokerSaveHost<'_> {
    fn authorize_write(&self, target: &str) -> Option<String> {
        self.0.require_write_target(target).ok()
    }

    fn read_source(&self, source_path: &str) -> Result<Vec<u8>, PdfEditError> {
        let read_path = readable(source_path, self.0)?;
        std::fs::read(&read_path).map_err(|error| PdfEditError::read_failure(&error))
    }

    fn write(&self, path: &str, bytes: &[u8]) -> bool {
        rightkit_docs::files::write_pdf_bytes(path, bytes, None).is_ok()
    }

    fn write_over(&self, path: &str, bytes: &[u8], expected_sha256: &str) -> bool {
        rightkit_docs::files::write_pdf_bytes(path, bytes, Some(expected_sha256)).is_ok()
    }

    fn written(&self, path: &Path) {
        self.1.note_failure(
            "pdf_write_target_not_recorded",
            self.0.record_write_target(path),
        );
    }
}

/// Consumes `token` and writes its candidate to `target_path`, or back over the source.
#[tauri::command]
pub async fn commit_pdf_save(
    token: String,
    target_path: Option<String>,
    app: AppHandle,
) -> Result<PdfCommitResult, PdfEditError> {
    tauri::async_runtime::spawn_blocking(move || {
        let broker = app.state::<PathBroker>();
        let tokens = app.state::<PdfSaveTokenStore>();
        let log = app.state::<DocumentHost>().log;
        let host = BrokerSaveHost(broker.inner(), log);
        save_flow::commit_save(&tokens, &token, target_path, &host, &log_pdf(log))
    })
    .await
    .map_err(|_| PdfEditError::VerificationFailed)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grants::testing::MemoryGrants;

    #[test]
    fn an_ungranted_pdf_is_named_as_not_readable() {
        let grants = MemoryGrants::default();
        let refused = readable("/nonexistent/ungranted.pdf", &grants).expect_err("ungranted");
        assert_eq!(refused.code(), "file_not_readable");
    }
}
