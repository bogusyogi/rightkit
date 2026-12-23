//! Markdown folder index, reference inspection and pasted-asset commands: the bodies are
//! `crate::{markdown_index, markdown_resources}`.

use crate::markdown_index::{self, IndexedMarkdownFolderResult};
use crate::markdown_resources::{
    self, CommitMarkdownAssetRequest, MarkdownAssetTransactions, MarkdownResourceRequest,
    MarkdownResourceResult, RollbackMarkdownAssetRequest, SaveMarkdownAssetRequest,
    SavedMarkdownAsset,
};
use crate::WorkspaceError;
use serde::Deserialize;
use tauri::{AppHandle, Manager};

use super::blocking;
use super::path_broker::PathBroker;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexMarkdownFolderRequest {
    pub document_path: String,
    /// Folder enumeration is opt-in. Opening or analysing a Markdown document must never turn into
    /// a directory walk.
    pub explicit_consent: bool,
    #[serde(default = "default_recursive")]
    pub recursive: bool,
}

fn default_recursive() -> bool {
    true
}

#[tauri::command]
pub async fn index_markdown_folder(
    req: IndexMarkdownFolderRequest,
    app: AppHandle,
) -> Result<IndexedMarkdownFolderResult, WorkspaceError> {
    blocking(move || {
        markdown_index::index_consented_markdown_folder(
            app.state::<PathBroker>().inner(),
            &req.document_path,
            req.recursive,
            req.explicit_consent,
        )
    })
    .await
}

#[tauri::command]
pub async fn inspect_markdown_resources(
    document_path: String,
    requests: Vec<MarkdownResourceRequest>,
    app: AppHandle,
) -> Result<Vec<MarkdownResourceResult>, WorkspaceError> {
    // The request-count cap is checked inside, before any work.
    blocking(move || {
        markdown_resources::inspect_markdown_resources(
            app.state::<PathBroker>().inner(),
            &document_path,
            requests,
        )
    })
    .await
}

#[tauri::command]
pub async fn save_markdown_asset(
    req: SaveMarkdownAssetRequest,
    app: AppHandle,
) -> Result<SavedMarkdownAsset, WorkspaceError> {
    blocking(move || {
        markdown_resources::save_markdown_asset(
            req,
            app.state::<PathBroker>().inner(),
            app.state::<MarkdownAssetTransactions>().inner(),
        )
    })
    .await
}

#[tauri::command]
pub async fn rollback_markdown_asset(
    req: RollbackMarkdownAssetRequest,
    app: AppHandle,
) -> Result<bool, WorkspaceError> {
    blocking(move || {
        markdown_resources::rollback_markdown_asset(
            app.state::<MarkdownAssetTransactions>().inner(),
            &req.rollback_token,
        )
    })
    .await
}

#[tauri::command]
pub async fn commit_markdown_asset(
    req: CommitMarkdownAssetRequest,
    app: AppHandle,
) -> Result<bool, WorkspaceError> {
    blocking(move || {
        markdown_resources::commit_markdown_asset(
            app.state::<MarkdownAssetTransactions>().inner(),
            &req.rollback_token,
        )
    })
    .await
}
