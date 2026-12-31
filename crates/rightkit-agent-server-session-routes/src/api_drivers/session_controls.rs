//! What a client can ask of a running Claude Code session besides a text turn: attachments,
//! a model change and the read-only queries.

use rightkit_agents::claude::{
    control_query_frame, next_request_id, parse_control_answer, set_model_frame,
    user_content_frame, ContextDetail, ControlAnswer, ControlQuery, InitializeResponse,
    UserContent, MAX_ATTACHMENT_BYTES, MAX_USER_CONTENT_BYTES,
};

use super::*;
use crate::driver_host_runtime::DriverRuntimeError;

/// Room for the largest accepted turn plus its JSON wrapping, so an over-limit turn reaches the
/// handler and is refused by name.
pub(crate) const CLAUDE_PROMPT_BODY_LIMIT: usize = MAX_USER_CONTENT_BYTES + 8 * 1024 * 1024;

/// A refused request. A tuple, not a built `Response`, which is too large to return as an error.
type Refusal = (StatusCode, Json<Value>);

fn refusal(status: StatusCode, code: &str, message: String) -> Refusal {
    (
        status,
        Json(json!({"error": {"code": code, "message": message}})),
    )
}

/// The blocks of one Claude Code turn with attachments. Every block is sent or the turn is
/// refused: nothing is dropped or cut short.
pub(crate) fn claude_turn_content(
    text: &str,
    attachments: &[crate::api::Attachment],
) -> Result<Vec<UserContent>, Refusal> {
    let most = crate::api_sessions::messages::MAX_MESSAGE_ATTACHMENTS;
    if attachments.len() > most {
        return Err(refusal(
            StatusCode::PAYLOAD_TOO_LARGE,
            "attachment_too_large",
            format!("a message carries at most {most} attachments"),
        ));
    }
    let mut content = vec![UserContent::Text(text.to_string())];
    for attachment in attachments {
        let (media_type, data) = (attachment.mime_type.clone(), attachment.data.clone());
        content.push(if media_type.starts_with("image/") {
            UserContent::Image { media_type, data }
        } else if media_type == "application/pdf" {
            UserContent::Document { media_type, data }
        } else {
            return Err(refusal(
                StatusCode::BAD_REQUEST,
                "attachment_refused",
                "Claude Code takes images and PDF documents only; nothing was sent".into(),
            ));
        });
    }
    // Validate the whole frame now, so a refusal reaches the user before anything is sent.
    if let Err(reason) = user_content_frame(&content, None) {
        let too_large = reason.contains("size limit");
        return Err(refusal(
            if too_large {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            },
            if too_large {
                "attachment_too_large"
            } else {
                "attachment_refused"
            },
            format!(
                "{reason}; nothing was sent (limits: {} MiB of base64 per attachment, {} MiB per message)",
                MAX_ATTACHMENT_BYTES / (1024 * 1024),
                MAX_USER_CONTENT_BYTES / (1024 * 1024)
            ),
        ));
    }
    Ok(content)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SessionModelRequest {
    binding_id: String,
    /// Absent or null returns to the default model.
    model: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SessionQueryKind {
    ContextUsage,
    SessionCost,
    Models,
    McpStatus,
    /// What Claude Code answered to `initialize` at start: account, models and commands.
    Initialize,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SessionQueryDetail {
    Summary,
    Full,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SessionQueryRequest {
    binding_id: String,
    query: SessionQueryKind,
    /// `contextUsage` only.
    detail: Option<SessionQueryDetail>,
}

/// Owner only: a lower-trust source is refused, and guest links do not reach these paths.
async fn owned_claude_binding(
    state: &SessionRoutesCtx,
    session_id: &str,
    headers: &HeaderMap,
    binding_id: &str,
) -> Result<(), StatusCode> {
    enforce_trusted_source_authority(headers)?;
    state.get_session(session_id).ok_or(StatusCode::NOT_FOUND)?;
    let storage = state
        .storage
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let binding = storage
        .lock()
        .await
        .get_driver_binding(binding_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .filter(|binding| binding.session_id == session_id)
        .ok_or(StatusCode::NOT_FOUND)?;
    if binding.driver_kind != "claude" || !state.driver_host.contains(binding_id).await {
        return Err(StatusCode::CONFLICT);
    }
    Ok(())
}

fn control_failure(error: DriverRuntimeError) -> Refusal {
    let status = match &error {
        DriverRuntimeError::NotRunning(_) | DriverRuntimeError::Unsupported(_) => {
            StatusCode::CONFLICT
        }
        DriverRuntimeError::ControlTimeout => StatusCode::GATEWAY_TIMEOUT,
        _ => StatusCode::BAD_GATEWAY,
    };
    refusal(status, "driver_control_failed", error.to_string())
}

pub(crate) async fn set_session_model(
    State(state): State<SessionRoutesCtx>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SessionModelRequest>,
) -> Result<Json<Value>, Refused> {
    owned_claude_binding(&state, &session_id, &headers, &body.binding_id).await?;
    let request_id = next_request_id("set-model");
    let frame = set_model_frame(&request_id, body.model.as_deref())
        .map_err(|reason| refusal(StatusCode::BAD_REQUEST, "invalid_model", reason))?;
    state
        .driver_host
        .control_request(&body.binding_id, &request_id, &frame)
        .await
        .map_err(control_failure)?;
    Ok(Json(
        json!({"bindingId": body.binding_id, "model": body.model}),
    ))
}

pub(crate) async fn query_session(
    State(state): State<SessionRoutesCtx>,
    Path(session_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SessionQueryRequest>,
) -> Result<Json<Value>, Refused> {
    owned_claude_binding(&state, &session_id, &headers, &body.binding_id).await?;
    let query = match body.query {
        SessionQueryKind::Initialize => {
            let answer = state
                .driver_host
                .initialize_answer(&body.binding_id)
                .await
                .map_err(control_failure)?;
            return Ok(Json(json!({
                "bindingId": body.binding_id,
                "query": body.query,
                "answer": answer.map_or(Value::Null, initialize_answer_json),
            })));
        }
        SessionQueryKind::ContextUsage => ControlQuery::ContextUsage {
            detail: body.detail.map(|detail| match detail {
                SessionQueryDetail::Summary => ContextDetail::Summary,
                SessionQueryDetail::Full => ContextDetail::Full,
            }),
        },
        SessionQueryKind::SessionCost => ControlQuery::SessionCost,
        SessionQueryKind::Models => ControlQuery::ListModels,
        SessionQueryKind::McpStatus => ControlQuery::McpStatus,
    };
    let request_id = next_request_id("query");
    let frame = control_query_frame(&request_id, &query)
        .map_err(|reason| refusal(StatusCode::BAD_REQUEST, "invalid_query", reason))?;
    let payload = state
        .driver_host
        .control_request(&body.binding_id, &request_id, &frame)
        .await
        .map_err(control_failure)?;
    let answer = parse_control_answer(&query, &payload).map_err(|error| {
        refusal(
            StatusCode::BAD_GATEWAY,
            "driver_control_failed",
            error.to_string(),
        )
    })?;
    Ok(Json(json!({
        "bindingId": body.binding_id,
        "query": body.query,
        "answer": control_answer_json(answer),
    })))
}

fn initialize_answer_json(answer: InitializeResponse) -> Value {
    json!({
        "account": answer.account.map(|account| json!({
            "email": account.email,
            "organization": account.organization,
            "plan": account.plan,
            "subscriptionType": account.subscription_type,
            "tokenSource": account.token_source,
            "apiKeySource": account.api_key_source,
        })),
        "models": answer.models,
        "commands": answer.commands.into_iter()
            .map(|command| json!({
                "name": command.name,
                "description": command.description,
                "argumentHint": command.argument_hint,
            }))
            .collect::<Vec<_>>(),
    })
}

fn control_answer_json(answer: ControlAnswer) -> Value {
    match answer {
        ControlAnswer::ContextUsage(usage) => json!({
            "totalTokens": usage.total_tokens,
            "maxTokens": usage.max_tokens,
            "percentage": usage.percentage,
            "model": usage.model,
            "categories": usage.categories.into_iter()
                .map(|category| json!({"name": category.name, "tokens": category.tokens}))
                .collect::<Vec<_>>(),
        }),
        ControlAnswer::SessionCost(value) | ControlAnswer::Models(value) => value,
        ControlAnswer::Usage(usage) => json!({
            "totalCostUsd": usage.total_cost_usd,
            "subscriptionType": usage.subscription_type,
            "rateLimitsAvailable": usage.rate_limits_available,
            "rateLimits": usage.rate_limits,
        }),
        ControlAnswer::McpStatus(servers) => Value::Array(
            servers
                .into_iter()
                .map(|server| {
                    json!({
                        "name": server.name,
                        "status": server.status,
                        "error": server.error,
                        "scope": server.scope,
                        "tools": server.tools,
                    })
                })
                .collect(),
        ),
        ControlAnswer::Done => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(data: String) -> crate::api::Attachment {
        crate::api::Attachment {
            attachment_type: "image".into(),
            data,
            mime_type: "image/png".into(),
        }
    }

    #[test]
    fn an_over_limit_attachment_refuses_the_whole_turn() {
        let large = image("A".repeat(MAX_ATTACHMENT_BYTES + 1));
        let refused =
            claude_turn_content("look", &[image("aGk=".into()), large]).expect_err("refused");
        assert_eq!(refused.0, StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[test]
    fn an_accepted_turn_keeps_every_block() {
        let content = claude_turn_content("look", &[image("aGk=".into())]);
        assert_eq!(content.ok().map(|content| content.len()), Some(2));
    }
}
