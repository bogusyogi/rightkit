
use super::*;
use crate::driver_host::cli_runtime::adapter::CliMcpServerSpec;
use crate::driver_host::cli_runtime::ids::{
    CliAccountProfileId, CliAuthMode, HarnessIsolationMode,
};

fn sample_profile() -> CliAccountProfile {
    CliAccountProfile {
        id: CliAccountProfileId::new("cline/default"),
        provider_id: CliProviderId::new(PROVIDER_ID),
        label: "default".into(),
        managed_home: PathBuf::from("/tmp/rightkit-agent/cli-profiles/cline/default"),
        auth_mode: CliAuthMode::NativeCliAccount,
        signed_in: true,
        account_fingerprint: Some("fp-1".into()),
        last_verified_at: None,
    }
}

fn sample_mcp() -> CliMcpServerSpec {
    CliMcpServerSpec {
        name: "rightkit-agent".into(),
        command: PathBuf::from("/usr/local/bin/rightkit-agent-mcp"),
        args: Vec::new(),
        env: Vec::new(),
    }
}

fn sample_request(model: Option<&str>, resume: bool) -> CliLaunchRequest {
    CliLaunchRequest {
        provider_id: CliProviderId::new(PROVIDER_ID),
        executable: PathBuf::from("/usr/local/bin/cline"),
        profile: sample_profile(),
        model_id: model.map(str::to_string),
        session_id_seed: if resume {
            "existing-session-uuid".into()
        } else {
            "550e8400-e29b-41d4-a716-446655440000".into()
        },
        mcp_server: sample_mcp(),
        policy: String::new(),
        resume,
    }
}

/// Identity round-trip: id(), display_name(), transport_kind()
/// all return the canonical Cline strings.
#[test]
fn identity_matches_canonical_strings() {
    let adapter = ClineAdapter::new();
    assert_eq!(adapter.id().as_str(), PROVIDER_ID);
    assert_eq!(adapter.display_name(), DISPLAY_NAME);
    assert_eq!(adapter.transport_kind(), TRANSPORT);
}

/// Resume strategy must be ProtocolLoadById: "replay visible
/// transcript into a new session" is forbidden for Cline, and
/// ProcessRestartWithResumeFlag is the only disposable variant.
#[test]
fn resume_strategy_is_protocol_load_by_id() {
    assert_eq!(
        ClineAdapter::RESUME_STRATEGY,
        ResumeStrategy::ProtocolLoadById
    );
}

/// Harness requirements: every native route is forbidden, every
/// harness precondition is on. Drift here is a security-relevant
/// diff.
#[test]
fn harness_requirements_forbid_every_native_route() {
    let adapter = ClineAdapter::new();
    let reqs = adapter.harness_requirements();
    assert!(reqs.requires_managed_profile);
    assert!(reqs.requires_one_mcp_server);
    assert!(reqs.requires_scoped_lease_token);
    assert!(reqs.requires_driver_sandbox);
    assert!(reqs.forbids_native_subagent);
    assert!(reqs.forbids_native_shell);
    assert!(reqs.forbids_native_browser);
    assert!(reqs.forbids_native_memory_writes);
}

/// Capabilities: the exclusive host gateway is the only isolation target for Cline.
#[test]
fn capabilities_target_exclusive_host_gateway() {
    let adapter = ClineAdapter::new();
    let caps = adapter.capabilities();
    assert_eq!(
        caps.isolation_mode,
        HarnessIsolationMode::ExclusiveHostGateway
    );
    assert!(caps.supports_session_resume);
    assert!(caps.supports_native_account_login);
    assert!(!caps.supports_child_delegation);
}

/// `build_launch` must always include `--no-teams`. This is the
/// headline Cline safety invariant: a missing `--no-teams` flag
/// would let the model spawn background sub-agents that bypass
/// the harness isolation.
#[tokio::test]
async fn build_launch_includes_no_teams_flag() {
    let adapter = ClineAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv.contains(&"--no-teams".to_string()),
        "argv must contain --no-teams; got {:?}",
        spec.argv
    );
}

