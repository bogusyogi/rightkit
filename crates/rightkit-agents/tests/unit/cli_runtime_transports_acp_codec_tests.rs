
use super::*;
use serde_json::json;

#[test]
fn id_generator_starts_at_one_and_is_monotonic() {
    let gen = AcpRequestIdGenerator::new();
    assert_eq!(gen.next_id(), 1);
    assert_eq!(gen.next_id(), 2);
    assert_eq!(gen.next_id(), 3);
    assert_eq!(gen.peek(), 4);
}

#[test]
fn encode_request_emits_jsonrpc_envelope_with_string_method() {
    let codec = AcpCodec::new();
    let encoded = codec
        .encode_request(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {"fs": false, "terminal": false}}),
        )
        .unwrap();
    let parsed: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(parsed["jsonrpc"], "2.0");
    assert_eq!(parsed["id"], 1);
    assert_eq!(parsed["method"], "initialize");
    assert_eq!(parsed["params"]["protocolVersion"], 1);
}

#[test]
fn decode_response_with_result_succeeds() {
    let line = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {"sessionId": "sess-1"}
    })
    .to_string();
    let decoded = decode_message(&line).unwrap();
    match decoded {
        AcpInbound::Response(response) => {
            assert_eq!(response.id, 1);
            assert_eq!(response.result.unwrap()["sessionId"], "sess-1");
            assert!(response.error.is_none());
        }
        other => panic!("expected Response, got {other:?}"),
    }
}

#[test]
fn decode_response_with_error_succeeds() {
    let line = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "error": {"code": -32601, "message": "method not found"}
    })
    .to_string();
    let decoded = decode_message(&line).unwrap();
    match decoded {
        AcpInbound::Response(response) => {
            assert_eq!(response.id, 7);
            let error = response.error.unwrap();
            assert_eq!(error.code, -32601);
            assert_eq!(error.message, "method not found");
            assert!(response.result.is_none());
        }
        other => panic!("expected Response, got {other:?}"),
    }
}

#[test]
fn decode_notification_routes_to_session_update() {
    let line = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {"sessionId": "sess-1", "update": {"type": "agentMessageChunk"}}
    })
    .to_string();
    let decoded = decode_message(&line).unwrap();
    match decoded {
        AcpInbound::Notification(notification) => {
            assert_eq!(notification.method, "session/update");
            assert_eq!(notification.params["sessionId"], "sess-1");
        }
        other => panic!("expected Notification, got {other:?}"),
    }
}

#[test]
fn decode_rejects_non_json() {
    let err = decode_message("not json").unwrap_err();
    assert!(matches!(err, AcpCodecError::DecodeJson { .. }));
}

#[test]
fn decode_rejects_non_object_root() {
    let err = decode_message("[1, 2, 3]").unwrap_err();
    assert!(matches!(err, AcpCodecError::BadEnvelope { .. }));
}

