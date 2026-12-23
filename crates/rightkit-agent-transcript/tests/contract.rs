//! What stored data and callers depend on: Python-compatible ids, error text,
//! the serialized event shape, the parser version and digest, and rows from the
//! absorbed stream.

use std::path::PathBuf;

use rightkit_agent_transcript::canonical::{
    event_id, fingerprint_payload, parser_digest, py_json_dumps,
};
use rightkit_agent_transcript::classify::Classification;
use rightkit_agent_transcript::{
    parse_absorbed_rows, TranscriptError, TranscriptEventV1, PARSER_VERSION,
};
use serde_json::json;

#[test]
fn py_dumps_matches_python_sort_keys_default_separators() {
    let v = json!({"b": 1, "a": "x", "c": null, "d": true, "e": [1, "y"]});
    assert_eq!(
        py_json_dumps(&v),
        r#"{"a": "x", "b": 1, "c": null, "d": true, "e": [1, "y"]}"#
    );
}

#[test]
fn py_dumps_escapes_like_python() {
    let v = json!("line\n\"quoted\" \\ tab\t");
    assert_eq!(py_json_dumps(&v), "\"line\\n\\\"quoted\\\" \\\\ tab\\t\"");
}

#[test]
fn non_ascii_stays_raw() {
    assert_eq!(py_json_dumps(&json!("héllo")), "\"héllo\"");
}

#[test]
fn event_id_is_deterministic_and_prefixed() {
    let fp = fingerprint_payload("tool_call", Some("edit"), Some("t1"), Some(0), "body", None);
    let a = event_id("pi", "s", 1, 0, 1, "tool_call", Some("t1"), &fp);
    let b = event_id("pi", "s", 1, 0, 1, "tool_call", Some("t1"), &fp);
    assert_eq!(a, b);
    assert!(a.starts_with("evt_"));
    assert_eq!(a.len(), "evt_".len() + 32);
    let c = event_id("pi", "s", 1, 0, 2, "tool_call", Some("t1"), &fp);
    assert_ne!(a, c);
}

#[test]
fn messages_are_typed_and_fail_closed() {
    let err = TranscriptError::Missing {
        path: PathBuf::from("/tmp/nope.jsonl"),
    };
    assert!(err.to_string().starts_with("transcript missing:"));
    let err = TranscriptError::UnsupportedHost {
        host: "bogus".into(),
    };
    assert_eq!(err.to_string(), "unsupported host: bogus");
    let err = TranscriptError::NoCompleteRow {
        path: PathBuf::from("/tmp/e.jsonl"),
    };
    assert!(err.to_string().contains("no complete JSONL row"));
    let err = TranscriptError::MalformedRow {
        path: PathBuf::from("/tmp/bad.jsonl"),
        row_index: 2,
        byte_start: 5,
        byte_end: 9,
        detail: "expected object".into(),
    };
    assert!(err.to_string().contains("row 2 at bytes 5..9"));
    let err = TranscriptError::NoEvents {
        path: PathBuf::from("/tmp/empty.jsonl"),
        host: "pi".into(),
    };
    assert!(err.to_string().contains("produced no events"));
}

#[test]
fn classification_roundtrip() {
    let ev_json = r#"{"eventId":"evt_x","rowIndex":1,"byteStart":0,"byteEnd":5,"blockIndex":0,"sequence":1,"kind":"tool_call","classification":"mutation","class":"mutation","projection":"default","host":"pi","sessionId":"s","transcriptId":"t","parserDigest":"sha256:x","text":"y","synthetic":false,"meta":false,"privateReasoningOmitted":false,"redacted":false,"flags":{}}"#;
    let ev: TranscriptEventV1 = serde_json::from_str(ev_json).unwrap();
    assert_eq!(ev.classification(), Classification::Mutation);
}

#[test]
fn parser_version_is_stable() {
    assert_eq!(PARSER_VERSION, "membrane.transcript-event.v1");
}

#[test]
fn parser_digest_is_content_bound() {
    let d1 = parser_digest();
    let d2 = parser_digest();
    assert_eq!(d1, d2, "digest must be deterministic within a build");
    assert_eq!(d1.len(), 64);
    assert!(d1
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
}

/// One committed `coderight_event_v1` row as the absorbed store holds it.
fn native_row(source_seq: u64, event: serde_json::Value) -> serde_json::Value {
    json!({
        "type": "coderight_event_v1",
        "host": "coderight",
        "sessionId": "s-1",
        "sourceSeq": source_seq,
        "eventId": format!("evt-v1:s-1:{source_seq}"),
        "occurredAt": "2026-06-08T00:00:10Z",
        "scopeId": "D--repo",
        "provenance": {
            "source": "coderight",
            "producer": "coderight-daemon",
            "sessionId": "s-1",
            "sourceSeq": source_seq,
            "eventId": format!("evt-v1:s-1:{source_seq}")
        },
        "sourceEvent": {"$kind": "userMessageSubmitted"},
        "event": event,
    })
}

#[test]
fn absorbed_rows_skip_non_native_payloads_and_empty_text() {
    let mut rows = vec![
        (
            1u64,
            native_row(1, json!({"kind":"user_message","role":"user","text":"hi"})),
        ),
        (2u64, json!({"type":"other_v1","host":"someone"})), // not a coderight row
        (
            3u64,
            native_row(
                3,
                json!({"kind":"assistant_message","role":"assistant","text":""}),
            ),
        ),
    ];
    let events = parse_absorbed_rows("s-1", "sha256:tip", &rows);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].row_index, 1);
    // A private-reasoning omission marker still emits (deliberate
    // exclusion evidence), same as the file path.
    rows.push((
        4u64,
        native_row(
            4,
            json!({
        "kind":"thinking","private_reasoning_omitted":true}),
        ),
    ));
    let events = parse_absorbed_rows("s-1", "sha256:tip", &rows);
    assert_eq!(events.len(), 2);
    assert!(events[1].private_reasoning_omitted);
    assert_eq!(events[1].row_index, 4);
}