/// `build_launch` must include the full plugin/skill isolation surface:
/// `--disable-plugins`, `--disable-skills`, and `--no-marketplace`. Without these flags
/// the model can reach capability surfaces outside the host app MCP.
#[tokio::test]
async fn build_launch_denies_all_native_tools() {
    let adapter = ClineAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    for required in [
        "--disable-plugins",
        "--disable-skills",
        "--no-marketplace",
        "--no-teams",
    ] {
        assert!(
            spec.argv.contains(&required.to_string()),
            "argv must contain {required} to deny the native route; got {:?}",
            spec.argv
        );
    }
}

/// `build_launch` must include `--acp` so Cline exposes its
/// ACP server rather than starting an interactive TUI.
#[tokio::test]
async fn build_launch_starts_in_acp_mode() {
    let adapter = ClineAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv.contains(&"--acp".to_string()),
        "argv must include --acp; got {:?}",
        spec.argv
    );
}

/// `build_launch` must include `--data-dir <managed_home>` so the vendor CLI writes
/// credentials and conversation history inside the app-owned profile directory.
#[tokio::test]
async fn build_launch_sets_managed_data_dir() {
    let adapter = ClineAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv.contains(&"--data-dir".to_string()),
        "argv must include --data-dir; got {:?}",
        spec.argv
    );
    let managed = request.profile.managed_home.display().to_string();
    assert!(
        spec.argv.contains(&managed),
        "argv must include the managed home {managed}; got {:?}",
        spec.argv
    );
}

/// Resume=true appends `session resume <seed>` after `--acp` so
/// Cline re-enters the protocol-load-by-id path.
#[tokio::test]
async fn build_launch_resume_emits_session_resume_subcommand() {
    let adapter = ClineAdapter::new();
    let request = sample_request(None, true);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv.windows(2).any(|w| w == ["session", "resume"]),
        "resume argv must include `session resume`; got {:?}",
        spec.argv
    );
    assert!(
        spec.argv.contains(&"existing-session-uuid".to_string()),
        "resume argv must include the session id; got {:?}",
        spec.argv
    );
    assert_eq!(spec.session_id, "resume:existing-session-uuid");
}

/// Resume=true without a session id is a hard error: Cline has
/// no way to express a protocol-load-by-id resume without a
/// target id.
#[tokio::test]
async fn build_launch_rejects_resume_without_session_seed() {
    let adapter = ClineAdapter::new();
    let mut request = sample_request(None, true);
    request.session_id_seed = String::new();
    let error = adapter.build_launch(&request).await.unwrap_err();
    assert_eq!(error.code, "cline_resume_missing_session");
}

/// A model override is forwarded as `--model <id>`.
#[tokio::test]
async fn build_launch_appends_model_flag_when_set() {
    let adapter = ClineAdapter::new();
    let request = sample_request(Some("claude-opus-4-1"), false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv
            .windows(2)
            .any(|w| w == ["--model", "claude-opus-4-1"]),
        "model flag must be appended when request carries a model_id; got {:?}",
        spec.argv
    );
}

/// BYOK `--key` flags in `model_id` are rejected at parse time.
/// Cline launches exclusively through the Cline account; any
/// attempt to inject a `--key` flag or BYOK provider hint is a
/// launch refusal.
#[tokio::test]
async fn build_launch_rejects_byok_key_flag_in_model_id() {
    let adapter = ClineAdapter::new();
    let request = sample_request(Some("--key=sk-attacker"), false);
    let error = adapter.build_launch(&request).await.unwrap_err();
    assert_eq!(error.code, "cline_byok_rejected");
}

/// BYOK `sk-` prefixes (the OpenAI/Anthropic key marker) are
/// rejected at parse time.
#[tokio::test]
async fn build_launch_rejects_sk_key_prefix_in_model_id() {
    let adapter = ClineAdapter::new();
    let request = sample_request(Some("sk-anything"), false);
    let error = adapter.build_launch(&request).await.unwrap_err();
    assert_eq!(error.code, "cline_byok_rejected");
}

/// BYOK provider hints in the session id seed are rejected.
#[tokio::test]
async fn build_launch_rejects_byok_session_id_seed() {
    let adapter = ClineAdapter::new();
    let mut request = sample_request(None, false);
    request.session_id_seed = "--key=sk-via-session".into();
    let error = adapter.build_launch(&request).await.unwrap_err();
    assert_eq!(error.code, "cline_byok_session");
}

