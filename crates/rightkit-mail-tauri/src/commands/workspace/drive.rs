use super::*;

#[tauri::command]
pub async fn list_drive_files(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    folder_id: Option<String>,
    query: Option<String>,
    page_token: Option<String>,
    shelf: Option<String>,
    mime_filter: Option<String>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.list_drive_files",
        serde_json::json!({ "account_id": account_id, "folder_id": folder_id, "query": query, "page_token": page_token, "shelf": shelf, "mime_filter": mime_filter }),
    )
    .await
}

/// Drive storage quota for the account (used / limit, in bytes-as-strings).
#[tauri::command]
pub async fn drive_storage_quota(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_storage_quota",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
}

/// Download a Drive file to the Downloads folder; returns the saved path.
#[tauri::command]
pub async fn drive_download(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    file_id: String,
    mime_type: String,
    filename: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_download",
        serde_json::json!({ "account_id": account_id, "file_id": file_id, "mime_type": mime_type, "filename": filename }),
    )
    .await
}

/// Convert a Drive file into an outgoing email attachment. Google-native docs
/// are exported to a portable format first.
#[tauri::command]
pub async fn drive_attach_file(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    file_id: String,
    mime_type: String,
    filename: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_attach_file",
        serde_json::json!({ "account_id": account_id, "file_id": file_id, "mime_type": mime_type, "filename": filename }),
    )
    .await
}

/// Largest upload whose base64 form, with its envelope, stays under the core
/// message bound (`core_ipc::MAX_PAYLOAD_BYTES`).
const MAX_DRIVE_UPLOAD_BYTES: usize = 45 * 1024 * 1024;

/// Upload a file to Drive (optionally under `parent_id`). SafeMutation (the new
/// file is reversible via trash). The bytes go to the engine as base64.
#[tauri::command]
pub async fn drive_upload(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    filename: String,
    mime_type: String,
    data: Vec<u8>,
    parent_id: Option<String>,
) -> Result<serde_json::Value, String> {
    if data.len() > MAX_DRIVE_UPLOAD_BYTES {
        return Err(format!("{filename} is too large to upload (max 45 MB)."));
    }
    let data_b64 = rightkit_crypto::base64_encode(&data);
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_upload",
        serde_json::json!({ "account_id": account_id, "filename": filename, "mime_type": mime_type, "data_b64": data_b64, "parent_id": parent_id }),
    )
    .await
}

/// Create a Drive folder (optionally under `parent_id`). SafeMutation.
#[tauri::command]
pub async fn drive_create_folder(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    name: String,
    parent_id: Option<String>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_create_folder",
        serde_json::json!({ "account_id": account_id, "name": name, "parent_id": parent_id }),
    )
    .await
}

/// Rename a Drive file or folder. SafeMutation (reversible).
#[tauri::command]
pub async fn drive_rename(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    file_id: String,
    new_name: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_rename",
        serde_json::json!({ "account_id": account_id, "file_id": file_id, "new_name": new_name }),
    )
    .await
}

/// Move a Drive file to a new parent folder. SafeMutation (reversible).
#[tauri::command]
pub async fn drive_move(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    file_id: String,
    new_parent: String,
    old_parent: Option<String>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_move",
        serde_json::json!({ "account_id": account_id, "file_id": file_id, "new_parent": new_parent, "old_parent": old_parent }),
    )
    .await
}

/// Move a Drive file to the trash (recoverable — never hard-deletes).
/// ReversibleMutation.
#[tauri::command]
pub async fn drive_trash(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    file_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_trash",
        serde_json::json!({ "account_id": account_id, "file_id": file_id }),
    )
    .await
    .map(|_| ())
}

/// Share a Drive file with a person by email at a role (reader/commenter/writer).
/// SafeMutation. Returns the new permission id.
#[tauri::command]
pub async fn drive_share(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    file_id: String,
    email: String,
    role: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_share",
        serde_json::json!({ "account_id": account_id, "file_id": file_id, "email": email, "role": role }),
    )
    .await
}

/// List a Drive file's sharing permissions (for the share-manager UI). Read-only.
#[tauri::command]
pub async fn drive_list_permissions(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    file_id: String,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_list_permissions",
        serde_json::json!({ "account_id": account_id, "file_id": file_id }),
    )
    .await
}

/// Revoke a sharing permission (remove someone's access). SafeMutation.
#[tauri::command]
pub async fn drive_revoke_permission(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    file_id: String,
    permission_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "workspace.drive_revoke_permission",
        serde_json::json!({ "account_id": account_id, "file_id": file_id, "permission_id": permission_id }),
    )
    .await
    .map(|_| ())
}
