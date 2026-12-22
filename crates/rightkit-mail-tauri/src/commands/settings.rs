//! Settings command surface: accounts, OAuth client creds, DB key rotation,
//! image policy, signatures, vacation, filters, label CRUD. Extracted (M6).

use super::*;
use rightkit_google_apis::oauth;
use tauri::State;

pub(crate) mod filters;
pub use filters::*;
pub(crate) mod gmail_labels;
pub(crate) mod mail_prefs;
pub use mail_prefs::*;
pub(crate) mod mail_settings;

#[tauri::command]
pub async fn set_google_client_id(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    client_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.set_google_client_id",
        serde_json::json!({ "client_id": client_id }),
    )
    .await
    .map(|_| ())
}

/// Append a line to `<data_dir>/diagnostics.log` (perf telemetry from the
/// frontend stall monitor + backend slow-op warnings). The caller supplies the
/// timestamp. Rotates to diagnostics.log.1 past 2 MB so it can't grow unbounded.
///
/// The line is routed through `rightkit_mail_engine::redact_diag_line` first so any
/// account emails or Gmail label identifiers in the payload are hashed /
/// bucketed before the line hits disk. The privacy page lets users attach
/// the local diagnostics log to a support email, so raw PII must not be
/// written here.
#[tauri::command]
pub async fn append_diag(line: String) -> Result<(), String> {
    run_blocking("append_diag", move || {
        let path = rightkit_mail_engine::diagnostics_log_path();
        let redacted = rightkit_mail_engine::redact_diag_line(&line);
        rightkit_mail_engine::append_rotating_log(
            &path,
            rightkit_mail_engine::logs::MAX_DIAGNOSTICS_BYTES,
            &redacted,
        )
        .map_err(|e| format!("diag write: {e}"))
    })
    .await?
}

/// Absolute path of the user's local data dir, so the FE can show where the logs
/// are and the user can hand a file off to support.
#[tauri::command]
pub fn data_dir_path() -> Result<String, String> {
    Ok(rightkit_mail_store::db::data_dir()
        .to_string_lossy()
        .into_owned())
}

#[tauri::command]
pub async fn has_google_client_id(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<bool, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.has_google_client_id",
        serde_json::json!({}),
    )
    .await?
    .as_bool()
    .ok_or_else(|| "client id: unexpected reply".to_string())
}

#[tauri::command]
pub async fn set_google_client_secret(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    client_secret: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.set_google_client_secret",
        serde_json::json!({ "client_secret": client_secret }),
    )
    .await
    .map(|_| ())
}

#[tauri::command]
pub async fn has_google_client_secret(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<bool, String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "settings.has_google_client_secret",
        serde_json::json!({}),
    )
    .await?
    .as_bool()
    .ok_or_else(|| "client secret: unexpected reply".to_string())
}
/// Accounts list (engine: `accounts.list_accounts`).
#[tauri::command]
pub async fn list_accounts(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    rightkit_mail_engine::engine::forward(&engine, "accounts.list_accounts", serde_json::json!({}))
        .await
}

/// Disconnect an account: delete its mail data + its refresh token. Keeps
/// settings (client id/secret) intact. The engine owns the one-transaction
/// removal and the best-effort post-commit cache and token cleanup.
#[tauri::command]
pub async fn remove_account(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<(), String> {
    rightkit_mail_engine::engine::forward(
        &engine,
        "accounts.remove_account",
        serde_json::json!({ "account_id": account_id }),
    )
    .await
    .map(|_| ())
}

/// The client id/secret the engine returned for an interactive flow.
fn flow_creds(v: &serde_json::Value) -> Result<(String, String), String> {
    let get = |k: &str| {
        v.get(k)
            .and_then(|s| s.as_str())
            .map(str::to_string)
            .ok_or_else(|| format!("flow credentials: missing {k}"))
    };
    Ok((get("client_id")?, get("client_secret")?))
}

/// Interactive OAuth: the engine supplies the client credentials, the shell
/// opens the browser and runs the PKCE loopback, then the engine persists the
/// refresh token to Credential Manager and the account row to SQLite.
#[tauri::command]
pub async fn add_account(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
) -> Result<serde_json::Value, String> {
    let creds =
        rightkit_mail_engine::engine::forward(&engine, "accounts.add_begin", serde_json::json!({}))
            .await?;
    let (client_id, client_secret) = flow_creds(&creds)?;
    let result = oauth::run_flow(client_id, client_secret).await?;
    rightkit_mail_engine::engine::forward(
        &engine,
        "accounts.add_complete",
        serde_json::json!({ "email": result.email, "refresh_token": result.refresh_token }),
    )
    .await
}

/// Re-run OAuth for an existing account without deleting its local database
/// rows. This refreshes the Credential Manager token and preserves the local
/// mirror, avoiding a full re-download just to fix auth.
#[tauri::command]
pub async fn reauth_account(
    engine: State<'_, rightkit_mail_engine::engine::Engine>,
    account_id: String,
) -> Result<serde_json::Value, String> {
    let creds = rightkit_mail_engine::engine::forward(
        &engine,
        "accounts.reauth_begin",
        serde_json::json!({ "account_id": account_id }),
    )
    .await?;
    let (client_id, client_secret) = flow_creds(&creds)?;
    let result = oauth::run_flow(client_id, client_secret).await?;
    rightkit_mail_engine::engine::forward(
        &engine,
        "accounts.reauth_complete",
        serde_json::json!({
            "account_id": account_id,
            "email": result.email,
            "refresh_token": result.refresh_token,
        }),
    )
    .await
}

// Image policy, tracker blocking, destructive flag, db-key rotation, account
// display metadata, and signature commands moved to mail_prefs.rs (L15).
// Gmail filter commands (block_sender through create_filter_full) moved to
// filters.rs (L15). Both re-exported above via `pub use`.
