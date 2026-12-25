//! Delegated coding requests (work order DEL-3, RightKit handoff R23).
//!
//! Prana hands a coding task to this daemon through the authenticated transport it already has:
//! `POST /delegations/coding`. The request carries a correlation id and an idempotency id, the
//! authorised principal and device, the workspace, the intent, an effect ceiling and the call,
//! time and concurrency limits. The answer names the native session id and a durable receipt. A
//! repeated idempotency id returns the same session and the same receipt; the same id with a
//! different payload is refused (`409`). CodeRight alone settles effects: the session is started
//! with an effect ceiling that holds every effect for approval (`ask`) or allows none
//! (`read_only`); a held effect is approved through the session's own approval route (for a phone
//! or Prana, with the device proof of `approvals.rs`) and this file never approves, never
//! installs a grant and never runs a tool.
//!
//! Off until a host turns it on with `set_delegation(true)`. CodeRight without Prana is
//! unchanged: nothing here runs unless the route is called.
//!
//! WRITTEN UP TO PULSE P5 (Prana hands coding work to CodeRight; Pulse's typed coding scope,
//! window CW3-A). Marked, not guessed:
//! - the effect-ceiling vocabulary: only `read_only` and `ask` are accepted here; any other word
//!   is refused as `effect_ceiling_unknown` until Pulse names its scopes;
//! - whether the principal and device are authorised to delegate is Pulse's decision; this file
//!   records them in the receipt and requires them, it does not authorise them;
//! - the result record (terminal status, artifact references, verification status, usage):
//!   `GET /sessions/{id}/delegation` answers with explicit uncertainty until the result schema is
//!   agreed; it never reports a terminal status it did not read.

use crate::api::{now_iso, CreateSession, DaemonState, PostMessage};
use crate::api_permissions::enforce_trusted_source_authority;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Json,
};

use super::idempotency::run_idempotent;
use super::lifecycle::{create_session_handler, CreateSessionError};

static DELEGATION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turns the delegation route on or off. Off by default; a host turns it on once the delegation
/// journey passes (work order DEL-3, journey CJ-42).
pub fn set_delegation(on: bool) {
    DELEGATION.store(on, std::sync::atomic::Ordering::SeqCst);
}

/// Whether the daemon accepts delegated coding requests.
pub fn delegation() -> bool {
    DELEGATION.load(std::sync::atomic::Ordering::SeqCst)
}

/// The idempotency scope of delegations. They have no session yet when the key is claimed.
const DELEGATION_SCOPE: &str = "delegations";
const DELEGATION_OPERATION: &str = "delegate_coding";
const MAX_FIELD_BYTES: usize = 256;
const MAX_INTENT_BYTES: usize = 64 * 1024;

#[derive(serde::Deserialize, serde::Serialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DelegationPrincipal {
    /// The authorised principal the work is done for.
    id: String,
    /// The paired device the request came through.
    device_id: String,
}

/// Limits the caller asks for. Every one is optional and none has a default: a number the owner
/// never named is not invented here (the measured values wait on MSR-0).
#[derive(serde::Deserialize, serde::Serialize, Clone, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DelegationLimits {
    #[serde(default)]
    max_calls: Option<u32>,
    #[serde(default)]
    max_seconds: Option<u64>,
    #[serde(default)]
    max_concurrency: Option<u32>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DelegationRequest {
    /// Ties the request to the parent task on the caller's side. Not part of the payload digest,
    /// so a retry under a new correlation id is still the same request.
    correlation_id: String,
    idempotency_id: String,
    principal: DelegationPrincipal,
    workspace_root: String,
    intent: String,
    effect_ceiling: String,
    #[serde(default)]
    limits: DelegationLimits,
}

type DelegationRefusal = (StatusCode, Json<serde_json::Value>);

