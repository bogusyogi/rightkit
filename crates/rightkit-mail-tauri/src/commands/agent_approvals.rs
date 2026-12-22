//! The approval card's commands (send, forward and move to Trash). Only the
//! app's own webview can call them (they are Tauri commands, not agent
//! methods): listing pending approvals, reading the real draft for one card,
//! and the user's Approve and Deny. Each refuses while the app is locked.
//!
//! Since engine-split Move 7 these four only forward to the `approvals.*`
//! engine methods (`engine_api::approvals`), which run where the approval
//! store and the Gmail sender live: in the core process in process mode, in
//! this process otherwise. The decision functions are called from that one
//! file; nothing here decides anything. Over the private UI service the forward needs
//! the session secret, which only this process holds.
use super::*;

/// Pending approvals for the queue (no content). Sweeps expired ones first.
#[tauri::command]
pub async fn agent_approvals_pending(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(&engine, "approvals.pending", serde_json::json!({})).await
}

/// The card for one approval: what Gmail holds for the draft right now (a
/// delete: the thread, read locally by id).
#[tauri::command]
pub async fn agent_approval_card(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "approvals.card",
        serde_json::json!({ "id": id }),
    )
    .await
}

/// The user clicked Approve on the card that showed `content_hash` (a delete
/// card has none and passes an empty string).
#[tauri::command]
pub async fn agent_approval_approve(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    id: String,
    content_hash: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "approvals.approve",
        serde_json::json!({ "id": id, "content_hash": content_hash }),
    )
    .await
}

/// The user clicked Deny.
#[tauri::command]
pub async fn agent_approval_deny(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "approvals.deny",
        serde_json::json!({ "id": id }),
    )
    .await
}
