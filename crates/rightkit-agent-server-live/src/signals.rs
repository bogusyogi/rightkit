//! Shared live-session signals and pending questions.
use rightkit_agent_engine_protocol::{now_iso, ProtocolEvent};
/// What an open `ask_user` question looked like when it was raised: the engine keeps only the
/// answer channel (`LiveSession::pending_questions`), so the question itself is kept here, beside
/// it, and dropped when the wait ends. Keyed by session id and question id.
type QuestionPayloads = std::collections::HashMap<(String, String), (String, serde_json::Value)>;

static PENDING_QUESTION_PAYLOADS: std::sync::OnceLock<std::sync::Mutex<QuestionPayloads>> =
    std::sync::OnceLock::new();

fn question_payloads() -> std::sync::MutexGuard<'static, QuestionPayloads> {
    PENDING_QUESTION_PAYLOADS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub fn note_pending_question(
    session_id: &str,
    question_id: &str,
    questions: &[rightkit_agent_engine_protocol::UserQuestion],
) {
    question_payloads().insert(
        (session_id.to_string(), question_id.to_string()),
        (
            now_iso(),
            serde_json::to_value(questions).unwrap_or(serde_json::Value::Null),
        ),
    );
}

pub fn forget_pending_question(session_id: &str, question_id: &str) {
    question_payloads().remove(&(session_id.to_string(), question_id.to_string()));
}

/// Drop the questions of a session that ended; their waits ended with it.
pub fn forget_session_questions(session_id: &str) {
    question_payloads().retain(|(session, _), _| session != session_id);
}

/// Snapshot pending questions in request order, holding the payload lock for one read.
pub fn pending_question_rows(
    id: &str,
    question_ids: &[String],
) -> Vec<(String, serde_json::Value)> {
    let mut questions: Vec<(String, serde_json::Value)> = {
        let payloads = question_payloads();
        question_ids
            .iter()
            .map(|question_id| {
                let kept = payloads.get(&(id.to_string(), question_id.clone()));
                (
                    kept.map(|(at, _)| at.clone()).unwrap_or_default(),
                    serde_json::json!({
                        "questionId": question_id,
                        "requestedAt": kept.map(|(at, _)| at.clone()),
                        "questions": kept.map(|(_, q)| q.clone()),
                    }),
                )
            })
            .collect()
    };
    questions.sort_by(|a, b| a.0.cmp(&b.0));
    questions
}
/// The first characters of a delegated session's id.
const SESSION_PREFIX: &str = "del-";

/// Whether this is a delegated session. Its ceiling holds every effect for an approval (or
/// allows none), so a stored allow rule does not apply to it or to its sub-agents.
pub fn is_delegated(session_id: &str) -> bool {
    session_id.starts_with(SESSION_PREFIX)
}

/// The native session id of one delegation: derived from the idempotency id and the payload
/// digest, so a retry after a partial start finds its own session and a different payload under
/// the same id can never attach to it.
pub fn delegated_session_id(idempotency_id: &str, digest: &str) -> String {
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    hasher.update(idempotency_id.as_bytes());
    hasher.update(b"\n");
    hasher.update(digest.as_bytes());
    let hex = hasher.finalize();
    format!("{SESSION_PREFIX}{}", &hex[..std::cmp::min(32, hex.len())])
}
/// Issue 450 (W9T-03): clients end a turn on `sessionTurnFinished` only, so every path that
/// answers a turn without the engine's own terminal publish (the missing-provider reply, the
/// conductor) must publish one, or a one-shot `run` waits forever.
pub fn publish_turn_finished(
    conduit: &rightkit_agent_engine_core::conduit::Conduit,
    session_id: &str,
    turn_id: &str,
    status: &str,
) {
    let seq = conduit.next_seq();
    conduit.publish(ProtocolEvent::SessionTurnFinished {
        session_id: session_id.to_string(),
        seq,
        created_at: now_iso(),
        turn_id: turn_id.to_string(),
        status: status.to_string(),
    });
}
