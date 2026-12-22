use super::*;

/// Fetch recent inbox for one account (engine: `accounts.sync_account`).
/// Returns how many messages were applied.
#[tauri::command]
pub async fn sync_account(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<usize, String> {
    let v = rightkit_mail_engine::engine::forward(
        &engine,
        "accounts.sync_account",
        serde_json::json!({ "account_id": account_id }),
    )
    .await?;
    serde_json::from_value(v).map_err(|e| format!("sync_account result: {e}"))
}

/// Pagination: fetch the next page of OLDER messages for a scope and upsert them
/// into the local mirror. `before_ms` = oldest message time currently shown;
/// `label` is any Gmail label id or the pseudo-scope `ALL_MAIL`. Returns how
/// many messages were fetched (0 = no older mail). Scope mapping, limit clamp
/// and the upsert live in the engine (`accounts.load_older`).
#[tauri::command]
pub async fn load_older(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    label: String,
    before_ms: i64,
    limit: u32,
) -> Result<usize, String> {
    let v = rightkit_mail_engine::engine::forward(
        &engine,
        "accounts.load_older",
        serde_json::json!({
            "account_id": account_id,
            "label": label,
            "before_ms": before_ms,
            "limit": limit,
        }),
    )
    .await?;
    serde_json::from_value(v).map_err(|e| format!("load_older result: {e}"))
}

/// Sync every connected account, then return the unified thread list.
#[tauri::command]
pub async fn sync_all(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(&engine, "accounts.sync_all", serde_json::json!({})).await
}
