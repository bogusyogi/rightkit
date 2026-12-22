use super::*;

#[tauri::command]
pub async fn get_vacation(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.get_vacation",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

/// Update the account's vacation responder (explicit Save click). SafeMutation —
/// it changes a live auto-reply, so it routes through the guard + audit.
#[tauri::command]
pub async fn update_vacation(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    vacation: rightkit_google_apis::mail_settings::Vacation,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.update_vacation",
        serde_json::json!({ "account_id": account_id, "vacation": vacation }),
    )
    .await
    .map(|_| ())
}

/// The account's verified forwarding addresses (read-only display). ReadOnly.
#[tauri::command]
pub async fn list_forwarding_addresses(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.list_forwarding_addresses",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}
