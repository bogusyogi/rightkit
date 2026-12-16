//! `POST /sessions/{id}/side-question`: one read-only question answered on the session's own
//! request prefix (`SessionEngine::answer_side_question`). Nothing is written back: no transcript
//! entry, no usage, no tool call run, no workspace or session-store change. The TUI's `/side`
//! (`/btw`) uses it.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::post,
    Router,
};
use serde::Deserialize;

use crate::api::DaemonState;

const MAX_QUESTION_BYTES: usize = 16 * 1024;
const ANSWER_TIMEOUT_SECS: u64 = 300;

/// A side question handed to the live engine task, which answers it between turns.
#[derive(Debug)]
pub struct SideQuestionCommand {
    pub question: String,
    pub response: tokio::sync::oneshot::Sender<Result<String, String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SideQuestionRequest {
    question: String,
}

pub(crate) fn side_question_routes() -> Router<DaemonState> {
    Router::new().route("/sessions/{id}/side-question", post(side_question))
}

async fn side_question(
    State(state): State<DaemonState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SideQuestionRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    crate::api_permissions::enforce_trusted_source_authority(&headers)?;
    answer(&state, &id, body.question)
        .await
        .map(|answer| Json(serde_json::json!({ "answer": answer })))
}

/// Ask the live session `id` one side question. `NOT_FOUND` when the session is not live,
/// `CONFLICT` when its engine cannot take the question (a turn in flight, or the engine gone),
/// `UNPROCESSABLE_ENTITY` with the engine's reason when the answer failed.
pub(crate) async fn answer(
    state: &DaemonState,
    id: &str,
    question: String,
) -> Result<String, StatusCode> {
    let question = question.trim().to_string();
    if question.is_empty() || question.len() > MAX_QUESTION_BYTES {
        return Err(StatusCode::BAD_REQUEST);
    }
    let session = state.get_session(id).ok_or(StatusCode::NOT_FOUND)?;
    let tx = session
        .side_question_tx
        .as_ref()
        .ok_or(StatusCode::CONFLICT)?;
    let (response, receiver) = tokio::sync::oneshot::channel();
    tx.try_send(SideQuestionCommand { question, response })
        .map_err(|_| StatusCode::CONFLICT)?;
    tokio::time::timeout(
        std::time::Duration::from_secs(ANSWER_TIMEOUT_SECS),
        receiver,
    )
    .await
    .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
    .map_err(|_| StatusCode::CONFLICT)?
    .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)
}

/// What the person reads when a side question was refused with `status`.
pub(crate) fn refusal(status: u16) -> String {
    match status {
        404 => "the chat is not open here yet; send a message first".to_string(),
        409 => "a turn is running; ask when it finishes".to_string(),
        408 => "the model did not answer in time".to_string(),
        422 => "the model gave no answer".to_string(),
        400 => "the question is empty or too long".to_string(),
        other => format!("HTTP {other}"),
    }
}

pub(crate) fn side_question_request_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["question"],
        "additionalProperties": false,
        "properties": {
            "question": { "type": "string", "minLength": 1, "maxLength": MAX_QUESTION_BYTES }
        }
    })
}

pub(crate) fn side_question_response_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["answer"],
        "properties": { "answer": { "type": "string" } }
    })
}
