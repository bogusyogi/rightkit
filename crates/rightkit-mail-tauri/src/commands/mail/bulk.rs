//! Bulk label changes and thread extras. Since engine-split Move 8 every command here
//! only forwards to the engine (`mail.bulk_action`, `mail.relabel`, `mail.thread_labels`,
//! `mail.list_aliases`, `mail.snooze_thread`, `mail.unsnooze_thread` in
//! `engine_api/bulk.rs`; `schedule_send` goes to `drafts.schedule_send`). The bulk handlers keep the guard classes, the remote-first pending-op retry and
//! the local state changes. `action_spec` and `apply_local_action` live there too.
use super::*;
use serde::Deserialize;

#[derive(Clone, Deserialize)]
pub struct ThreadRef {
    pub account_id: String,
    pub thread_id: String,
}

/// Apply one reversible/safe action to many threads (multi-select bulk ops:
/// archive / trash / restore / mark read / unread). Selection can span accounts;
/// each account's messages get a single batchModify so 50 selected threads cost
/// one remote call per account, not 50. Remote writes are attempted first; on
/// failure each thread is enqueued in pending_ops for retry, then local state
/// is updated optimistically so the UI reflects the intent without waiting for
/// the remote round-trip to succeed.
#[tauri::command]
pub async fn bulk_action(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    refs: Vec<ThreadRef>,
    action: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.bulk_action",
        serde_json::json!({ "refs": refs_json(&refs), "action": action }),
    )
    .await
}

/// Reverse the label changes `bulk_action` or `relabel` reported.
#[tauri::command]
pub async fn undo_labels(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    changes: serde_json::Value,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.undo_labels",
        serde_json::json!({ "changes": changes }),
    )
    .await
    .map(|_| ())
}

fn refs_json(refs: &[ThreadRef]) -> Vec<serde_json::Value> {
    refs.iter()
        .map(|r| serde_json::json!({ "account_id": r.account_id, "thread_id": r.thread_id }))
        .collect()
}

/// The labels carried by a thread, for the reader's label chips.
#[tauri::command]
pub async fn thread_labels(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    thread_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.thread_labels",
        serde_json::json!({ "account_id": account_id, "thread_id": thread_id }),
    )
    .await
}

#[tauri::command]
pub async fn list_aliases(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.list_aliases",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

#[tauri::command]
pub async fn snooze_thread(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    thread_id: String,
    until_ms: i64,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.snooze_thread",
        serde_json::json!({ "account_id": account_id, "thread_id": thread_id, "until_ms": until_ms }),
    )
    .await
}

#[tauri::command]
pub async fn unsnooze_thread(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    thread_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.unsnooze_thread",
        serde_json::json!({ "account_id": account_id, "thread_id": thread_id }),
    )
    .await
}

/// Schedule a message to send at `send_at` (epoch ms). The background scheduler
/// dispatches it once due **while the app is running**. ReversibleMutation (it's
/// a deferred send) + a durable outbox row; no network call happens here.
#[tauri::command]
pub async fn schedule_send(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    req: SendReq,
    send_at: i64,
    local_draft_id: Option<String>,
    gmail_draft_id: Option<String>,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.schedule_send",
        serde_json::json!({
            "req": req,
            "send_at": send_at,
            "local_draft_id": local_draft_id,
            "gmail_draft_id": gmail_draft_id,
        }),
    )
    .await
    .map(|_| ())
}

/// Apply arbitrary label add/remove to threads — Move to (add label + remove
/// INBOX) and Label as (add label). Remote batchModify succeeds first, then
/// local labels are updated. Reversible when it removes INBOX, else Safe.
#[tauri::command]
pub async fn relabel(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    refs: Vec<ThreadRef>,
    add_labels: Vec<String>,
    remove_labels: Vec<String>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "mail.relabel",
        serde_json::json!({
            "refs": refs_json(&refs),
            "add_labels": add_labels,
            "remove_labels": remove_labels,
        }),
    )
    .await
}
