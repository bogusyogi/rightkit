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
use rightkit_agent_server_session::side_question::{SideQuestionError, MAX_QUESTION_BYTES};
use rightkit_agent_server_state::session_reader::SessionReader;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SideQuestionRequest {
    question: String,
}

pub fn side_question_routes() -> Router<SessionReader> {
    Router::new().route("/sessions/{id}/side-question", post(side_question))
}

async fn side_question(
    State(sessions): State<SessionReader>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<SideQuestionRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    crate::api_permissions::enforce_trusted_source_authority(&headers)?;
    answer(&sessions, &id, &body.question)
        .await
        .map(|answer| Json(serde_json::json!({ "answer": answer })))
}

/// Ask the live session `id` one side question. `NOT_FOUND` when the session is not live,
/// `CONFLICT` when its engine cannot take the question (a turn in flight, or the engine gone),
/// `UNPROCESSABLE_ENTITY` with the engine's reason when the answer failed.
pub async fn answer(
    sessions: &SessionReader,
    id: &str,
    question: &str,
) -> Result<String, StatusCode> {
    sessions
        .side_question(id, question)
        .await
        .map_err(map_side_question_error)
}

fn map_side_question_error(error: SideQuestionError) -> StatusCode {
    match error {
        SideQuestionError::InvalidQuestion => StatusCode::BAD_REQUEST,
        SideQuestionError::MissingSession => StatusCode::NOT_FOUND,
        SideQuestionError::NoChannel
        | SideQuestionError::Busy
        | SideQuestionError::ClosedChannel => StatusCode::CONFLICT,
        SideQuestionError::Timeout => StatusCode::REQUEST_TIMEOUT,
        SideQuestionError::Engine(_) => StatusCode::UNPROCESSABLE_ENTITY,
    }
}

pub fn side_question_request_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["question"],
        "additionalProperties": false,
        "properties": {
            "question": { "type": "string", "minLength": 1, "maxLength": MAX_QUESTION_BYTES }
        }
    })
}

pub fn side_question_response_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["answer"],
        "properties": { "answer": { "type": "string" } }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_commands::SideQuestionCommand;
    use crate::scratch_state::scratch_daemon;
    use axum::{body::Body, http::Request, response::Response};
    use std::sync::Arc;
    use tokio::sync::mpsc;
    use tower::ServiceExt;

    async fn send(sessions: SessionReader, id: &str, question: &str) -> Response {
        let request = Request::post(format!("/sessions/{id}/side-question"))
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({ "question": question }).to_string(),
            ))
            .expect("side question request");
        side_question_routes()
            .with_state(sessions)
            .oneshot(request)
            .await
            .expect("side question route")
    }

    macro_rules! with_question_channel {
        ($state:expr, $id:expr, $sender:expr) => {{
            let root = std::env::temp_dir();
            drop($state.create_session($id, None, &root.to_string_lossy(), "side", None));
            let mut session = $state
                .sessions
                .lock()
                .expect("sessions")
                .remove($id)
                .expect("created session");
            Arc::get_mut(&mut session)
                .expect("sole owner")
                .side_question_tx = $sender;
            $state
                .sessions
                .lock()
                .expect("sessions")
                .insert($id.to_string(), session);
        }};
    }

    #[tokio::test]
    async fn a_blank_question_answers_400_and_a_missing_session_404() {
        let sessions = scratch_daemon().session_reader();
        let blank = send(sessions.clone(), "side-absent", "  ").await;
        assert_eq!(blank.status(), StatusCode::BAD_REQUEST);
        let missing = send(sessions, "side-absent", "why?").await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_session_without_a_channel_answers_409() {
        let state = scratch_daemon();
        let none: Option<mpsc::Sender<SideQuestionCommand>> = None;
        with_question_channel!(state, "side-no-channel", none);
        let response = send(state.session_reader(), "side-no-channel", "why?").await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn an_engine_refusal_answers_422() {
        let state = scratch_daemon();
        let (sender, mut receiver) = mpsc::channel::<SideQuestionCommand>(1);
        with_question_channel!(state, "side-refused", Some(sender));
        tokio::spawn(async move {
            let command = receiver.recv().await.expect("command");
            let _ = command.response.send(Err("no answer".to_string()));
        });
        let response = send(state.session_reader(), "side-refused", "why?").await;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn an_unanswered_question_answers_408() {
        let state = scratch_daemon();
        let (sender, _receiver) = mpsc::channel::<SideQuestionCommand>(1);
        with_question_channel!(state, "side-timeout", Some(sender));
        tokio::time::pause();
        let response = send(state.session_reader(), "side-timeout", "why?").await;
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    }
}
