//! Archive/download-all progress, folder badge counts, and outbox listing.
//! Split out of `mail.rs` (L3) to keep that module under the 400-line budget
//! after the async/spawn_blocking conversions — these commands are grouped
//! because they're all small, independent read (or tiny-write) surfaces the
//! sidebar/inbox chrome polls, not because they share call-path logic.
//! Since engine-split Move 8 every one forwards to the engine
//! (`archive.*` in `engine_api/status.rs`, `drafts.*` for the outbox).
use tauri::State;

/// Download-all archive progress for an account:
/// `{ total, with_body, active, full_archive }` (see `engine_api::status`).
#[tauri::command]
pub async fn archive_progress(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "archive.progress",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

/// Start (or resume) the background "Download all mail" archive for an account.
/// The paced, resumable fetch runs in the sync loop (`run_download_all_step`).
#[tauri::command]
pub async fn start_download_all(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "archive.start_download_all",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
    .map(|_| ())
}

/// Cancel an in-progress download-all (the cursor is kept so it can resume).
#[tauri::command]
pub async fn cancel_download_all(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "archive.cancel_download_all",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
    .map(|_| ())
}

/// Count of threads carrying a label (sidebar folder badges, e.g. DRAFT),
/// scoped to `account_id` when given so the badge matches the folder view.
#[tauri::command]
pub async fn folder_count(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    label: String,
    account_id: Option<String>,
) -> Result<i64, String> {
    let count = rightkit_mail_engine::engine::forward(
        &engine,
        "archive.folder_count",
        serde_json::json!({ "label": label, "account_id": account_id }),
    )
    .await?;
    count
        .as_i64()
        .ok_or_else(|| "folder_count: not a number".to_string())
}

#[tauri::command]
pub async fn list_outbox(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(&engine, "drafts.list_outbox", serde_json::json!({}))
        .await
}

#[tauri::command]
pub async fn cancel_outbox(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.cancel_outbox",
        serde_json::json!({ "id": id }),
    )
    .await
    .map(|_| ())
}

#[tauri::command]
pub async fn outbox_send_again(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "drafts.outbox_send_again",
        serde_json::json!({ "id": id }),
    )
    .await
    .map(|_| ())
}
