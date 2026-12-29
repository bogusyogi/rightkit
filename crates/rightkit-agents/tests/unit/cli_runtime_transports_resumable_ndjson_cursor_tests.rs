
//! The Cursor NDJSON fallback is disabled by default. These tests cover the gate, the
//! argv shape and the wire-level event mapping without launching the Cursor binary.

use super::*;
use crate::driver_host::cli_runtime::adapter::CliMcpServerSpec;
use crate::driver_host::cli_runtime::ids::CliProviderId;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

static GATE_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Snapshot + restore the gate around each test so a test
/// that flips the gate cannot leak state into the rest of the
/// suite. The harness always sees the closed gate unless
/// the canary explicitly opens it.
struct GateGuard {
    previous: bool,
    _lock: MutexGuard<'static, ()>,
}

impl GateGuard {
    fn new() -> Self {
        let lock = GATE_TEST_LOCK
            .lock()
            .expect("cursor qualification test lock");
        let previous = cursor_ndjson_qualified();
        set_cursor_ndjson_qualified(false);
        Self {
            previous,
            _lock: lock,
        }
    }
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        set_cursor_ndjson_qualified(self.previous);
    }
}

fn sample_launch_and_request(resume: bool, seed: &str) -> (CliLaunchSpec, ResumableNdjsonRequest) {
    let launch = CliLaunchSpec {
        provider_id: CliProviderId::new("cursor"),
        transport: CliTransportKind::ResumableNdjson,
        executable: PathBuf::from("/usr/local/bin/cursor-agent"),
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
        profile_hash: "cursor-profile-hash".into(),
        session_id: seed.into(),
    };
    let request = ResumableNdjsonRequest {
        session_id_seed: seed.into(),
        resume,
        model_id: None,
        managed_home: PathBuf::from("/var/rightkit-agent/cli-profiles/cursor/default"),
        mcp_config_path: PathBuf::from("/var/rightkit-agent/cli-profiles/cursor/default/mcp.json"),
        hooks_config_path: PathBuf::from(
            "/var/rightkit-agent/cli-profiles/cursor/default/hooks.json",
        ),
    };
    (launch, request)
}

/// The Cursor NDJSON fallback is disabled by default.
#[test]
fn cursor_ndjson_dialect_is_not_qualified_by_default() {
    let _guard = GateGuard::new();
    assert!(
        !cursor_ndjson_qualified(),
        "Cursor NDJSON fallback must be closed by default"
    );
    let dialect = CursorNdjsonDialect::new();
    assert!(
        !dialect.is_qualified(),
        "CursorNdjsonDialect must report closed gate by default"
    );
}

/// The dialect's qualification gate can be flipped at runtime
/// by the full-harness canary. The flip is observable through
/// both the global helper and the dialect's `is_qualified`
/// method, so the supervisor and the qualification runner see
/// the same state.
#[test]
fn cursor_ndjson_dialect_can_be_qualified_at_runtime() {
    let _guard = GateGuard::new();
    let dialect = CursorNdjsonDialect::new();
    set_cursor_ndjson_qualified(true);
    assert!(
        cursor_ndjson_qualified(),
        "set_cursor_ndjson_qualified(true) must flip the gate"
    );
    assert!(
        dialect.is_qualified(),
        "CursorNdjsonDialect must reflect the opened gate"
    );
    set_cursor_ndjson_qualified(false);
    assert!(
        !dialect.is_qualified(),
        "CursorNdjsonDialect must reflect the closed gate"
    );
}

/// The transport refuses to build argv while the Cursor NDJSON
/// gate is closed. The error code is stable so the supervisor
/// can render a repair message instead of silently dropping
/// the launch request.
#[test]
fn transport_refuses_build_argv_when_cursor_ndjson_gate_is_closed() {
    let _guard = GateGuard::new();
    let transport = ResumableNdjsonTransport::new(Box::new(CursorNdjsonDialect::new()));
    let (launch, request) = sample_launch_and_request(false, "seed-1");
    let error = transport
        .build_argv(&launch, &request)
        .expect_err("build_argv must refuse while gate is closed");
    assert_eq!(error.code, "resumable_ndjson_dialect_not_qualified");
}

