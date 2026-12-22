//! Mail display/behavior preferences: remote-image policy, tracker blocking,
//! destructive-action flag, DB key rotation, account display metadata, and
//! per-account signature. Split out of `settings.rs` (L15) to keep that
//! module under the 400-line cap — pure move, no behavior change.
use super::*;

/// Whether remote images load by default (Gmail/Kiwi behavior). Defaults to true
/// — only "false" turns it off. The reader still renders inside the sandbox+CSP.
#[tauri::command]
pub async fn get_image_policy(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<bool, String> {
    // An error stays an error: only a stored or default value is an answer.
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.get_image_policy",
        serde_json::json!({}),
    )
    .await?
    .as_bool()
    .ok_or_else(|| "image policy: unexpected reply".to_string())
}

#[tauri::command]
pub async fn set_image_policy(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    show: bool,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.set_image_policy",
        serde_json::json!({ "show": show }),
    )
    .await
    .map(|_| ())
}

#[tauri::command]
pub async fn clear_image_cache() -> Result<usize, String> {
    run_blocking(
        "clear_image_cache",
        rightkit_mail_engine::images::clear_cache,
    )
    .await?
}

/// Whether known email-tracker hosts are short-circuited to a placeholder in
/// the remote-image proxy (webimg::fetch_remote_image). Defaults to true
/// (DEFAULT ON) — only "false" turns it off. Mirrors get_image_policy's
/// "DB value wins, else default" shape.
#[tauri::command]
pub async fn get_block_trackers(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<bool, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.get_block_trackers",
        serde_json::json!({}),
    )
    .await?
    .as_bool()
    .ok_or_else(|| "block trackers: unexpected reply".to_string())
}

#[tauri::command]
pub async fn set_block_trackers(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    enabled: bool,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.set_block_trackers",
        serde_json::json!({ "enabled": enabled }),
    )
    .await
    .map(|_| ())
}

/// Whether destructive remote actions (permanent delete) are enabled. The UI
/// reads this to disable Empty Trash with an explanation instead of letting the
/// click fail at the guard. Off by default.
#[tauri::command]
pub async fn destructive_enabled(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<bool, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.destructive_enabled",
        serde_json::json!({}),
    )
    .await?
    .as_bool()
    .ok_or_else(|| "destructive flag: unexpected reply".to_string())
}

/// Rotate the SQLCipher database key (`PRAGMA rekey`) and update the stored
/// credential. Crash-safe (see `db::rekey`). Explicit user action from Settings.
/// The lock order and drain rules live in `engine_api::maintenance`.
#[tauri::command]
pub async fn rotate_db_key(
    engine: tauri::State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        rightkit_mail_engine::engine::ROTATE_DB_KEY,
        serde_json::json!({}),
    )
    .await
    .map(|_| ())
}

/// Update an account's display name + accent color (Settings → account card).
/// Local-only metadata. SafeMutation.
#[tauri::command]
pub async fn set_account_display(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    display_name: String,
    color: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.set_account_display",
        serde_json::json!({ "account_id": account_id, "display_name": display_name, "color": color }),
    )
    .await
    .map(|_| ())
}

/// Per-account signature text (settings key `signature:<account>`).
#[tauri::command]
pub async fn get_signature(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<String, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.get_signature",
        serde_json::json!({ "account_id": account_id }),
    )
    .await?
    .as_str()
    .map(str::to_string)
    .ok_or_else(|| "signature: unexpected reply".to_string())
}

#[tauri::command]
pub async fn set_signature(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
    text: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.set_signature",
        serde_json::json!({ "account_id": account_id, "text": text }),
    )
    .await
    .map(|_| ())
}
