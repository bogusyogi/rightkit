/// The `$kind` of one SSE data line.
fn sse_kind(line: &str) -> Option<String> {
    parse_sse_json_event(line)?["$kind"]
        .as_str()
        .map(str::to_string)
}

#[test]
fn render_handoff_payload_keeps_stable_json() {
    let payload = serde_json::json!({
        "kind": "app.session_handoff.v1",
        "sessionId": "s1",
    });

    let rendered = render_handoff_payload(&payload);

    assert!(rendered.contains(r#""kind": "app.session_handoff.v1""#));
    assert!(rendered.contains(r#""sessionId": "s1""#));
}

#[test]
fn app_open_handoff_hint_points_to_explicit_machine_payload() {
    let hint = render_app_open_handoff_hint("s1");

    assert!(hint.contains(&format!("{} app handoff", crate::host_identity::app())));
    assert!(hint.contains("s1"));
    assert!(!hint.contains("accessToken"));
}

#[test]
fn render_cli_stream_event_wraps_protocol_event_contract() {
    let event = rightkit_agent_engine_protocol::ProtocolEvent::AssistantDelta {
        session_id: "s1".to_string(),
        seq: 7,
        created_at: "2026-06-24T01:02:03Z".to_string(),
        text: "hello".to_string(),
        is_reasoning: false,
    };

    let rendered = render_cli_stream_event(&event);
    assert_eq!(
        rendered["schema_version"],
        crate::host_identity::schema("cli.stream_event.v1")
    );
    assert_eq!(rendered["event"], "assistantDelta");
    assert_eq!(rendered["seq"], 7);
    assert_eq!(rendered["session_id"], "s1");
    assert_eq!(rendered["ts"], "2026-06-24T01:02:03Z");
    assert_eq!(rendered["data"]["$kind"], "assistantDelta");
    assert_eq!(rendered["data"]["text"], "hello");
}

#[test]
fn render_cli_stream_event_emits_live_tool_output_delta() {
    let event = rightkit_agent_engine_protocol::ProtocolEvent::ToolOutputDelta {
        session_id: "s1".to_string(),
        seq: 4,
        created_at: "2026-06-24T01:02:03Z".to_string(),
        call_id: "c1".to_string(),
        stream: "stdout".to_string(),
        text: "line\n".to_string(),
    };
    assert!(!event.is_durable_fact());

    let rendered = render_cli_stream_event(&event);

    assert_eq!(rendered["event"], "toolOutputDelta");
    assert_eq!(rendered["data"]["callId"], "c1");
    assert_eq!(rendered["data"]["text"], "line\n");
}

#[test]
fn render_cli_stream_event_adds_typed_error_for_failures() {
    let event = rightkit_agent_engine_protocol::ProtocolEvent::RunFailed {
        session_id: "s1".to_string(),
        seq: 8,
        created_at: "2026-06-24T01:02:04Z".to_string(),
        error: "401 Unauthorized".to_string(),
        kind: "auth".to_string(),
        hint: "check your API key".to_string(),
    };

    let rendered = render_cli_stream_event(&event);

    assert_eq!(rendered["event"], "runFailed");
    assert_eq!(rendered["error"]["code"], "provider_auth");
    assert_eq!(rendered["error"]["retryable"], false);
    assert_eq!(rendered["error"]["message"], "401 Unauthorized");
}

#[test]
fn parse_sse_json_event_kind_reads_data_lines() {
    assert_eq!(
        sse_kind(
            r#"data: {"$kind":"assistantMessageCompleted","sessionId":"s1"}"#
        ),
        Some("assistantMessageCompleted".to_string())
    );
    assert_eq!(
        sse_kind(r#"data: {"$kind":"runInterrupted"}"#),
        Some("runInterrupted".to_string())
    );
}

#[test]
fn parse_sse_json_event_kind_ignores_non_payload_lines() {
    assert_eq!(sse_kind("event: message"), None);
    assert_eq!(sse_kind("data: [DONE]"), None);
    assert_eq!(sse_kind(""), None);
}

#[test]
fn terminal_sse_exit_code_marks_conductor_stop_as_failure() {
    assert_eq!(
        terminal_sse_exit_code(
            r#"data: {"$kind":"assistantMessageCompleted","message":{"content":"Conductor run exceeded the 2-minute wall-clock limit and was stopped."}}"#
        ),
        Some(1)
    );
    assert_eq!(
        terminal_sse_exit_code(
            r#"data: {"$kind":"assistantMessageCompleted","message":{"content":"Dry run -- would execute 1 task(s)."}} "#
        ),
        Some(0)
    );
    assert_eq!(
        terminal_sse_exit_code(
            r#"data: {"$kind":"assistantMessageCompleted","message":{"content":"Accepted (GDS 1.00)"}}"#
        ),
        Some(0)
    );
    assert_eq!(
        terminal_sse_exit_code(
            r#"data: {"$kind":"assistantMessageCompleted","message":{"content":"Rejected (GDS 0.00): 1 task(s) failed or unroutable (t1)."}}"#
        ),
        Some(1)
    );
    assert_eq!(
        terminal_sse_exit_code(
            r#"data: {"$kind":"assistantMessageCompleted","message":{"content":"PartiallyComplete (GDS 1.00): independent verification failed."}}"#
        ),
        Some(1)
    );
}