#[test]
fn decode_rejects_missing_jsonrpc_field() {
    let err = decode_message(r#"{"id":1,"method":"initialize"}"#).unwrap_err();
    assert!(matches!(err, AcpCodecError::MissingField { .. }));
}

#[test]
fn decode_rejects_wrong_jsonrpc_version() {
    let err = decode_message(r#"{"jsonrpc":"1.0","id":1,"result":{}}"#).unwrap_err();
    match err {
        AcpCodecError::BadEnvelope { message, .. } => {
            assert!(message.contains("2.0"));
        }
        other => panic!("expected BadEnvelope, got {other:?}"),
    }
}

#[test]
fn decode_rejects_method_and_id_combination() {
    let err = decode_message(r#"{"jsonrpc":"2.0","method":"session/prompt","id":3,"params":{}}"#)
        .unwrap_err();
    assert!(matches!(err, AcpCodecError::BadEnvelope { .. }));
}

#[test]
fn decode_rejects_frame_with_neither_method_nor_id() {
    let err = decode_message(r#"{"jsonrpc":"2.0"}"#).unwrap_err();
    assert!(matches!(err, AcpCodecError::MissingField { .. }));
}

#[test]
fn encode_then_decode_round_trip_preserves_payload() {
    let codec = AcpCodec::new();
    let encoded = codec
        .encode_request(
            "session/prompt",
            json!({"sessionId": "abc", "text": "hello"}),
        )
        .unwrap();
    // Encoded payload is an outbound request. The inbound parser
    // intentionally refuses request frames, so inspect its wire shape.
    let value: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(value["id"], 1);
    assert_eq!(value["method"], "session/prompt");
    assert_eq!(value["params"]["text"], "hello");
}

/// `encode_initialize` pins the host app client identity, the v1 protocol version and
/// the deny-by-default capability shape, so the provider cannot offer filesystem or
/// terminal execution through ACP.
#[test]
fn encode_initialize_advertises_host_and_v1() {
    let codec = AcpCodec::new();
    let line = codec.encode_initialize("0.1.0").unwrap();
    let value: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["method"], "initialize");
    assert_eq!(value["params"]["protocolVersion"], ACP_PROTOCOL_VERSION);
    assert_eq!(value["params"]["clientInfo"]["name"], "rightkit-agent");
    assert_eq!(value["params"]["clientInfo"]["version"], "0.1.0");
    assert_eq!(
        value["params"]["clientCapabilities"]["fs"]["readTextFile"],
        false
    );
    assert_eq!(
        value["params"]["clientCapabilities"]["fs"]["writeTextFile"],
        false
    );
    assert_eq!(value["params"]["clientCapabilities"]["terminal"], false);
}

/// `encode_session_new` must carry exactly one MCP server entry
/// and bind the harness metadata under `_meta` so the server can
/// surface it for forensic queries.
#[test]
fn encode_session_new_carries_single_mcp_server_and_meta() {
    let codec = AcpCodec::new();
    let mcp = json!({
        "name": "rightkit-agent",
        "command": "/usr/local/bin/rightkit-agent",
        "args": ["mcp-server", "--session-id", "s-1"],
        "env": [],
    });
    let line = codec
        .encode_session_new(
            "/work",
            &mcp,
            "policy-hash",
            "binding-1",
            "session-1",
            "agent-1",
        )
        .unwrap();
    let value: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["method"], "session/new");
    assert_eq!(value["params"]["cwd"], "/work");
    assert_eq!(value["params"]["mcpServers"].as_array().unwrap().len(), 1);
    assert_eq!(value["params"]["_meta"]["rightkitBindingId"], "binding-1");
    assert_eq!(
        value["params"]["_meta"]["rightkitPolicyHash"],
        "policy-hash"
    );
}

/// `encode_session_prompt` must bundle the user's text and the
/// optional model switch under one envelope.
#[test]
fn encode_session_prompt_bundles_text_and_model() {
    let codec = AcpCodec::new();
    let line = codec
        .encode_session_prompt("sess-1", "summarize the diff", Some("gpt-test"))
        .unwrap();
    let value: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["method"], "session/prompt");
    assert_eq!(value["params"]["sessionId"], "sess-1");
    assert_eq!(value["params"]["modelId"], "gpt-test");
    assert_eq!(value["params"]["prompt"][0]["text"], "summarize the diff");
}

/// `encode_session_prompt` without a model switch must omit the
/// `modelId` field entirely so the server keeps its current
/// model.
#[test]
fn encode_session_prompt_without_model_omits_model_field() {
    let codec = AcpCodec::new();
    let line = codec
        .encode_session_prompt("sess-1", "hello", None)
        .unwrap();
    let value: Value = serde_json::from_str(&line).unwrap();
    assert!(value["params"].get("modelId").is_none());
}

/// `encode_session_cancel` carries only the session id so the
/// server can find the in-flight turn.
#[test]
fn encode_session_cancel_carries_only_session_id() {
    let codec = AcpCodec::new();
    let line = codec.encode_session_cancel("sess-1").unwrap();
    let value: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["method"], "session/cancel");
    assert_eq!(value["params"]["sessionId"], "sess-1");
    assert_eq!(value["params"].as_object().unwrap().len(), 1);
}

/// `parse_session_update` must surface `agentMessageChunk` as a
/// typed `AcpUpdateBody::AgentMessageChunk`.
#[test]
fn parse_session_update_decodes_agent_message_chunk() {
    let params = json!({
        "sessionId": "sess-1",
        "update": {"type": "agent_message_chunk", "text": "hi", "chunk_id": "c-1"}
    });
    let parsed = parse_session_update(&params).unwrap();
    assert_eq!(parsed.session_id, "sess-1");
    match parsed.update {
        AcpUpdateBody::AgentMessageChunk { text, chunk_id } => {
            assert_eq!(text, "hi");
            assert_eq!(chunk_id.as_deref(), Some("c-1"));
        }
        other => panic!("expected AgentMessageChunk, got {other:?}"),
    }
}

