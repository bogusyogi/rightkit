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
