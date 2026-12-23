//! Tauri commands for the PDF page organiser, form filling, redaction and the searchable copy.
//!
//! Each command authorizes its paths through `PathBroker` and runs on the blocking pool. The flow
//! (digest check, engine, verification, single-use staging, new-file-only marking) lives in
//! `rightkit_pdf::host::save_flow`; nothing here writes to disk. The write is `commit_pdf_save`.
//! Every failure is a [`ToolFailure`] with a stable `code` and a plain `message`.

use std::path::Path;

use serde::Deserialize;
use tauri::{AppHandle, Manager, State};

use super::path_broker::PathBroker;

use crate::authorize_existing_for_read;

use rightkit_pdf::forms::FormField;
use rightkit_pdf::host::forms_fill::{FormFieldInput, FormFillReport};
use rightkit_pdf::host::pages::PageLayout;
use rightkit_pdf::host::redact_apply::RedactAreaInput;
use rightkit_pdf::host::save_flow::{self, SourceFile, StagedToolSave, ToolFailure};
use rightkit_pdf::host::searchable_layer::{SearchablePage, SearchableReport};
use rightkit_pdf::model::PdfEditError;
use rightkit_pdf::redact::RedactReport;
use rightkit_pdf::save::{PdfSaveTokenStore, PreparedPdfSaveMeta};

fn readable(path: &str, broker: &PathBroker) -> Result<String, ToolFailure> {
    authorize_existing_for_read(path, broker).map_err(|_| PdfEditError::MalformedContent.into())
}

/// The join error of a blocking task that did not finish.
fn lost<E>(_: E) -> ToolFailure {
    PdfEditError::VerificationFailed.into()
}

// ---------------------------------------------------------------------------------------------
// Page organiser
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparePageLayoutRequest {
    pub source_path: String,
    pub expected_source_sha256: String,
    pub layout: PageLayout,
    /// PDF to merge in, read through the broker. `None` when the layout has no merge block.
    pub merge_path: Option<String>,
}

