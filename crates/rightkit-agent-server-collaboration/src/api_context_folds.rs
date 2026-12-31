//! Authenticated, session-scoped recoverable context-fold control surface.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Json,
    routing::{get, post},
    Router,
};
use rightkit_agent_server_session::context_fold::{FoldError, FoldRequest};
use rightkit_agent_server_state::session_reader::SessionReader;

const MAX_SUBTASK_ID_BYTES: usize = 128;
const MAX_MARKER_BYTES: usize = 512;
const MAX_SUMMARY_BYTES: usize = 32 * 1024;

pub fn context_fold_routes() -> Router<SessionReader> {
    Router::new()
        .route("/sessions/{id}/context-fold", post(fold_context))
        .route(
            "/sessions/{id}/context-folds/{archive_ref}",
            get(get_context_fold),
        )
}

fn validate_request(body: &FoldRequest) -> Result<(), StatusCode> {
    let valid = |value: &str, limit: usize| !value.trim().is_empty() && value.len() <= limit;
    if valid(&body.subtask_id, MAX_SUBTASK_ID_BYTES)
        && valid(&body.start_marker, MAX_MARKER_BYTES)
        && valid(&body.end_marker, MAX_MARKER_BYTES)
        && valid(&body.summary, MAX_SUMMARY_BYTES)
        && body.start_marker != body.end_marker
    {
        Ok(())
    } else {
        Err(StatusCode::BAD_REQUEST)
    }
}

async fn fold_context(
    State(sessions): State<SessionReader>,
    Path(id): Path<String>,
    Json(body): Json<FoldRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    validate_request(&body)?;
    let folded = sessions.fold(&id, body).await.map_err(map_fold_error)?;
    Ok(Json(serde_json::json!({
        "archiveRef": folded.ref_id,
        "droppedCount": folded.dropped_count,
        "summary": folded.summary,
    })))
}

async fn get_context_fold(
    State(sessions): State<SessionReader>,
    Path((id, archive_ref)): Path<(String, String)>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let messages = sessions
        .read_fold(&id, &archive_ref)
        .await
        .map_err(map_fold_error)?;
    Ok(Json(serde_json::json!({
        "archiveRef": archive_ref,
        "messages": messages,
    })))
}

fn map_fold_error(error: FoldError) -> StatusCode {
    use rightkit_agent_engine_core::ContextFoldError;
    let error = match error {
        FoldError::MissingSession => return StatusCode::NOT_FOUND,
        FoldError::NoChannel | FoldError::ClosedChannel => return StatusCode::CONFLICT,
        FoldError::Timeout => return StatusCode::REQUEST_TIMEOUT,
        FoldError::ArchiveDirectory => return StatusCode::SERVICE_UNAVAILABLE,
        FoldError::ReadTask => return StatusCode::INTERNAL_SERVER_ERROR,
        FoldError::Engine(error) => error,
    };
    match error {
        ContextFoldError::InvalidReference => StatusCode::BAD_REQUEST,
        ContextFoldError::MarkersNotFound | ContextFoldError::StablePrefix => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        ContextFoldError::TooManyMessages
        | ContextFoldError::ArchiveTooLarge
        | ContextFoldError::ArchiveCapacity => StatusCode::PAYLOAD_TOO_LARGE,
        ContextFoldError::ArchiveUnavailable => StatusCode::NOT_FOUND,
        ContextFoldError::Disabled => StatusCode::CONFLICT,
        ContextFoldError::Io(_) | ContextFoldError::Serialization(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

pub fn fold_request_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["subtaskId", "startMarker", "endMarker", "summary"],
        "additionalProperties": false,
        "properties": {
            "subtaskId": { "type": "string", "minLength": 1, "maxLength": MAX_SUBTASK_ID_BYTES },
            "startMarker": { "type": "string", "minLength": 1, "maxLength": MAX_MARKER_BYTES },
            "endMarker": { "type": "string", "minLength": 1, "maxLength": MAX_MARKER_BYTES },
            "summary": { "type": "string", "minLength": 1, "maxLength": MAX_SUMMARY_BYTES }
        }
    })
}

pub fn fold_response_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["archiveRef", "droppedCount", "summary"],
        "properties": {
            "archiveRef": { "type": "string", "pattern": "^[0-9a-f]{64}$" },
            "droppedCount": { "type": "integer", "minimum": 1 },
            "summary": { "type": "string" }
        }
    })
}

