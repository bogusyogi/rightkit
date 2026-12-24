//! Host adapters: one JSONL row in, normalized events out.

use rightkit_agent_transcript::adapters::{
    claude_events, coderight_events, codex_events, iter_events_for_host,
};
use serde_json::{json, Value};

#[test]
fn claude_text_and_blocks() {
    let row = json!({
        "type": "assistant",
        "timestamp": "t0",
        "sessionId": "s",
        "message": {"role": "assistant", "content": [
            {"type": "thinking", "thinking": "secret plan"},
            {"type": "text", "text": "hello"},
            {"type": "tool_use", "id": "tu_1", "name": "edit", "input": {"path": "a.rs"}}
        ]}
    });
    let evs = claude_events(&row);
    assert_eq!(evs.len(), 3);
    assert!(evs[0].private_reasoning_omitted && evs[0].meta);
    assert_eq!(evs[1].kind, "assistant_message");
    assert_eq!(evs[2].kind, "tool_call");
    assert_eq!(evs[2].call_id.as_deref(), Some("tu_1"));
    assert_eq!(evs[2].text, r#"{"path": "a.rs"}"#);
}

#[test]
fn claude_sidechain_dropped_and_meta_rows() {
    let side = json!({"type":"user","isSidechain":true,"message":{"content":"x"}});
    assert!(claude_events(&side).is_empty());
    let meta = json!({"type":"summary","content":"did things"});
    let evs = claude_events(&meta);
    assert_eq!(evs.len(), 1);
    assert!(evs[0].meta && evs[0].synthetic);
    assert_eq!(evs[0].text, "did things");
}

#[test]
fn claude_tool_result_row_keeps_results_and_drops_its_text() {
    let row = json!({
        "type": "user",
        "timestamp": "t1",
        "toolUseResult": {"stderr": "boom"},
        "message": {"role": "user", "content": [
            {"type": "text", "text": "tool output mirrored as text"},
            {"type": "tool_result", "tool_use_id": "tu_9", "is_error": true,
             "content": "command failed"}
        ]}
    });
    let evs = claude_events(&row);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].kind, "tool_result");
    assert_eq!(evs[0].call_id.as_deref(), Some("tu_9"));
    assert_eq!(evs[0].text, "command failed");
    assert!(evs[0].is_error);
    assert!(evs.iter().all(|ev| ev.kind != "user_message"));

    let text_only = json!({
        "type": "user",
        "toolUseResult": {"stdout": ""},
        "message": {"role": "user", "content": "mirrored text"}
    });
    assert!(claude_events(&text_only).is_empty());
}

#[test]
fn codex_full_flow() {
    let call = json!({"type":"response_item","timestamp":"t","payload":{
        "type":"function_call","name":"shell","call_id":"c1","arguments":"cargo test"}});
    let out = codex_events(&call);
    assert_eq!(out[0].text, "cargo test");
    let reasoning = json!({"type":"response_item","payload":{"type":"reasoning"}});
    assert!(codex_events(&reasoning)[0].private_reasoning_omitted);
    let msg = json!({"type":"response_item","payload":{"type":"message","role":"user",
        "content":[{"type":"input_text","text":"hi"},{"type":"input_text","text":"there"}]}});
    assert_eq!(codex_events(&msg)[0].text, "hi\nthere");
}

fn native_row(event: Value) -> Value {
    json!({
        "type": "coderight_event_v1",
        "host": "coderight",
        "sessionId": "s-1",
        "sourceSeq": 7,
        "eventId": "evt-v1:s-1:7",
        "occurredAt": "2026-06-08T00:00:10Z",
        "scopeId": "D--repo",
        "provenance": {
            "source": "coderight",
            "producer": "coderight-daemon",
            "sessionId": "s-1",
            "sourceSeq": 7,
            "eventId": "evt-v1:s-1:7"
        },
        "sourceEvent": {"$kind": "userMessageSubmitted"},
        "event": event,
    })
}

#[test]
fn coderight_events_accepts_native_rows_with_row_identity() {
    let row = native_row(json!({
        "kind": "user_message",
        "role": "user",
        "text": "prefer focused patches",
        "timestamp": "2026-06-08T00:00:10Z",
        "sessionId": "s-1",
        "repo": "D--repo"
    }));
    let evs = coderight_events(&row);
    assert_eq!(evs.len(), 1);
    let ev = &evs[0];
    assert_eq!(ev.kind, "user_message");
    assert_eq!(ev.role.as_deref(), Some("user"));
    assert_eq!(ev.text, "prefer focused patches");
    assert_eq!(ev.repo.as_deref(), Some("D--repo"));
    // Row-level identity binds the event to the stream's session even
    // when the normalized event object omits it.
    let row_without_event_session = native_row(json!({
        "kind": "assistant_message", "role": "assistant", "text": "ok"
    }));
    let evs = coderight_events(&row_without_event_session);
    assert_eq!(evs[0].session_id.as_deref(), Some("s-1"));
    // And an explicit event-level session wins when present.
    assert_eq!(ev.session_id.as_deref(), Some("s-1"));
}

#[test]
fn coderight_events_rejects_wrong_type_host_and_shape() {
    let wrong_type = json!({"type":"adapt_event_v1","host":"coderight",
        "event":{"kind":"user_message","text":"x"}});
    assert!(coderight_events(&wrong_type).is_empty());
    let wrong_host = {
        let mut row = native_row(json!({"kind":"user_message","text":"x"}));
        row["host"] = json!("claude_code");
        row
    };
    assert!(coderight_events(&wrong_host).is_empty());
    let no_event = {
        let mut row = native_row(json!({"kind":"user_message","text":"x"}));
        row.as_object_mut().unwrap().remove("event");
        row
    };
    assert!(coderight_events(&no_event).is_empty());
    let unknown_kind = native_row(json!({"kind":"handshake","text":"x"}));
    assert!(coderight_events(&unknown_kind).is_empty());
}

#[test]
fn dispatch_routes_coderight_rows_by_type_regardless_of_host_label() {
    let row = native_row(json!({"kind":"meta","meta":true,"text":"boundary"}));
    // The caller's host label is irrelevant: the row self-declares.
    assert_eq!(iter_events_for_host("claude_code", &row).len(), 1);
    assert_eq!(iter_events_for_host("codex", &row).len(), 1);
    assert!(iter_events_for_host("claude_code", &row)[0].meta);
}

#[test]
fn dispatch_routes_another_hosts_rows_only_to_that_host() {
    let mut row = native_row(json!({"kind":"meta","meta":true,"text":"boundary"}));
    row["type"] = json!("hostapp_event_v1");
    row["host"] = json!("hostapp");
    assert_eq!(iter_events_for_host("hostapp", &row).len(), 1);
    assert!(iter_events_for_host("claude_code", &row).is_empty());
}