fn refusal(status: StatusCode, code: &str, detail: &str, retryable: bool) -> DelegationRefusal {
    (
        status,
        Json(serde_json::json!({
            "schemaVersion": crate::host_identity::schema("error.v1"),
            "code": code,
            "error": code,
            "detail": detail,
            "correlationId": rightkit_agent_engine_protocol::uuid_v7(),
            "retryable": retryable,
            "effectState": "none",
            "remediation": serde_json::Value::Null,
            "ok": false,
        })),
    )
}

fn field_ok(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_FIELD_BYTES
        && !value.chars().any(char::is_control)
}

/// The create-request fields an effect ceiling means, or `None` for a word this build does not
/// know (Pulse P5 names the rest).
fn ceiling_settings(ceiling: &str) -> Option<(bool, &'static str)> {
    match ceiling {
        // No effect at all: the read-only toolset.
        "read_only" => Some((true, "plan")),
        // Every effect is held for an approval; nothing is allowed on the session's own word.
        "ask" => Some((false, "ask")),
        _ => None,
    }
}

fn status_of(error: &CreateSessionError) -> StatusCode {
    match error {
        CreateSessionError::Status(status) => *status,
        CreateSessionError::Refused { status, .. } => *status,
        CreateSessionError::Account { status, .. } => *status,
    }
}

/// The first characters of a delegated session's id.
const SESSION_PREFIX: &str = "del-";

/// Whether this is a delegated session. Its ceiling holds every effect for an approval (or
/// allows none), so a stored allow rule does not apply to it or to its sub-agents.
pub(crate) fn is_delegated(session_id: &str) -> bool {
    session_id.starts_with(SESSION_PREFIX)
}

/// The native session id of one delegation: derived from the idempotency id and the payload
/// digest, so a retry after a partial start finds its own session and a different payload under
/// the same id can never attach to it.
fn delegated_session_id(idempotency_id: &str, digest: &str) -> String {
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    hasher.update(idempotency_id.as_bytes());
    hasher.update(b"\n");
    hasher.update(digest.as_bytes());
    let hex = hasher.finalize();
    format!("{SESSION_PREFIX}{}", &hex[..std::cmp::min(32, hex.len())])
}

/// `POST /delegations/coding`.
pub(crate) async fn start_delegated_coding(
    State(state): State<DaemonState>,
    headers: HeaderMap,
    Json(body): Json<DelegationRequest>,
) -> Result<Json<serde_json::Value>, DelegationRefusal> {
    if !delegation() {
        return Err(refusal(
            StatusCode::NOT_FOUND,
            "delegation_route_off",
            "delegated coding requests are not enabled on this host",
            false,
        ));
    }
    enforce_trusted_source_authority(&headers).map_err(|status| {
        refusal(
            status,
            "untrusted_source",
            "a delegated request is accepted only from a trusted source",
            false,
        )
    })?;
    let invalid = |detail: &str| refusal(StatusCode::BAD_REQUEST, "invalid_request", detail, false);
    if !field_ok(&body.correlation_id)
        || !field_ok(&body.idempotency_id)
        || !field_ok(&body.principal.id)
        || !field_ok(&body.principal.device_id)
    {
        return Err(invalid(
            "correlationId, idempotencyId and the principal and device ids must be short, non-empty text",
        ));
    }
    let workspace_root = body.workspace_root.trim().to_string();
    if workspace_root.is_empty() || !std::path::Path::new(&workspace_root).is_absolute() {
        return Err(invalid("workspaceRoot must be an absolute path"));
    }
    if body.intent.trim().is_empty() || body.intent.len() > MAX_INTENT_BYTES {
        return Err(invalid(
            "intent must be non-empty text within the size limit",
        ));
    }
    let Some((safe_mode, permission_mode)) = ceiling_settings(body.effect_ceiling.trim()) else {
        return Err(refusal(
            StatusCode::BAD_REQUEST,
            "effect_ceiling_unknown",
            "this build accepts the effect ceilings read_only and ask only",
            false,
        ));
    };
    if body.limits.max_calls == Some(0)
        || body.limits.max_seconds == Some(0)
        || body.limits.max_concurrency == Some(0)
    {
        return Err(invalid("a limit that is named must be greater than zero"));
    }

    // The payload digest leaves out the correlation id and the idempotency id: a retry that
    // changes only those is the same request; anything else changes the digest.
    let canonical = serde_json::json!({
        "principal": body.principal,
        "workspaceRoot": workspace_root,
        "intent": body.intent,
        "effectCeiling": body.effect_ceiling.trim(),
        "limits": body.limits,
    });
    let digest = super::idempotency::request_digest(DELEGATION_OPERATION, &canonical);
    let session_id = delegated_session_id(&body.idempotency_id, &digest);
    let idempotency_id = body.idempotency_id.clone();
    let storage = state.storage.clone();

    let outcome = run_idempotent(
        storage,
        DELEGATION_SCOPE,
        DELEGATION_OPERATION,
        Some(idempotency_id),
        digest,
        || {
            start_session_once(
                state,
                headers,
                body,
                workspace_root,
                session_id,
                safe_mode,
                permission_mode,
            )
        },
    )
    .await;
    outcome.map_err(|status| match status {
        StatusCode::CONFLICT => refusal(
            status,
            "delegation_conflict",
            "this idempotency id was used for a different request, or its first attempt has no proven outcome",
            false,
        ),
        StatusCode::SERVICE_UNAVAILABLE => refusal(
            status,
            "delegation_unavailable",
            "the delegation could not be recorded or started; retry with the same idempotency id",
            true,
        ),
        other => refusal(
            other,
            "delegation_refused",
            "the session could not be started for this request",
            other.is_server_error(),
        ),
    })
}