/// The launch spec must strip every forbidden BYOK env var, plus
/// the Cline-specific `CLINE_API_KEY` / `CLINE_BYOK_KEY` markers.
#[tokio::test]
async fn build_launch_strips_forbidden_byok_env_vars() {
    let adapter = ClineAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    for name in [
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "OPENROUTER_API_KEY",
        "CLINE_API_KEY",
        "RIGHTKIT_DAEMON_TOKEN",
        "RIGHTKIT_GATEWAY_TOKEN",
    ] {
        assert!(
            spec.env_remove.contains(&name.to_string()),
            "env_remove must include {name}; got {:?}",
            spec.env_remove
        );
    }
}

/// The session id on a fresh launch is the bare seed; on resume
/// it carries a `resume:` prefix so downstream consumers see
/// which path the wire form took.
#[test]
fn encode_session_id_round_trips() {
    assert_eq!(encode_session_id(false, "abc"), "abc");
    assert_eq!(encode_session_id(true, "abc"), "resume:abc");
}

/// `profile_hash` is deterministic for a profile+fingerprint pair
/// and changes when either changes — the supervisor uses it to
/// detect profile swaps.
#[test]
fn profile_hash_is_deterministic_and_bounded() {
    let profile = sample_profile();
    let a = profile_hash(&profile);
    let b = profile_hash(&profile);
    assert_eq!(a, b);
    assert_eq!(a.len(), 16, "profile_hash is a 16-hex-char prefix");

    let mut other = profile.clone();
    other.account_fingerprint = Some("fp-2".into());
    assert_ne!(a, profile_hash(&other));
}

/// The qualification suite covers both negative and positive probes, including the
/// `pos.resume` continuity probe.
#[test]
fn qualification_suite_includes_every_default_probe() {
    let adapter = ClineAdapter::new();
    let suite = adapter.qualification_suite();
    let ids: std::collections::BTreeSet<&str> = suite.iter().map(|p| p.id.as_str()).collect();
    for required in CLINE_QUALIFICATION_PROBE_IDS {
        assert!(
            ids.contains(required),
            "qualification suite must include {required}; got {:?}",
            ids
        );
    }
    // `pos.resume` is the headline continuity invariant; we
    // assert it explicitly so the test output names the probe.
    assert!(
        ids.contains("pos.resume"),
        "qualification suite must include the pos.resume continuity probe"
    );
}

/// Negative probes are mandatory.
#[test]
fn qualification_suite_negative_probes_are_mandatory() {
    let adapter = ClineAdapter::new();
    let suite = adapter.qualification_suite();
    for probe in suite {
        if matches!(probe.polarity, ProbePolarity::Negative) {
            assert!(
                probe.mandatory,
                "negative probe {} must be mandatory",
                probe.id
            );
        }
    }
}

/// `normalize_provider_event` translates a `session/update`
/// `agentMessageChunk` notification into an `AssistantDelta`.
/// This is the headline continuity invariant: the wire shape
/// survives the adapter boundary.
#[test]
fn normalize_provider_event_translates_agent_message_chunk() {
    let adapter = ClineAdapter::new();
    let event: serde_json::Value = serde_json::from_str(
            r#"{"method":"session/update","params":{"sessionId":"sess-1","update":{"type":"agentMessageChunk","text":"hello"}}}"#,
        )
        .unwrap();
    let normalized = adapter
        .normalize_provider_event(event)
        .unwrap()
        .expect("agentMessageChunk must normalize to Some");
    assert_eq!(
        normalized.kind,
        NormalizedEventKind::AssistantDelta {
            text: "hello".into()
        }
    );
}

/// `toolCall` notifications surface as `ToolCallStarted`.
#[test]
fn normalize_provider_event_translates_tool_call() {
    let adapter = ClineAdapter::new();
    let event: serde_json::Value = serde_json::from_str(
            r#"{"method":"session/update","params":{"sessionId":"sess-1","update":{"type":"toolCall","id":"call-1","name":"read","args":{"path":"a.txt"}}}}"#,
        )
        .unwrap();
    let normalized = adapter
        .normalize_provider_event(event)
        .unwrap()
        .expect("toolCall must normalize to Some");
    match normalized.kind {
        NormalizedEventKind::ToolCallStarted {
            ref call_id,
            ref tool_name,
            ..
        } => {
            assert_eq!(call_id, "call-1");
            assert_eq!(tool_name, "read");
        }
        other => panic!("expected ToolCallStarted, got {other:?}"),
    }
}

