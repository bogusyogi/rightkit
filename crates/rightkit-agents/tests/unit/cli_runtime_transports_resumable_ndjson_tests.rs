
use super::*;
use crate::driver_host::cli_runtime::adapter::CliMcpServerSpec;
use crate::driver_host::cli_runtime::ids::CliProviderId;
use std::path::PathBuf;

fn sample_request(
    managed_home: &str,
    mcp: &str,
    hooks: &str,
    resume: bool,
    session_id: &str,
) -> (CliLaunchSpec, ResumableNdjsonRequest) {
    let launch = CliLaunchSpec {
        provider_id: CliProviderId::new("commandcode"),
        transport: CliTransportKind::ResumableNdjson,
        executable: PathBuf::from("/usr/local/bin/commandcode"),
        argv: Vec::new(),
        env_keep: Vec::new(),
        env_remove: Vec::new(),
        env: Vec::new(),
        cwd: PathBuf::from("/work"),
        mcp_server: Some(CliMcpServerSpec {
            name: "rightkit-agent".into(),
            command: PathBuf::from("/usr/local/bin/rightkit-agent-mcp"),
            args: Vec::new(),
            env: Vec::new(),
        }),
        profile_hash: "profile-hash".into(),
        session_id: session_id.into(),
    };
    let request = ResumableNdjsonRequest {
        session_id_seed: session_id.into(),
        resume,
        model_id: None,
        managed_home: PathBuf::from(managed_home),
        mcp_config_path: PathBuf::from(mcp),
        hooks_config_path: PathBuf::from(hooks),
    };
    (launch, request)
}

/// First-turn argv uses `--session-id <seed>`, verbatim.
#[test]
fn first_turn_argv_uses_session_id_flag() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let (launch, request) = sample_request(
        "/var/rightkit-agent/cli/commandcode/default",
        "/var/rightkit-agent/cli/commandcode/default/mcp.json",
        "/var/rightkit-agent/cli/commandcode/default/hooks.json",
        false,
        "550e8400-e29b-41d4-a716-446655440000",
    );
    let argv = transport
        .build_argv(&launch, &request)
        .expect("build_argv must succeed");
    assert!(
        argv.windows(2)
            .any(|w| w == ["--session-id", "550e8400-e29b-41d4-a716-446655440000"]),
        "first-turn argv must carry `--session-id <seed>` pair"
    );
    // `--resume` must NOT appear on a fresh session.
    assert!(
        !argv.iter().any(|a| a == "--resume"),
        "fresh session argv must not carry --resume"
    );
}

/// Resume argv uses `--resume <vendor_session_id>` instead of
/// `--session-id`. The vendor session id is the one the prior
/// session.created event surfaced, NOT the open session_id_seed.
#[test]
fn resumed_turn_argv_uses_resume_flag_with_vendor_id() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let (launch, mut request) = sample_request(
        "/var/rightkit-agent/cli/commandcode/default",
        "/var/rightkit-agent/cli/commandcode/default/mcp.json",
        "/var/rightkit-agent/cli/commandcode/default/hooks.json",
        true,
        "550e8400-e29b-41d4-a716-446655440000",
    );
    request.session_id_seed = "vendor-session-abc".into();
    let argv = transport
        .build_argv(&launch, &request)
        .expect("build_argv must succeed");
    assert!(
        argv.windows(2)
            .any(|w| w == ["--resume", "vendor-session-abc"]),
        "resume argv must carry `--resume <vendor_session_id>` pair"
    );
    assert!(
        !argv.windows(2).any(|w| w[0] == "--session-id"),
        "resume argv must not carry --session-id"
    );
}

/// `--managed-home` and `--mcp-config` must appear on every
/// argv the dialect emits — the harness and the host app MCP wiring
/// depend on both flags.
#[test]
fn argv_carries_managed_home_and_mcp_config() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let (launch, request) = sample_request(
        "/var/rightkit-agent/cli/commandcode/default",
        "/var/rightkit-agent/cli/commandcode/default/mcp.json",
        "/var/rightkit-agent/cli/commandcode/default/hooks.json",
        false,
        "550e8400-e29b-41d4-a716-446655440000",
    );
    let argv = transport
        .build_argv(&launch, &request)
        .expect("build_argv must succeed");
    assert!(
        argv.windows(2)
            .any(|w| w[0] == "--managed-home"
                && w[1] == "/var/rightkit-agent/cli/commandcode/default"),
        "argv must carry --managed-home <managed_home>"
    );
    assert!(
        argv.windows(2).any(|w| w[0] == "--mcp-config"
            && w[1] == "/var/rightkit-agent/cli/commandcode/default/mcp.json"),
        "argv must carry --mcp-config <path>"
    );
}

/// Skills and updates are explicitly disabled by flag.
#[test]
fn argv_disables_skills_and_updates() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let (launch, request) = sample_request(
        "/var/rightkit-agent/cli/commandcode/default",
        "/var/rightkit-agent/cli/commandcode/default/mcp.json",
        "/var/rightkit-agent/cli/commandcode/default/hooks.json",
        false,
        "550e8400-e29b-41d4-a716-446655440000",
    );
    let argv = transport
        .build_argv(&launch, &request)
        .expect("build_argv must succeed");
    assert!(
        argv.iter().any(|a| a == "--disable-skills"),
        "argv must disable native skills"
    );
    assert!(
        argv.iter().any(|a| a == "--disable-updates"),
        "argv must disable native updates"
    );
}

