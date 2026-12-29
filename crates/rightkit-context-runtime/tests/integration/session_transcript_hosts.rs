use rightkit_context_protocol::session_transcript::{
    SessionTranscriptAppendV1, SessionTranscriptEventV1, SESSION_TRANSCRIPT_SCHEMA_VERSION,
};
use rightkit_context_runtime::adapt_observations::session_transcript::{
    append, cursor_tip, SessionTranscriptError,
};
use rightkit_context_runtime::adapt_observations::transcript_response;
use rightkit_context_runtime::{MemDb, MemoryStore};
use serde_json::json;

const SESSION: &str = "session-hosts";

fn store(root: &std::path::Path) -> MemoryStore {
    let database = root.join("tools/.cache/memory/cortex-engine.db");
    std::fs::create_dir_all(database.parent().unwrap()).unwrap();
    MemoryStore::try_open_lexical(MemDb::open(&database).unwrap()).unwrap()
}

fn batch(host: &str) -> SessionTranscriptAppendV1 {
    let event_type = format!("{host}_event_v1");
    let event_id = format!("evt-v1:{SESSION}:1");
    SessionTranscriptAppendV1 {
        schema_version: SESSION_TRANSCRIPT_SCHEMA_VERSION,
        session_id: SESSION.into(),
        scope_id: "repo:hosts".into(),
        expected_stream_seq: 0,
        events: vec![SessionTranscriptEventV1 {
            seq: 1,
            source_seq: 1,
            event_id: event_id.clone(),
            event_type: event_type.clone(),
            payload: json!({
                "type": event_type,
                "host": host,
                "sessionId": SESSION,
                "sourceSeq": 1,
                "eventId": event_id,
                "provenance": {"source": host, "producer": "test"},
            }),
            occurred_at_unix_ms: 1,
        }],
    }
}

fn refused(store: &MemoryStore, host: &str, accepted: &[&str]) {
    assert!(matches!(
        append(store, batch(host), accepted),
        Err(SessionTranscriptError::Invalid(_))
    ));
    assert_eq!(cursor_tip(store, SESSION).unwrap().last_seq, 0);
}

#[test]
fn an_empty_host_list_accepts_nothing() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path());
    refused(&store, "coderight", &[]);
}

#[test]
fn a_host_outside_the_list_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path());
    refused(&store, "otherapp", &["coderight"]);
}

#[test]
fn a_build_that_names_no_host_refuses_the_observation_route() {
    if option_env!("RIGHTKIT_CONTEXT_TRANSCRIPT_HOSTS").is_some() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path());
    let body = json!({"operation": "session_transcript", "append": batch("coderight")}).to_string();
    let (status, _) = transcript_response(&store, &body).unwrap();
    assert_eq!(status, 400);
    assert_eq!(cursor_tip(&store, SESSION).unwrap().last_seq, 0);
}

#[test]
fn a_listed_host_is_admitted() {
    let root = tempfile::tempdir().unwrap();
    let store = store(root.path());
    let receipt = append(&store, batch("coderight"), &["coderight"]).unwrap();
    assert_eq!(receipt.inserted, 1);
}