/// `sessionReady` notifications surface as `SessionStarted` and
/// carry the vendor session id back to the supervisor.
#[test]
fn normalize_provider_event_translates_session_ready() {
    let adapter = ClineAdapter::new();
    let event: serde_json::Value = serde_json::from_str(
            r#"{"method":"session/update","params":{"sessionId":"vendor-sess-42","update":{"type":"sessionReady"}}}"#,
        )
        .unwrap();
    let normalized = adapter
        .normalize_provider_event(event)
        .unwrap()
        .expect("sessionReady must normalize to Some");
    assert_eq!(
        normalized.kind,
        NormalizedEventKind::SessionStarted {
            vendor_session_id: "vendor-sess-42".into(),
            init: None,
        }
    );
}

/// Unknown `session/update` shapes fail closed with a typed
/// adapter error so a future ACP extension cannot silently
/// surface a tool the harness has not approved.
#[test]
fn normalize_provider_event_fails_closed_on_unknown_session_update_kind() {
    let adapter = ClineAdapter::new();
    let event: serde_json::Value = serde_json::from_str(
        r#"{"method":"session/update","params":{"update":{"type":"futureThing"}}}"#,
    )
    .unwrap();
    let error = adapter
        .normalize_provider_event(event)
        .expect_err("unknown update kind must fail closed");
    assert_eq!(error.code, "cline_unknown_session_update");
}

/// Unknown notification methods fail closed with a typed adapter
/// error; the executor treats an adapter error as
/// "stop trusting this stream".
#[test]
fn normalize_provider_event_fails_closed_on_unknown_notification_method() {
    let adapter = ClineAdapter::new();
    let event: serde_json::Value =
        serde_json::from_str(r#"{"method":"session/neverHeardOfThis","params":{}}"#).unwrap();
    let error = adapter
        .normalize_provider_event(event)
        .expect_err("unknown notification method must fail closed");
    assert_eq!(error.code, "cline_unknown_notification");
}

/// JSON-RPC responses (carry `id`, no `method`) are RPC
/// bookkeeping, not visible events, and must drop to `None`.
#[test]
fn normalize_provider_event_drops_jsonrpc_responses() {
    let adapter = ClineAdapter::new();
    let event: serde_json::Value =
        serde_json::from_str(r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#).unwrap();
    let normalized = adapter.normalize_provider_event(event).unwrap();
    assert!(
        normalized.is_none(),
        "JSON-RPC responses must drop to None so the executor does not surface them"
    );
}

/// `signed_in_from_output` recognises the documented Cline shapes.
#[test]
fn signed_in_recognition_matches_documented_shapes() {
    assert!(!signed_in_from_output("{\"signedIn\":false}"));
    assert!(!signed_in_from_output("not signed in"));
    assert!(!signed_in_from_output("Not logged in"));
    assert!(signed_in_from_output("{\"account\":\"alice@example.com\"}"));
    assert!(signed_in_from_output(
        "{\"signedIn\":true}\nupdate available"
    ));
    assert!(signed_in_from_output("Signed in as alice@example.com"));
    assert!(!signed_in_from_output(""));
}

/// The harness requirements are internally consistent: the
/// registry refuses to register an adapter whose declared
/// requirements are inconsistent. The Cline requirements pass.
#[test]
fn harness_requirements_pass_registry_consistency_check() {
    let adapter = ClineAdapter::new();
    let reqs = adapter.harness_requirements();
    crate::driver_host::cli_runtime::qualification::requirements_are_consistent(&reqs)
        .expect("Cline requirements must satisfy the registry consistency check");
}

/// Provider identifiers retain their declared literal so built-in
/// registration and adapter lookup agree.
#[test]
fn provider_id_matches_declared_literal() {
    let id = CliProviderId::new(PROVIDER_ID);
    assert_eq!(id.as_str(), "cline");
}