/// Once the gate is open the dialect builds argv. The first turn carries
/// `--session-id <id>` and the structural-deny flags.
#[test]
fn cursor_ndjson_first_turn_argv_carries_session_id_and_deny_flags() {
    let _guard = GateGuard::new();
    set_cursor_ndjson_qualified(true);
    let transport = ResumableNdjsonTransport::new(Box::new(CursorNdjsonDialect::new()));
    let (launch, request) = sample_launch_and_request(false, "cursor-chat-1");
    let argv = transport
        .build_argv(&launch, &request)
        .expect("build_argv must succeed when qualified");
    assert!(
        argv.windows(2)
            .any(|w| w == ["--session-id", "cursor-chat-1"]),
        "first-turn argv must carry `--session-id <chat_id>`; argv = {argv:?}"
    );
    for required in [
        "--print",
        "--output-format",
        "stream-json",
        "--managed-home",
        "--mcp-config",
        "--hooks-config",
        "--disable-native-write",
        "--disable-native-shell",
        "--disable-browser-tools",
        "--disable-cloud-handoff",
        "--disable-background-agents",
    ] {
        assert!(
            argv.contains(&required.to_string()),
            "argv must carry {required}; argv = {argv:?}"
        );
    }
    // The dialect never emits an API-key flag.
    assert!(
        !argv
            .iter()
            .any(|a| a == "--api-key" || a.starts_with("--api-key=")),
        "Cursor NDJSON fallback must never emit --api-key; argv = {argv:?}"
    );
    assert!(
        !argv.windows(2).any(|w| w[0] == "--resume"),
        "first-turn argv must not carry --resume; argv = {argv:?}"
    );
}

/// The resumed-turn argv carries `--resume <vendor_session_id>` in place of
/// `--session-id <id>` and keeps every structural-deny flag.
#[test]
fn cursor_ndjson_resumed_turn_argv_uses_resume_flag_with_chat_id() {
    let _guard = GateGuard::new();
    set_cursor_ndjson_qualified(true);
    let transport = ResumableNdjsonTransport::new(Box::new(CursorNdjsonDialect::new()));
    let (launch, mut request) = sample_launch_and_request(true, "seed-1");
    request.session_id_seed = "cursor-chat-abc".into();
    let argv = transport
        .build_argv(&launch, &request)
        .expect("build_argv must succeed when qualified");
    assert!(
        argv.windows(2)
            .any(|w| w == ["--resume", "cursor-chat-abc"]),
        "resume argv must carry `--resume <chat_id>`; argv = {argv:?}"
    );
    assert!(
        !argv.windows(2).any(|w| w[0] == "--session-id"),
        "resume argv must not carry --session-id; argv = {argv:?}"
    );
    // The structural-deny flags survive the resume path; the
    // gate is per-dialect, not per-launch.
    for required in [
        "--disable-native-write",
        "--disable-native-shell",
        "--disable-cloud-handoff",
        "--disable-background-agents",
    ] {
        assert!(
            argv.contains(&required.to_string()),
            "resume argv must carry {required}; argv = {argv:?}"
        );
    }
}

