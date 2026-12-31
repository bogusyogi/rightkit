//! Guest links (`{app} share`): a token scoped to one session.
//!
//! The owner (the daemon bearer) mints a share for one session. Its token lets
//! a guest follow that session's events and, only when granted, answer its
//! tool approvals. Nothing else: no other session, no message, no setting.
//!
//! Shares live in memory only. The daemon keeps the SHA-256 of each token,
//! never the token, and every share dies with the daemon process (a restart
//! revokes them all, as it rotates the owner token). A share expires at its
//! deadline and can be revoked early; either ends the answers it still has open, the event
//! stream included (`auth::until_ended`). The routes exist only on a host that turns
//! `host_options::guest_shares` on.

use axum::extract::{Extension, Path};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};

pub use rightkit_agent_server_host::guest_share_store::{
    guest_allows, mint, mint_for, prune, resolve, revoke, revoke_session, shares, GuestContext,
    LanOrigin, Share, DEFAULT_TTL_SECS, MAX_TTL_SECS, MIN_TTL_SECS,
};

// ---------- routes (owner only: `guest_allows` refuses them to guests) ----------

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct CreateShareRequest {
    expires_in_secs: Option<u64>,
    can_approve: bool,
}

/// The LAN listener's address (`serve --lan`), when one is up.
pub static LAN_ADDR: std::sync::OnceLock<std::net::SocketAddr> = std::sync::OnceLock::new();

fn share_url(base: &str, token: &str, session_id: &str) -> String {
    format!(
        "{}/web#token={token}&session={}",
        base.trim_end_matches('/'),
        encode_component(session_id)
    )
}

fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

async fn create_share(
    Path(id): Path<String>,
    axum::extract::State(state): axum::extract::State<crate::api::DaemonState>,
    body: Option<Json<CreateShareRequest>>,
) -> Response {
    // The routes are mounted only on a host that turned shares on; a second check here keeps a
    // router assembled some other way from minting a credential.
    if !crate::host_options::guest_shares() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if state.get_session(&id).is_none() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": {"code": "not_found", "message": "no live session with that id; open or resume it first"}})),
        )
            .into_response();
    }
    let body = body.map(|Json(body)| body).unwrap_or_default();
    let ttl = body.expires_in_secs.unwrap_or(DEFAULT_TTL_SECS);
    match mint(&id, ttl, body.can_approve) {
        Ok((share_id, token, expires_at)) => {
            // The token is never logged: only the share id.
            tracing::info!(
                event = "guest_share_created",
                share = %share_id,
                session = %id,
                can_approve = body.can_approve,
                "guest share"
            );
            // The LAN listener is plain HTTP and refuses approval links, so
            // none is offered for one.
            let lan_url = LAN_ADDR
                .get()
                .filter(|_| !body.can_approve)
                .map(|addr| share_url(&format!("http://{addr}"), &token, &id));
            Json(serde_json::json!({
                "shareId": share_id,
                "sessionId": id,
                "token": token,
                "canApprove": body.can_approve,
                "expiresAt": expires_at,
                "path": share_url("", &token, &id),
                "lanUrl": lan_url,
            }))
            .into_response()
        }
        Err(message) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": {"code": "share_failed", "message": message}})),
        )
            .into_response(),
    }
}

async fn list_shares() -> Json<serde_json::Value> {
    let mut list = shares();
    prune(&mut list);
    Json(serde_json::json!({
        "shares": list.iter().map(|share| serde_json::json!({
            "shareId": share.id,
            "sessionId": share.session_id,
            "canApprove": share.can_approve,
            "createdAt": share.created_at,
            "expiresAt": share.expires_at,
        })).collect::<Vec<_>>(),
        "lanAddress": LAN_ADDR.get().map(|addr| addr.to_string()),
    }))
}

async fn revoke_share(Path(id): Path<String>) -> Response {
    if !revoke(&id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    tracing::info!(event = "guest_share_revoked", share = %id, "guest share");
    Json(serde_json::json!({"revoked": true, "shareId": id})).into_response()
}

pub async fn whoami(guest: Option<Extension<GuestContext>>) -> Json<serde_json::Value> {
    match guest {
        Some(Extension(guest)) => Json(serde_json::json!({
            "guest": true,
            "shareId": guest.share_id,
            "sessionId": guest.session_id,
            "canApprove": guest.can_approve,
            "expiresAt": guest.expires_at,
        })),
        None => Json(serde_json::json!({"guest": false})),
    }
}

pub fn share_routes() -> Router<crate::api::DaemonState> {
    Router::new()
        .route("/sessions/{id}/shares", post(create_share))
        .route("/shares", get(list_shares))
        .route("/shares/{id}", delete(revoke_share))
        .route("/guest/whoami", get(whoami))
}