/// Applies a page layout (turns, deletions, order, merge) and stages the result.
#[tauri::command]
pub async fn prepare_pdf_page_layout(
    request: PreparePageLayoutRequest,
    broker: State<'_, PathBroker>,
    app: AppHandle,
) -> Result<PreparedPdfSaveMeta, ToolFailure> {
    let read_path = readable(&request.source_path, broker.inner())?;
    let merge_path = match request.merge_path.as_deref() {
        Some(path) => Some(readable(path, broker.inner())?),
        None => None,
    };
    tauri::async_runtime::spawn_blocking(move || {
        let source = SourceFile {
            path: &request.source_path,
            read_path: Path::new(&read_path),
            expected_sha256: &request.expected_source_sha256,
        };
        let tokens = app.state::<PdfSaveTokenStore>();
        save_flow::prepare_layout_save(
            &tokens,
            source,
            &request.layout,
            merge_path.as_deref().map(Path::new),
        )
    })
    .await
    .map_err(lost)?
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparePageSplitRequest {
    pub source_path: String,
    pub expected_source_sha256: String,
    /// 1-based pages to copy into the new document, in the order wanted.
    pub pages: Vec<u32>,
}

/// Builds a new document from the selected pages and stages it for a new file only.
#[tauri::command]
pub async fn prepare_pdf_page_split(
    request: PreparePageSplitRequest,
    broker: State<'_, PathBroker>,
    app: AppHandle,
) -> Result<PreparedPdfSaveMeta, ToolFailure> {
    let read_path = readable(&request.source_path, broker.inner())?;
    tauri::async_runtime::spawn_blocking(move || {
        let source = SourceFile {
            path: &request.source_path,
            read_path: Path::new(&read_path),
            expected_sha256: &request.expected_source_sha256,
        };
        let tokens = app.state::<PdfSaveTokenStore>();
        save_flow::prepare_split_save(&tokens, source, &request.pages)
    })
    .await
    .map_err(lost)?
}

// ---------------------------------------------------------------------------------------------
// Forms
// ---------------------------------------------------------------------------------------------

/// Lists the fields of a form. Read-only.
#[tauri::command]
pub async fn pdf_forms_list(
    path: String,
    broker: State<'_, PathBroker>,
) -> Result<Vec<FormField>, ToolFailure> {
    let read_path = readable(&path, broker.inner())?;
    tauri::async_runtime::spawn_blocking(move || save_flow::list_form_fields(Path::new(&read_path)))
        .await
        .map_err(lost)?
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfFormsPrepareRequest {
    pub source_path: String,
    pub expected_source_sha256: String,
    pub inputs: Vec<FormFieldInput>,
}

/// Fills the given fields and stages the result. XFA and signed files are refused by the engine.
#[tauri::command]
pub async fn pdf_forms_prepare_save(
    request: PdfFormsPrepareRequest,
    broker: State<'_, PathBroker>,
    app: AppHandle,
) -> Result<StagedToolSave<FormFillReport>, ToolFailure> {
    let read_path = readable(&request.source_path, broker.inner())?;
    tauri::async_runtime::spawn_blocking(move || {
        let source = SourceFile {
            path: &request.source_path,
            read_path: Path::new(&read_path),
            expected_sha256: &request.expected_source_sha256,
        };
        let tokens = app.state::<PdfSaveTokenStore>();
        save_flow::prepare_form_save(&tokens, source, &request.inputs)
    })
    .await
    .map_err(lost)?
}

// ---------------------------------------------------------------------------------------------
// Redaction
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfRedactPrepareRequest {
    pub source_path: String,
    pub expected_source_sha256: String,
    pub areas: Vec<RedactAreaInput>,
}

/// Removes the content under the areas, verifies the candidate, and stages it.
#[tauri::command]
pub async fn pdf_redact_prepare_save(
    request: PdfRedactPrepareRequest,
    broker: State<'_, PathBroker>,
    app: AppHandle,
) -> Result<StagedToolSave<RedactReport>, ToolFailure> {
    let read_path = readable(&request.source_path, broker.inner())?;
    tauri::async_runtime::spawn_blocking(move || {
        let source = SourceFile {
            path: &request.source_path,
            read_path: Path::new(&read_path),
            expected_sha256: &request.expected_source_sha256,
        };
        let tokens = app.state::<PdfSaveTokenStore>();
        save_flow::prepare_redact_save(&tokens, source, &request.areas)
    })
    .await
    .map_err(lost)?
}

/// Reads the saved file back and checks that no content remains under any area.
#[tauri::command]
pub async fn pdf_redact_verify_file(
    path: String,
    areas: Vec<RedactAreaInput>,
    broker: State<'_, PathBroker>,
) -> Result<(), ToolFailure> {
    let read_path = readable(&path, broker.inner())?;
    tauri::async_runtime::spawn_blocking(move || {
        save_flow::verify_redacted_file(Path::new(&read_path), &areas)
    })
    .await
    .map_err(lost)?
}

// ---------------------------------------------------------------------------------------------
// Searchable copy
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfSearchablePrepareRequest {
    pub source_path: String,
    pub expected_source_sha256: String,
    pub pages: Vec<SearchablePage>,
}

/// Writes the recognised lines as an invisible text layer and stages the result.
#[tauri::command]
pub async fn pdf_searchable_prepare_save(
    request: PdfSearchablePrepareRequest,
    broker: State<'_, PathBroker>,
    app: AppHandle,
) -> Result<StagedToolSave<SearchableReport>, ToolFailure> {
    let read_path = readable(&request.source_path, broker.inner())?;
    tauri::async_runtime::spawn_blocking(move || {
        let source = SourceFile {
            path: &request.source_path,
            read_path: Path::new(&read_path),
            expected_sha256: &request.expected_source_sha256,
        };
        let tokens = app.state::<PdfSaveTokenStore>();
        save_flow::prepare_searchable_save(&tokens, source, &request.pages)
    })
    .await
    .map_err(lost)?
}
