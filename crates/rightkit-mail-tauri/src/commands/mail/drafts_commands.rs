// Draft save/lookup/delete commands: thin forwards to the engine's
// `drafts.*` methods (engine_api/drafts.rs). Same names, args and wire JSON.
use super::*;
use crate::commands::mail::bulk::ThreadRef;

/// Save the compose as a Gmail draft (create, or update when a draft id is
/// given). SafeMutation. Returns the Gmail draft id.
#[tauri::command]
pub async fn save_draft(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    req: SendReq,
    gmail_draft_id: Option<String>,
) -> Result<String, String> {
    let v = rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.save_draft",
        serde_json::json!({ "req": req, "gmail_draft_id": gmail_draft_id }),
    )
    .await?;
    serde_json::from_value(v).map_err(|e| format!("save_draft result: {e}"))
}

/// Find the Gmail draft id for a synced DRAFT message, so "Edit draft" can
/// reopen it and save updates in place (PUT-by-id) instead of duplicating.
#[tauri::command]
pub async fn find_draft_id(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    message_id: String,
) -> Result<Option<String>, String> {
    let v = rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.find_draft_id",
        serde_json::json!({ "account_id": account_id, "message_id": message_id }),
    )
    .await?;
    serde_json::from_value(v).map_err(|e| format!("find_draft_id result: {e}"))
}

/// Delete one Gmail draft by draft id (the compose window's Discard).
#[tauri::command]
pub async fn discard_gmail_draft(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    draft_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.discard_gmail_draft",
        serde_json::json!({ "account_id": account_id, "draft_id": draft_id }),
    )
    .await
    .map(|_| ())
}

/// Keep a compose draft in the encrypted database.
#[tauri::command]
pub async fn local_draft_put(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    id: String,
    draft: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.local_put",
        serde_json::json!({ "account_id": account_id, "id": id, "draft": draft }),
    )
    .await
    .map(|_| ())
}

/// The keys of the locally kept compose drafts.
#[tauri::command]
pub async fn local_draft_list(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(&engine, "drafts.local_list", serde_json::json!({})).await
}

/// One locally kept compose draft, if it is still there.
#[tauri::command]
pub async fn local_draft_get(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.local_get",
        serde_json::json!({ "account_id": account_id, "id": id }),
    )
    .await
}

/// Drop a locally kept compose draft.
#[tauri::command]
pub async fn local_draft_delete(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.local_delete",
        serde_json::json!({ "account_id": account_id, "id": id }),
    )
    .await
    .map(|_| ())
}

/// Permanently delete one or more drafts (Gmail delete plus local DRAFT label
/// drop; a Gmail failure queues a pending-op retry). ReversibleMutation. The
/// full procedure lives in `engine_api::drafts::delete_drafts`.
#[tauri::command]
pub async fn delete_drafts(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    refs: Vec<ThreadRef>,
) -> Result<(), String> {
    let refs: Vec<_> = refs
        .iter()
        .map(|r| serde_json::json!({ "account_id": r.account_id, "thread_id": r.thread_id }))
        .collect();
    rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.delete_drafts",
        serde_json::json!({ "refs": refs }),
    )
    .await
    .map(|_| ())
}
