//! Folder text search commands. One search at a time per window: a new start cancels the
//! window's running search. Batches go only to the window that started the search.

use crate::folder_search::{
    run_folder_search, FolderSearchBatch, FolderSearchBatchEvent, FolderSearchRequest,
};
use crate::{Db, WorkspaceError};
use tauri::{Emitter, EventTarget, Manager, State, WebviewWindow};

use super::path_broker::PathBroker;

pub use crate::folder_search::FolderSearches;

pub const FOLDER_SEARCH_BATCH_EVENT: &str = "folder-search-batch";

/// Start a search in this window. Resolves when the search has finished or stopped.
/// Batches arrive as `folder-search-batch` events; the final batch carries `end`.
#[tauri::command]
pub async fn folder_search_start(
    window: WebviewWindow,
    search_id: u32,
    root: String,
    query: String,
    match_case: bool,
    whole_word: bool,
    pattern: bool,
) -> Result<(), WorkspaceError> {
    let label = window.label().to_string();
    let searches = window.state::<FolderSearches>();
    let cancel = searches.begin(&label, search_id);

    let request = FolderSearchRequest {
        root,
        query,
        match_case,
        whole_word,
        pattern,
    };
    let emit_app = window.app_handle().clone();
    let emit_label = label.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let db = emit_app.state::<Db>();
        let grants = emit_app.state::<PathBroker>();
        let mut emit = |batch: FolderSearchBatch| {
            emit_app
                .emit_to(
                    EventTarget::webview_window(emit_label.clone()),
                    FOLDER_SEARCH_BATCH_EVENT,
                    FolderSearchBatchEvent { search_id, batch },
                )
                .is_ok()
        };
        run_folder_search(&request, &db, &*grants, &cancel, &mut emit)
    })
    .await;

    searches.finish(&label, search_id);
    match outcome {
        Ok(result) => result,
        Err(_) => Err(WorkspaceError::Other(
            "The search stopped unexpectedly. Try again.".to_string(),
        )),
    }
}

/// Stop this window's search if it is `search_id`. Stopping a finished search does nothing.
#[tauri::command]
pub fn folder_search_cancel(
    window: WebviewWindow,
    searches: State<'_, FolderSearches>,
    search_id: u32,
) {
    searches.cancel(window.label(), search_id);
}

/// The id of this window's search that is still registered, if any.
#[tauri::command]
pub fn folder_search_running(
    window: WebviewWindow,
    searches: State<'_, FolderSearches>,
) -> Option<u32> {
    searches.running(window.label())
}
