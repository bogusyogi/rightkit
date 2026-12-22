//! Gmail filter commands: block sender, list/delete, skip-inbox, and the full
//! filter builder. Split out of `settings.rs` (L15) to keep that module under
//! the 400-line cap — pure move, no behavior change.
use super::*;

/// Block a sender: create a Gmail filter that trashes future mail from them
/// (reversible — delete the filter in Gmail settings). ReversibleMutation.
#[tauri::command]
pub async fn block_sender(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    from_addr: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.block_sender",
        serde_json::json!({ "account_id": account_id, "from_addr": from_addr }),
    )
    .await
    .map(|_| ())
}

/// The account's Gmail filters (read-only, for the Settings list). ReadOnly.
#[tauri::command]
pub async fn list_filters(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.list_filters",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

/// Delete a Gmail filter by id. SafeMutation (reversible by recreating it).
#[tauri::command]
pub async fn delete_filter(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    filter_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.delete_filter",
        serde_json::json!({ "account_id": account_id, "filter_id": filter_id }),
    )
    .await
    .map(|_| ())
}

/// "Filter messages like this": archive future mail from a sender (skip Inbox).
/// ReversibleMutation (delete the filter to undo).
#[tauri::command]
pub async fn filter_skip_inbox(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    from_addr: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.filter_skip_inbox",
        serde_json::json!({ "account_id": account_id, "from_addr": from_addr }),
    )
    .await
    .map(|_| ())
}

/// The filter editor's arguments: the builder's, plus the filter being changed.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all(deserialize = "camelCase"))]
struct FilterChange {
    filter_id: String,
    #[serde(flatten)]
    form: FilterForm,
}

/// Change a Gmail filter (create the new one, then delete the old). ReversibleMutation.
#[tauri::command]
pub async fn replace_filter(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Json(body) = request.body() else {
        return Err("replace_filter: expected named arguments".to_string());
    };
    let change: FilterChange =
        serde_json::from_value(body.clone()).map_err(|e| format!("replace_filter: {e}"))?;
    let params = serde_json::to_value(&change).map_err(|e| format!("replace_filter: {e}"))?;
    rightkit_mail_engine::engine::forward(&engine, "settings.replace_filter", params)
        .await
        .map(|_| ())
}

/// The filter builder's arguments: camelCase from the window, snake_case to the engine.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all(deserialize = "camelCase"))]
struct FilterForm {
    account_id: String,
    from: String,
    to: String,
    subject: String,
    query: String,
    has_attachment: bool,
    add_labels: Vec<String>,
    remove_labels: Vec<String>,
}

/// Create a Gmail filter from the Settings filter builder (full criteria +
/// add/remove label actions). ReversibleMutation (delete the filter to undo).
#[tauri::command]
pub async fn create_filter_full(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Json(body) = request.body() else {
        return Err("create_filter_full: expected named arguments".to_string());
    };
    let form: FilterForm =
        serde_json::from_value(body.clone()).map_err(|e| format!("create_filter_full: {e}"))?;
    let params = serde_json::to_value(&form).map_err(|e| format!("create_filter_full: {e}"))?;
    rightkit_mail_engine::engine::forward(&engine, "settings.create_filter_full", params)
        .await
        .map(|_| ())
}
