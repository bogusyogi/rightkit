//! Mail command surface: threads, sync, search, labels, attachments, drafts, outbox, send.
mod archive_status;
pub use archive_status::*;
mod bulk;
pub use bulk::*;
mod compose_assets;
pub use compose_assets::*;
mod drafts_commands;
pub use drafts_commands::*;
mod held;
pub use held::*;
mod sync_commands;
use super::*;
use rightkit_mail::search::SearchCursor;
pub use sync_commands::*;
use tauri::State;
/// Which page of the list to read; every field is optional.
#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListPage {
    unread_only: Option<bool>,
    sort: Option<String>,
    before: Option<SearchCursor>,
    limit: Option<usize>,
}

#[tauri::command]
pub async fn list_threads(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: Option<String>,
    label: String,
    category: Option<String>,
    page: Option<ThreadListPage>,
) -> Result<serde_json::Value, String> {
    let page = page.unwrap_or_default();
    let before = page.before.map(|c| {
        serde_json::json!({
            "last_message_at": c.last_message_at,
            "account_id": c.account_id,
            "thread_id": c.thread_id,
        })
    });
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.list_threads",
        serde_json::json!({
            "account_id": account_id,
            "label": label,
            "category": category,
            "unread_only": page.unread_only.unwrap_or(false),
            "sort": page.sort,
            "before": before,
            "limit": page.limit,
        }),
    )
    .await
}
/// How many local threads the list scope holds.
#[tauri::command]
pub async fn count_threads(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: Option<String>,
    label: String,
    category: Option<String>,
    unread_only: Option<bool>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.count_threads",
        serde_json::json!({
            "account_id": account_id,
            "label": label,
            "category": category,
            "unread_only": unread_only.unwrap_or(false),
        }),
    )
    .await
}
/// The active account's full label catalog (system + custom) with counts — the
/// data the sidebar renders instead of a hardcoded folder list.
#[tauri::command]
pub async fn list_labels(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.list_labels",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}
#[tauri::command]
pub async fn unread_counts(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(&engine, "mail.unread_counts", serde_json::json!({}))
        .await
}
#[tauri::command]
pub async fn get_thread(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    thread_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.get_thread",
        serde_json::json!({ "account_id": account_id, "thread_id": thread_id }),
    )
    .await
}
/// Server-side Gmail search was retired 2026-06-18; search now runs locally
/// only, via this command.
#[tauri::command]
pub async fn search_threads(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    query: String,
    account_id: Option<String>,
    label: Option<String>,
    category: Option<String>,
    before: Option<SearchCursor>,
    offset: Option<usize>,
) -> Result<serde_json::Value, String> {
    let before = before.map(|c| {
        serde_json::json!({
            "last_message_at": c.last_message_at,
            "account_id": c.account_id,
            "thread_id": c.thread_id,
        })
    });
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.search_threads",
        serde_json::json!({
            "query": query,
            "account_id": account_id,
            "label": label,
            "category": category,
            "before": before,
            "offset": offset,
        }),
    )
    .await
}
/// Mark a thread read locally and remotely, queueing retry on remote failure.
#[tauri::command]
pub async fn mark_thread_read(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    thread_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.mark_thread_read",
        serde_json::json!({ "account_id": account_id, "thread_id": thread_id }),
    )
    .await
    .map(|_| ())
}
/// Mark a thread unread (local + best-effort Gmail). SafeMutation.
#[tauri::command]
pub async fn mark_thread_unread(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    thread_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.mark_thread_unread",
        serde_json::json!({ "account_id": account_id, "thread_id": thread_id }),
    )
    .await
    .map(|_| ())
}
/// Archive a thread: remove INBOX (reversible — stays in All Mail). Local +
/// best-effort Gmail. ReversibleMutation.
#[tauri::command]
pub async fn archive_thread(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    thread_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.archive_thread",
        serde_json::json!({ "account_id": account_id, "thread_id": thread_id }),
    )
    .await
    .map(|_| ())
}
/// Trash a thread: move to Trash (reversible — recoverable for 30 days). Local +
/// best-effort Gmail. ReversibleMutation (NOT permanent delete).
#[tauri::command]
pub async fn trash_thread(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    thread_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.trash_thread",
        serde_json::json!({ "account_id": account_id, "thread_id": thread_id }),
    )
    .await
    .map(|_| ())
}
/// Mute a thread: archive plus a local-only "MUTED" marker (Gmail has no true
/// mute). ReversibleMutation. See `engine_api::mutations`.
#[tauri::command]
pub async fn mute_thread(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    thread_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.mute_thread",
        serde_json::json!({ "account_id": account_id, "thread_id": thread_id }),
    )
    .await
    .map(|_| ())
}
/// Unmute a thread: drop the local "MUTED" marker. SafeMutation, local only.
#[tauri::command]
pub async fn unmute_thread(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    thread_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.unmute_thread",
        serde_json::json!({ "account_id": account_id, "thread_id": thread_id }),
    )
    .await
    .map(|_| ())
}
