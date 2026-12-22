use super::*;

#[tauri::command]
pub async fn gmail_create_label(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    name: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.gmail_create_label",
        serde_json::json!({ "account_id": account_id, "name": name }),
    )
    .await
}

/// Rename a custom Gmail label. SafeMutation (reversible by renaming back).
#[tauri::command]
pub async fn gmail_rename_label(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    label_id: String,
    new_name: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.gmail_rename_label",
        serde_json::json!({ "account_id": account_id, "label_id": label_id, "new_name": new_name }),
    )
    .await
    .map(|_| ())
}

/// Delete a custom Gmail label (the label only — messages are untouched).
/// ReversibleMutation.
#[tauri::command]
pub async fn gmail_delete_label(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    label_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.gmail_delete_label",
        serde_json::json!({ "account_id": account_id, "label_id": label_id }),
    )
    .await
    .map(|_| ())
}

/// Set a custom label's color (Gmail palette hex pair). SafeMutation.
#[tauri::command]
pub async fn gmail_set_label_color(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    label_id: String,
    background: String,
    text: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.gmail_set_label_color",
        serde_json::json!({ "account_id": account_id, "label_id": label_id, "background": background, "text": text }),
    )
    .await
    .map(|_| ())
}