/// Creates the delegated session (or finds the one an earlier partial attempt made) and posts the
/// intent as its first message, once. Returns the durable receipt.
async fn start_session_once(
    state: DaemonState,
    headers: HeaderMap,
    body: DelegationRequest,
    workspace_root: String,
    session_id: String,
    safe_mode: bool,
    permission_mode: &'static str,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let first_line = body.intent.lines().next().unwrap_or("").trim();
    let title: String = format!("Delegated: {first_line}")
        .chars()
        .take(80)
        .collect();
    let mut create = serde_json::json!({
        "id": session_id,
        "workspaceRoot": workspace_root,
        "title": title,
        "safeMode": safe_mode,
        "permissionMode": permission_mode,
    });
    // `maxCalls` is the one limit the session create path has a field for (its iteration
    // budget). The time and concurrency limits are recorded in the receipt, not enforced here.
    if let Some(max_calls) = body.limits.max_calls {
        create["maxIterations"] = serde_json::json!(max_calls);
    }
    let create: CreateSession = serde_json::from_value(create).map_err(|error| {
        tracing::error!(%error, "delegation: the create request did not build");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    match create_session_handler(State(state.clone()), Json(create)).await {
        Ok(_) => {}
        // An earlier attempt created this session and stopped before its first message: carry on.
        Err(error) if status_of(&error) == StatusCode::CONFLICT => {}
        Err(error) => return Err(status_of(&error)),
    }
    // The accepted-message body is the caller's receipt on the message route; this route
    // answers with the delegation receipt below, so only the refusal is carried on.
    let Json(_accepted) = super::messages::post_message(
        State(state),
        Path(session_id.clone()),
        headers,
        Json(PostMessage {
            text: body.intent.clone(),
            // The caller cannot answer sandbox grant questions: they fail closed.
            sandbox_grant_prompts: Some(false),
            nonce: Some(body.idempotency_id.clone()),
            attachments: None,
            upload_ids: Vec::new(),
            references: Vec::new(),
            workspace_root: Some(workspace_root.clone()),
            client_id: None,
        }),
    )
    .await
    .map_err(|(status, _)| status)?;
    Ok(Json(serde_json::json!({
        "schemaVersion": crate::host_identity::schema("delegation_receipt.v1"),
        "receiptId": rightkit_agent_engine_protocol::uuid_v7(),
        "correlationId": body.correlation_id,
        "idempotencyId": body.idempotency_id,
        "sessionId": session_id,
        "status": "started",
        "startedAt": now_iso(),
        "principal": body.principal,
        "workspaceRoot": workspace_root,
        "effectCeiling": body.effect_ceiling.trim(),
        "limits": {
            "declared": body.limits,
            "enforced": {
                "maxCalls": body.limits.max_calls.is_some(),
                "maxSeconds": false,
                "maxConcurrency": false,
            },
        },
        // A held effect appears in the session's pending list; it is approved there, against
        // the exact payload, and CodeRight settles it.
        "heldEffects": {
            "pending": format!("/sessions/{}/pending", rightkit_http::percent_encode_component(&session_id)),
            "settledBy": "coderight",
        },
        "result": format!("/sessions/{}/delegation", rightkit_http::percent_encode_component(&session_id)),
    })))
}

/// `GET /sessions/{id}/delegation`: the state of a delegated session as the daemon can state it
/// today. The terminal status, artifact references, verification status and usage of the handoff
/// receipt wait on the result schema of Pulse P5; until then each is explicitly unknown, never
/// guessed from a session that merely stopped talking.
pub(crate) async fn get_delegation_result(
    State(state): State<DaemonState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, DelegationRefusal> {
    if !delegation() {
        return Err(refusal(
            StatusCode::NOT_FOUND,
            "delegation_route_off",
            "delegated coding requests are not enabled on this host",
            false,
        ));
    }
    let live = state.get_session(&id).is_some();
    let stored = match state.storage.clone() {
        Some(storage) => {
            let lookup = id.clone();
            tokio::task::spawn_blocking(move || {
                storage
                    .blocking_lock()
                    .get_session(&lookup)
                    .map(|row| row.is_some())
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|error| error.to_string())
            .and_then(|inner| inner)
            .map_err(|_| {
                refusal(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "delegation_unavailable",
                    "the session store could not be read",
                    true,
                )
            })?
        }
        None => false,
    };
    if !live && !stored {
        return Err(refusal(
            StatusCode::NOT_FOUND,
            "session_not_found",
            "no such delegated session",
            false,
        ));
    }
    Ok(Json(serde_json::json!({
        "sessionId": id,
        "live": live,
        "terminalStatus": "uncertain",
        "terminalStatusReason": "the result schema of the delegating app is not agreed yet (Pulse P5); no terminal status is inferred",
        "artifacts": serde_json::Value::Null,
        "verification": serde_json::Value::Null,
        "usage": serde_json::Value::Null,
    })))
}

#[cfg(test)]
mod delegated_rule_tests {
    use crate::api::{lock_recover, SessionRuntimeOptions};

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stored_allow_does_not_apply_to_a_delegated_session() {
        let mut state = crate::scratch_state::scratch_daemon();
        let dir = tempfile::tempdir().unwrap();
        let rules = dir.path().join("rules.json");
        std::fs::write(
            &rules,
            r#"{"user":[{"pattern":"write_file","effect":"allow"}],"projects":{}}"#,
        )
        .unwrap();
        state.permission_rule_store_path = rules;
        let decision = |id: &str| {
            let live = state.create_session_with_options(
                id,
                None,
                dir.path().to_str().unwrap(),
                "t",
                None,
                SessionRuntimeOptions::default(),
            );
            let held = lock_recover(&live.permission_rules, "test.rules");
            held.effective("write_file")
        };
        use rightkit_agent_policy::PermissionDecision::{Allow, Ask};
        assert_eq!(decision("s-own"), Allow);
        assert_eq!(decision("del-0123"), Ask);
    }
}