/// The Cursor NDJSON dialect must never surface a credential
/// byte or a BYOK code path. The argv it builds is the only
/// shape the harness forwards; if a `--api-key`-shaped token
/// slips in, the contract is broken.
#[test]
fn cursor_ndjson_argv_never_carries_api_key_or_keyword() {
    let _guard = GateGuard::new();
    set_cursor_ndjson_qualified(true);
    let dialect = CursorNdjsonDialect::new();
    let (launch, request) = sample_launch_and_request(false, "cursor-chat-1");
    for argv in [
        dialect.first_turn_args(&request, &launch),
        dialect.resumed_turn_args("cursor-chat-1", &request, &launch),
    ] {
        for token in &argv {
            assert_ne!(
                token, "--api-key",
                "Cursor NDJSON dialect must never emit --api-key"
            );
            assert!(
                !token.starts_with("--api-key="),
                "Cursor NDJSON dialect must never emit --api-key=*"
            );
            assert!(
                !token.to_ascii_lowercase().contains("cursor_api_key"),
                "Cursor NDJSON dialect must never reference CURSOR_API_KEY; got {token:?}"
            );
        }
    }
}

/// The Cursor NDJSON event parser maps the canonical
/// `assistant.delta` event into `NormalizedEvent::AssistantDelta`,
/// matching the Command Code wire shape so downstream consumers
/// see one event table across both NDJSON dialects.
#[test]
fn cursor_ndjson_parses_assistant_delta_into_normalized_event() {
    let _guard = GateGuard::new();
    let dialect = CursorNdjsonDialect::new();
    let line = r#"{"type":"assistant.delta","session_id":"sess-1","delta":"hello"}"#;
    let event = dialect
        .parse_line(line, 7)
        .expect("parse_line must succeed")
        .expect("assistant.delta must parse to Some");
    assert_eq!(
        event.kind,
        NormalizedEventKind::AssistantDelta {
            text: "hello".into()
        }
    );
    assert_eq!(event.vendor_method, "assistant.delta");
}

/// Heartbeat / ping events drop to `None` so the supervisor
/// does not surface them as NormalizedEvents.
#[test]
fn cursor_ndjson_returns_none_for_heartbeat() {
    let _guard = GateGuard::new();
    let dialect = CursorNdjsonDialect::new();
    let event = dialect
        .parse_line(r#"{"type":"heartbeat","ts":1}"#, 1)
        .expect("heartbeat must parse cleanly");
    assert!(event.is_none(), "heartbeat must drop to None");
}

/// Unknown required events fail closed with a typed error so
/// the supervisor can refuse the launch instead of silently
/// dropping the unknown shape.
#[test]
fn cursor_ndjson_fails_closed_on_unknown_required_event() {
    let _guard = GateGuard::new();
    let dialect = CursorNdjsonDialect::new();
    let error = dialect
        .parse_line(r#"{"type":"cursor_subagent_spawn"}"#, 4)
        .unwrap_err();
    assert_eq!(error.code, "cursor_ndjson_unknown_event");
}

/// Malformed JSON fails closed with a distinct error code.
#[test]
fn cursor_ndjson_fails_closed_on_malformed_line() {
    let _guard = GateGuard::new();
    let dialect = CursorNdjsonDialect::new();
    let error = dialect.parse_line("not json", 1).unwrap_err();
    assert_eq!(error.code, "cursor_ndjson_invalid");
}

/// `session.created` is the wire event the dialect reads the
/// terminal session id from; `terminal_session_id` must agree
/// with what `parse_line` surfaces as `vendor_session_id`.
#[test]
fn cursor_ndjson_terminal_session_id_matches_session_created() {
    let _guard = GateGuard::new();
    let dialect = CursorNdjsonDialect::new();
    let raw: serde_json::Value =
        serde_json::from_str(r#"{"type":"session.created","session_id":"vendor-cursor-1"}"#)
            .unwrap();
    assert_eq!(
        dialect.terminal_session_id(&raw),
        Some("vendor-cursor-1".into())
    );
}

/// The Command Code dialect is qualified by default.
#[test]
fn commandcode_dialect_qualification_default_remains_open() {
    let _guard = GateGuard::new();
    set_cursor_ndjson_qualified(false);
    let dialect = CommandCodeDialect::new();
    assert!(
        dialect.is_qualified(),
        "Command Code dialect must stay qualified by default"
    );
}