pub fn fold_archive_response_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "required": ["archiveRef", "messages"],
        "properties": {
            "archiveRef": { "type": "string", "pattern": "^[0-9a-f]{64}$" },
            "messages": { "type": "array", "maxItems": rightkit_agent_engine_core::context_fold::MAX_FOLD_MESSAGES }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::SharedStorage;
    use crate::live_commands::{session_fold_archive_dir, ContextFoldCommand};
    use crate::scratch_state::scratch_daemon;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
        response::Response,
    };
    use std::sync::Arc;
    use tokio::sync::mpsc;
    use tower::ServiceExt;

    async fn send(sessions: SessionReader, request: Request<Body>) -> Response {
        context_fold_routes()
            .with_state(sessions)
            .oneshot(request)
            .await
            .expect("fold route")
    }

    fn fold_request(id: &str) -> Request<Body> {
        Request::post(format!("/sessions/{id}/context-fold"))
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"subtaskId":"s","startMarker":"a","endMarker":"b","summary":"c"}"#,
            ))
            .expect("fold request")
    }

    fn archive_request(id: &str, archive_ref: &str) -> Request<Body> {
        Request::get(format!("/sessions/{id}/context-folds/{archive_ref}"))
            .body(Body::empty())
            .expect("archive request")
    }

    macro_rules! with_fold_channel {
        ($state:expr, $id:expr, $sender:expr) => {{
            let root = std::env::temp_dir();
            drop($state.create_session($id, None, &root.to_string_lossy(), "fold", None));
            let mut session = $state
                .sessions
                .lock()
                .expect("sessions")
                .remove($id)
                .expect("created session");
            Arc::get_mut(&mut session)
                .expect("sole owner")
                .context_fold_tx = $sender;
            $state
                .sessions
                .lock()
                .expect("sessions")
                .insert($id.to_string(), session);
        }};
    }

    #[tokio::test]
    async fn a_missing_session_answers_404() {
        let sessions = scratch_daemon().session_reader();
        let fold = send(sessions.clone(), fold_request("route-absent")).await;
        assert_eq!(fold.status(), StatusCode::NOT_FOUND);
        let read = send(sessions, archive_request("route-absent", &"0".repeat(64))).await;
        assert_eq!(read.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_session_without_a_channel_answers_409() {
        let state = scratch_daemon();
        let none: Option<mpsc::Sender<ContextFoldCommand>> = None;
        with_fold_channel!(state, "route-no-channel", none);
        let response = send(state.session_reader(), fold_request("route-no-channel")).await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn an_unanswered_fold_answers_408() {
        let state = scratch_daemon();
        let (sender, _receiver) = mpsc::channel::<ContextFoldCommand>(1);
        with_fold_channel!(state, "route-timeout", Some(sender));
        tokio::time::pause();
        let response = send(state.session_reader(), fold_request("route-timeout")).await;
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_evicted_sessions_archive_is_still_read() {
        let id = "route-evicted";
        let dir = tempfile::tempdir().expect("database folder");
        let storage = SharedStorage::new(
            rightkit_agent_engine_storage::Storage::open_in_memory().expect("in-memory storage"),
        );
        let mut state = scratch_daemon().with_storage(storage.clone());
        state.database_path = dir.path().join("state.db").to_string_lossy().into_owned();
        drop(state.create_session(id, None, &dir.path().to_string_lossy(), "fold", None));

        let mut transcript = rightkit_agent_engine_core::Transcript::default();
        transcript.push_user("folded away");
        let archive_dir = session_fold_archive_dir(&state.database_path, id).expect("archive dir");
        let folded = rightkit_agent_engine_core::FoldStore::new()
            .with_dir(archive_dir)
            .archive(transcript.messages(), "summary".into())
            .expect("archive");

        // The row is written by a spawned task, and a session sleeps only once it is stored.
        let mut evicted = false;
        for _ in 0..500 {
            let stored = storage
                .lock()
                .await
                .get_session(id)
                .ok()
                .flatten()
                .is_some();
            if stored
                && rightkit_agent_server_state::session_release::put_to_sleep(
                    &state,
                    &[id.to_string()],
                )
                .is_ok()
            {
                evicted = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(evicted, "the session was not evicted");
        assert!(state.get_session(id).is_none());

        let response = send(state.session_reader(), archive_request(id, &folded.ref_id)).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let reply: serde_json::Value = serde_json::from_slice(&bytes).expect("reply");
        assert_eq!(reply["archiveRef"], folded.ref_id.as_str());
        assert_eq!(reply["messages"].as_array().map(Vec::len), Some(1));
    }
}