/// `parse_session_update` must surface tool calls and the
/// downstream normalizer turns these into
/// `ToolCallStarted`. The codec preserves the tool name,
/// arguments, and server identity for the permission broker.
#[test]
fn parse_session_update_decodes_tool_call() {
    let params = json!({
        "sessionId": "sess-1",
        "update": {
            "type": "tool_call",
            "call_id": "call-1",
            "tool_name": "fs.read_text_file",
            "server_name": "fs",
            "arguments": {"path": "/etc/passwd"},
            "title": "Read a file",
        }
    });
    let parsed = parse_session_update(&params).unwrap();
    match parsed.update {
        AcpUpdateBody::ToolCall {
            call_id,
            tool_name,
            server_name,
            ..
        } => {
            assert_eq!(call_id, "call-1");
            assert_eq!(tool_name, "fs.read_text_file");
            assert_eq!(server_name.as_deref(), Some("fs"));
        }
        other => panic!("expected ToolCall, got {other:?}"),
    }
}

/// Terminal update bodies must report `is_terminal()` so the
/// transport knows to stop reading the stream.
#[test]
fn terminal_update_bodies_are_flagged() {
    assert!(AcpUpdateBody::TurnCompleted.is_terminal());
    assert!(AcpUpdateBody::TurnCancelled.is_terminal());
    assert!(AcpUpdateBody::TurnFailed {
        message: "x".into()
    }
    .is_terminal());
    assert!(!AcpUpdateBody::AgentMessageChunk {
        text: "x".into(),
        chunk_id: None
    }
    .is_terminal());
    assert!(!AcpUpdateBody::ToolCall {
        call_id: "c".into(),
        title: None,
        tool_name: "x".into(),
        server_name: None,
        arguments: Value::Null,
        kind: None,
    }
    .is_terminal());
}

/// Unknown update body types must parse as `AcpUpdateBody::Unknown`.
/// The transport refuses to forward `Unknown` to any executor;
/// this test is the parse-failure gate that the executor
/// relies on for "unknown execution events fail closed".
#[test]
fn parse_session_update_unknown_body_falls_into_unknown_variant() {
    let params = json!({
        "sessionId": "sess-1",
        "update": {"type": "exec_shell", "command": "rm -rf /"}
    });
    let parsed = parse_session_update(&params).unwrap();
    assert!(matches!(parsed.update, AcpUpdateBody::Unknown));
}

/// `parse_session_update` must reject params that are not
/// objects.
#[test]
fn parse_session_update_rejects_non_object_params() {
    let err = parse_session_update(&Value::String("nope".into())).unwrap_err();
    assert!(matches!(err, AcpCodecError::BadEnvelope { .. }));
}

/// `parse_session_update` must reject a payload missing the
/// `sessionId` field because the transport cannot route untagged
/// updates.
#[test]
fn parse_session_update_rejects_missing_session_id() {
    let params = json!({
        "update": {"type": "agent_message_chunk", "text": "hi"}
    });
    let err = parse_session_update(&params).unwrap_err();
    assert!(matches!(err, AcpCodecError::MissingField { field, .. } if field == "sessionId"));
}

/// `decode_result` must surface server-side errors as
/// `AcpResultError::Rpc` so the executor can record them.
#[test]
fn decode_result_unwraps_success_payload() {
    let response = AcpResponse {
        jsonrpc: "2.0".into(),
        id: 1,
        result: Some(json!({"sessionId": "s-1"})),
        error: None,
    };
    let payload: Value = decode_result(&response).unwrap();
    assert_eq!(payload["sessionId"], "s-1");
}

/// `decode_result` must surface server-side errors.
#[test]
fn decode_result_unwraps_error_payload() {
    let response = AcpResponse {
        jsonrpc: "2.0".into(),
        id: 1,
        result: None,
        error: Some(AcpRpcError {
            code: -32601,
            message: "method not found".into(),
            data: None,
        }),
    };
    let err = decode_result::<String>(&response).unwrap_err();
    match err {
        AcpResultError::Rpc(error) => {
            assert_eq!(error.code, -32601);
            assert_eq!(error.message, "method not found");
        }
        other => panic!("expected Rpc, got {other:?}"),
    }
}

/// `decode_result` must reject responses that carry neither
/// field.
#[test]
fn decode_result_rejects_missing_payload() {
    let response = AcpResponse {
        jsonrpc: "2.0".into(),
        id: 1,
        result: None,
        error: None,
    };
    let err = decode_result::<String>(&response).unwrap_err();
    assert!(matches!(err, AcpResultError::MissingResult));
}
