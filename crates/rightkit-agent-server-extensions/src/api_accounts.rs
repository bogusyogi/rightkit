//! Account list and account selection API.
//!
//! Two account kinds, one list:
//! - `subscription`: a managed vendor-CLI profile (claude/codex). The vendor
//!   CLI owns the login; we expose only a label and non-secret identity.
//! - `api_key`: a registry entry in `accounts.json` whose key sits in the OS
//!   credential store. The key never appears in any response or in config.
//!
//! Selection is explicit: a session selection, else the project default, else
//! nothing. There is no automatic switching; a selection whose account has
//! disappeared resolves to "unavailable", never to some other account.
//!
//! Policy: docs/reports/2026-10-16-claude-subscription-third-party-use.md
//! (issue #34): unmodified vendor binary, no token reads, sign-in through the
//! vendor flow, API keys only via rightkit-credentials.
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::Json,
    routing::{delete, get, post, put},
    Router,
};
use rightkit_agents::driver_host::cli_runtime::account_identity::discover_claude_folders;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

use crate::api::lock_recover;
use crate::api::ExtensionsCtx;
use rightkit_agent_config::accounts::LinkedProfileStore;
use rightkit_agent_server_session::accounts::{accounts_err, os_keys, Ctx};
pub use rightkit_agent_server_session::accounts::{
    accounts_snapshot, record_new_session_account, validate_new_session_account, AccountView,
    AccountsSnapshot, ApiError, NewSessionAccount,
};

pub fn account_routes() -> Router<ExtensionsCtx> {
    Router::new()
        .route("/accounts", get(list_accounts))
        .route("/accounts/api-key", post(add_api_key_account))
        .route(
            "/accounts/api-key/{provider}/{slug}",
            delete(remove_api_key_account),
        )
        .route("/accounts/linked", post(link_profile_folder))
        .route(
            "/accounts/linked/{provider}/{label}",
            delete(unlink_profile_folder),
        )
        .route("/accounts/discover", get(discover_profile_folders))
        .route("/accounts/selection", get(get_selection))
        .route("/accounts/session/{session_id}", put(put_session_account))
        .route("/accounts/project-default", put(put_project_default))
}

async fn list_accounts() -> Result<Json<Value>, ApiError> {
    let keys = os_keys();
    let accounts = Ctx::live(&keys)?.list()?;
    Ok(Json(json!({ "accounts": accounts })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddApiKeyBody {
    label: String,
    provider: String,
    api_key: String,
}

async fn add_api_key_account(
    State(_state): State<ExtensionsCtx>,
    Json(body): Json<AddApiKeyBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let keys = os_keys();
    let ctx = Ctx::live(&keys)?;
    let entry = ctx.add_api_key(&body.label, &body.provider, &body.api_key)?;
    let account = ctx.find(&entry.id)?;
    Ok((StatusCode::CREATED, Json(json!({ "account": account }))))
}

async fn remove_api_key_account(
    Path((provider, slug)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let keys = os_keys();
    let id = rightkit_agent_config::accounts::api_key_account_id(&provider, &slug);
    Ctx::live(&keys)?.remove_api_key(&id)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkBody {
    provider: String,
    label: String,
    path: String,
}

async fn link_profile_folder(
    Json(body): Json<LinkBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let keys = os_keys();
    let account = Ctx::live(&keys)?.link_folder(&body.provider, &body.label, &body.path)?;
    Ok((StatusCode::CREATED, Json(json!({ "account": account }))))
}

/// Removes the link only; the folder and everything in it stay as they are.
async fn unlink_profile_folder(
    Path((provider, label)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let links = LinkedProfileStore::default_location().map_err(accounts_err)?;
    links.unlink(&provider, &label).map_err(accounts_err)?;
    Ok(Json(json!({ "ok": true })))
}

/// Looks for likely existing profile folders. Opens only `.claude.json` in each; links nothing.
async fn discover_profile_folders() -> Result<Json<Value>, ApiError> {
    let keys = os_keys();
    Ctx::live(&keys)?
        .discover(discover_claude_folders())
        .map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectionQuery {
    session_id: Option<String>,
    project: Option<String>,
}

async fn get_selection(Query(q): Query<SelectionQuery>) -> Result<Json<Value>, ApiError> {
    let keys = os_keys();
    Ctx::live(&keys)?
        .selection(q.session_id.as_deref(), q.project.as_deref())
        .map(Json)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectBody {
    /// `null` clears the selection.
    account_id: Option<String>,
    /// `false` when the chat has not run yet, which lifts the same-home rule (#343).
    #[serde(default)]
    thread_started: Option<bool>,
}

/// Whether the daemon holds a turn of this chat. A client's `threadStarted: false` cannot lift the
/// same-home rule over one. A history that cannot be read counts as a turn.
async fn session_has_run(state: &ExtensionsCtx, session_id: &str) -> bool {
    let live = state.get_session(session_id);
    let in_memory = live.as_ref().is_some_and(|live| {
        live.pending_admissions.load(Ordering::SeqCst) > 0
            || live.accepting_prompts.load(Ordering::SeqCst) > 0
    });
    if in_memory {
        return true;
    }
    let Some(storage) = state.storage.clone() else {
        return live
            .is_some_and(|live| !lock_recover(&live.transcript, "session.transcript").is_empty());
    };
    let id = session_id.to_string();
    tokio::task::spawn_blocking(move || {
        storage
            .blocking_lock()
            .session_ids_with_chat_history()
            .map(|ran| ran.contains(&id))
    })
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or(true)
}

async fn put_session_account(
    State(state): State<ExtensionsCtx>,
    Path(session_id): Path<String>,
    Json(body): Json<SelectBody>,
) -> Result<Json<Value>, ApiError> {
    let thread_started = if session_has_run(&state, &session_id).await {
        Some(true)
    } else {
        body.thread_started
    };
    let keys = os_keys();
    Ctx::live(&keys)?.set_session(&session_id, body.account_id.as_deref(), thread_started)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectDefaultBody {
    project: String,
    account_id: Option<String>,
}

async fn put_project_default(
    Json(body): Json<ProjectDefaultBody>,
) -> Result<Json<Value>, ApiError> {
    let keys = os_keys();
    Ctx::live(&keys)?.set_project(&body.project, body.account_id.as_deref())?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_turn_the_daemon_holds_cannot_be_called_not_started() {
        let mut storage = rightkit_agent_engine_storage::Storage::open_in_memory().unwrap();
        storage
            .append_event("ran", "userMessageSubmitted", r#"{"text":"hello"}"#)
            .unwrap();
        let state = crate::scratch_state::scratch_daemon()
            .with_storage(crate::api::SharedStorage::new(storage));
        let state = crate::ctx_of(&state);
        assert!(session_has_run(&state, "ran").await);
        assert!(!session_has_run(&state, "new").await);
    }
}