/// NDJSON transport parses the canonical `assistant.delta`
/// event into a `NormalizedEvent::AssistantDelta`.
#[test]
fn ndjson_parses_assistant_delta_into_normalized_event() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let line = r#"{"type":"assistant.delta","session_id":"sess-1","delta":"hello"}"#;
    let event = transport
        .parse_line(line, 7)
        .unwrap()
        .expect("assistant.delta must parse to Some");
    assert_eq!(
        event.kind,
        NormalizedEventKind::AssistantDelta {
            text: "hello".into()
        }
    );
    assert_eq!(event.vendor_method, "assistant.delta");
}

/// NDJSON transport parses `session.created` and exposes the
/// vendor session id. The supervisor uses this to detect a
/// missing or mismatched vendor session id, which is a hard
/// failure.
#[test]
fn ndjson_parses_session_created_with_vendor_session_id() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let line = r#"{"type":"session.created","session_id":"vendor-sess-1"}"#;
    let event = transport
        .parse_line(line, 1)
        .unwrap()
        .expect("session.created must parse to Some");
    match event.kind {
        NormalizedEventKind::SessionStarted {
            vendor_session_id, ..
        } => {
            assert_eq!(vendor_session_id, "vendor-sess-1");
        }
        other => panic!("expected SessionStarted, got {other:?}"),
    }
    let raw: serde_json::Value = serde_json::from_str(line).unwrap();
    assert_eq!(
        CommandCodeDialect.terminal_session_id(&raw),
        Some("vendor-sess-1".into())
    );
}

/// NDJSON transport parses `tool_call.started` and `tool_call.result`.
#[test]
fn ndjson_parses_tool_call_started_and_result() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let line = r#"{"type":"tool_call.started","call_id":"c1","tool_name":"fs.read","arguments":{"path":"/etc/hosts"}}"#;
    let event = transport
        .parse_line(line, 2)
        .unwrap()
        .expect("tool_call.started must parse to Some");
    match event.kind {
        NormalizedEventKind::ToolCallStarted {
            call_id, tool_name, ..
        } => {
            assert_eq!(call_id, "c1");
            assert_eq!(tool_name, "fs.read");
        }
        other => panic!("expected ToolCallStarted, got {other:?}"),
    }
    let line =
        r#"{"type":"tool_call.result","call_id":"c1","is_error":false,"content":{"ok":true}}"#;
    let event = transport
        .parse_line(line, 3)
        .unwrap()
        .expect("tool_call.result must parse to Some");
    match event.kind {
        NormalizedEventKind::ToolResult {
            call_id, is_error, ..
        } => {
            assert_eq!(call_id, "c1");
            assert!(!is_error);
        }
        other => panic!("expected ToolResult, got {other:?}"),
    }
}

/// NDJSON transport parses `turn.completed`, `turn.interrupted`,
/// `turn.failed`, and `gateway.ready` into the canonical kinds.
#[test]
fn ndjson_parses_turn_lifecycle_events() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    for (line, expected_kind) in [
        (r#"{"type":"turn.completed"}"#, "TurnCompleted"),
        (r#"{"type":"turn.interrupted"}"#, "TurnInterrupted"),
        (
            r#"{"type":"turn.failed","message":"policy denied"}"#,
            "TurnFailed",
        ),
        (r#"{"type":"gateway.ready"}"#, "GatewayReady"),
    ] {
        let event = transport
            .parse_line(line, 1)
            .unwrap()
            .unwrap_or_else(|| panic!("event must parse to Some: {line}"));
        let got = match event.kind {
            NormalizedEventKind::TurnCompleted
            | NormalizedEventKind::TurnCompletedWithUsage { .. } => "TurnCompleted",
            NormalizedEventKind::TurnInterrupted => "TurnInterrupted",
            NormalizedEventKind::TurnFailed { .. } => "TurnFailed",
            NormalizedEventKind::GatewayReady => "GatewayReady",
            other => panic!("unexpected kind: {other:?}"),
        };
        assert_eq!(got, expected_kind, "for line {line}");
    }
}

/// Heartbeat / ping lines are presentation bookkeeping. The
/// transport must return `Ok(None)` so the supervisor does not
/// log them as NormalizedEvents.
#[test]
fn ndjson_returns_none_for_heartbeat_and_ping() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    for line in [
        r#"{"type":"heartbeat","ts":1}"#,
        r#"{"type":"ping","ts":2}"#,
    ] {
        let event = transport
            .parse_line(line, 1)
            .expect("heartbeat must parse cleanly");
        assert!(event.is_none(), "heartbeat must drop to None: {line}");
    }
}

/// Unknown required events fail closed. The transport must
/// surface them as `CliRuntimeError`, not swallow them.
#[test]
fn ndjson_fails_closed_on_unknown_required_event() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let line = r#"{"type":"subagent.spawn","team":"research"}"#;
    let error = transport.parse_line(line, 4).unwrap_err();
    assert_eq!(error.code, "commandcode_ndjson_unknown_event");
}

/// Malformed JSON fails closed with a distinct error code.
#[test]
fn ndjson_fails_closed_on_malformed_line() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let error = transport.parse_line("not json", 1).unwrap_err();
    assert_eq!(error.code, "commandcode_ndjson_invalid");
}

/// NDJSON lines missing the `type` field fail closed. A line
/// without a kind cannot be routed to a NormalizedEvent.
#[test]
fn ndjson_fails_closed_on_missing_type_field() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let error = transport
        .parse_line(r#"{"session_id":"sess-1"}"#, 1)
        .unwrap_err();
    assert_eq!(error.code, "commandcode_ndjson_missing_type");
}
