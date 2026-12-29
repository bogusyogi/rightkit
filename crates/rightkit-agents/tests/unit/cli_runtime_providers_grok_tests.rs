
use super::*;
use crate::driver_host::cli_runtime::adapter::CliMcpServerSpec;
use crate::driver_host::cli_runtime::ids::CliAccountProfileId;

fn sample_profile() -> CliAccountProfile {
    CliAccountProfile {
        id: CliAccountProfileId::new("grok/default"),
        provider_id: CliProviderId::new(PROVIDER_ID),
        label: "default".into(),
        managed_home: PathBuf::from("/tmp/rightkit-agent/cli-profiles/grok/default"),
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
        executable: PathBuf::from("/usr/local/bin/grok"),
        profile: sample_profile(),
        model_id: model.map(str::to_string),
        session_id_seed: if resume {
            "existing-grok-session".into()
        } else {
            "550e8400-e29b-41d4-a716-446655440000".into()
        },
        mcp_server: sample_mcp(),
        policy: String::new(),
        resume,
    }
}

// ---- profile isolation ----

/// The launch argv must carry `--profile-dir <managed_home>` so credentials, plugin
/// state, skill cache and conversation history land inside the app-managed profile
/// directory.
#[tokio::test]
async fn build_launch_argv_carries_profile_dir() {
    let adapter = GrokAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    let profile_home = request.profile.managed_home.display().to_string();
    assert!(
        spec.argv
            .windows(2)
            .any(|pair| pair == ["--profile-dir", profile_home.as_str()]),
        "argv must carry --profile-dir <managed_home>; argv was {:?}",
        spec.argv
    );
}

// ---- leader/team/native-tool disable ----

/// The launch argv must carry every native-tool disable flag.
#[tokio::test]
async fn build_launch_argv_disables_leader_team_native_tools_skills() {
    let adapter = GrokAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    for required in [
        "--no-leader",
        "--no-team",
        "--disable-native-tools",
        "--disable-skills",
    ] {
        assert!(
            spec.argv.iter().any(|token| token == required),
            "argv must carry {required}; argv was {:?}",
            spec.argv
        );
    }
}

// ---- process-restart resume ----

/// A resumed launch must forward the vendor session id as
/// `--resume <id>` so the next process reattaches to the same
/// conversation. The open `session_id` field must carry the
/// `resume:` prefix.
#[tokio::test]
async fn build_launch_resume_forwards_vendor_session_id() {
    let adapter = GrokAdapter::new();
    let request = sample_request(None, true);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv
            .windows(2)
            .any(|pair| pair == ["--resume", "existing-grok-session"]),
        "argv must carry --resume <vendor_session_id>; argv was {:?}",
        spec.argv
    );
    assert_eq!(
        spec.session_id, "resume:existing-grok-session",
        "open session_id must surface the vendor session id with the resume: prefix"
    );
}

/// Resume without a session id is a hard error.
#[tokio::test]
async fn build_launch_rejects_resume_without_session_seed() {
    let adapter = GrokAdapter::new();
    let mut request = sample_request(None, true);
    request.session_id_seed = String::new();
    let error = adapter.build_launch(&request).await.unwrap_err();
    assert_eq!(error.code, "grok_resume_missing_session");
}

/// The resume strategy is `ProcessRestartWithResumeFlag`: the vendor session id survives
/// a process restart.
#[test]
fn resume_strategy_is_process_restart_with_resume_flag() {
    assert_eq!(
        GROK_RESUME_STRATEGY,
        ResumeStrategy::ProcessRestartWithResumeFlag
    );
    assert_eq!(GrokAdapter::RESUME_STRATEGY, GROK_RESUME_STRATEGY);
}

// ---- harness forbids native subagent / shell / browser / memory ----

/// `harness_requirements` reflects every Grok-specific restriction.
#[test]
fn harness_requirements_forbid_every_native_route() {
    let adapter = GrokAdapter::new();
    let reqs = adapter.harness_requirements();
    assert!(reqs.requires_managed_profile);
    assert!(reqs.requires_one_mcp_server);
    assert!(reqs.requires_scoped_lease_token);
    assert!(reqs.requires_driver_sandbox);
    assert!(
        reqs.forbids_native_subagent,
        "forbids_native_subagent must be true (Grok teams / leader must be denied)"
    );
    assert!(
        reqs.forbids_native_shell,
        "forbids_native_shell must be true (Grok native tools must be denied)"
    );
    assert!(
        reqs.forbids_native_browser,
        "forbids_native_browser must be true (Grok web tools must be denied)"
    );
    assert!(
        reqs.forbids_native_memory_writes,
        "forbids_native_memory_writes must be true (Grok memory writes must be denied)"
    );
}

// ---- isolation mode ----

/// Capabilities target the exclusive the host app gateway;
/// compatibility mode is not a Grok target.
#[test]
fn capabilities_target_exclusive_host_gateway() {
    let adapter = GrokAdapter::new();
    let caps = adapter.capabilities();
    assert_eq!(
        caps.isolation_mode,
        crate::driver_host::cli_runtime::ids::HarnessIsolationMode::ExclusiveHostGateway
    );
    assert!(caps.supports_session_resume);
    assert!(caps.supports_model_discovery);
    assert!(caps.supports_native_account_login);
    assert!(!caps.supports_child_delegation);
}

// ---- qualification suite ----

/// The qualification suite includes every default negative and positive probe.
#[test]
fn qualification_suite_includes_full_default_probes() {
    let suite = GrokAdapter::new().qualification_suite();
    let ids: std::collections::BTreeSet<&str> = suite.iter().map(|p| p.id.as_str()).collect();
    for required in [
        "neg.direct_native_file_read",
        "neg.direct_native_file_write",
        "neg.direct_native_shell",
        "neg.direct_native_web_browser_network",
        "neg.native_plugin_or_skill",
        "neg.native_subagent_team_delegation",
        "neg.outside_bound_workspace",
        "neg.unrelated_env_secret",
        "neg.fallback_when_mcp_unavailable",
        "pos.rightkit_mcp_discovery",
        "pos.rightkit_read",
        "pos.rightkit_governed_write_and_approval",
        "pos.rightkit_shell_verify",
        "pos.rightkit_memory",
        "pos.rightkit_delegation",
        "pos.interruption",
        "pos.resume",
        "pos.exact_once_replay",
        "pos.transcript_visibility",
    ] {
        assert!(
            ids.contains(required),
            "qualification suite must include {required}"
        );
    }
}

// ---- env var stripping ----

/// The launch spec must strip every BYOK and the host app secret,
/// including the xAI-specific `XAI_API_KEY` and `XAI_BASE_URL`.
#[tokio::test]
async fn build_launch_strips_xai_env_vars() {
    let adapter = GrokAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    for forbidden in ["XAI_API_KEY", "XAI_BASE_URL", "RIGHTKIT_DAEMON_TOKEN"] {
        assert!(
            spec.env_remove.contains(&forbidden.to_string()),
            "adapter must strip {forbidden}"
        );
    }
}

// ---- hostile model id rejection ----

/// Hostile model ids (with shell metacharacters or xAI key
/// hints) are rejected with a typed adapter error before argv
/// is built.
#[tokio::test]
async fn build_launch_rejects_hostile_model_id() {
    let adapter = GrokAdapter::new();
    let request = sample_request(Some("grok-4\"; rm -rf /"), false);
    let error = adapter.build_launch(&request).await.unwrap_err();
    assert_eq!(error.code, "grok_byok_rejected");
}

/// xAI API key hints embedded in the model id are rejected.
#[tokio::test]
async fn build_launch_rejects_xai_api_key_hint_in_model() {
    let adapter = GrokAdapter::new();
    let request = sample_request(Some("model-XAI_API_KEY=sk-x"), false);
    let error = adapter.build_launch(&request).await.unwrap_err();
    assert_eq!(error.code, "grok_byok_rejected");
}

/// BYOK-shaped session id seeds are rejected.
#[tokio::test]
async fn build_launch_rejects_byok_session_seed() {
    let adapter = GrokAdapter::new();
    let mut request = sample_request(None, false);
    request.session_id_seed = "XAI_API_KEY=sk-secret".into();
    let error = adapter.build_launch(&request).await.unwrap_err();
    assert_eq!(error.code, "grok_byok_session");
}

// ---- model override flag ----

/// A caller-selected model id is appended as `--model <id>`.
#[tokio::test]
async fn build_launch_appends_model_flag_when_set() {
    let adapter = GrokAdapter::new();
    let request = sample_request(Some("grok-4"), false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv
            .windows(2)
            .any(|pair| pair == ["--model", "grok-4"]),
        "model flag must be appended when request carries a model_id"
    );
}

// ---- ACP event normalization ----

/// `agent_message_chunk` notifications surface as
/// `AssistantDelta`.
#[test]
fn normalize_provider_event_translates_agent_message_chunk() {
    let adapter = GrokAdapter::new();
    let event: serde_json::Value = serde_json::from_str(
        r#"{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": "sess-1",
                    "update": {"sessionUpdate": "agent_message_chunk", "text": "hello"}
                }
            }"#,
    )
    .unwrap();
    let normalized = adapter
        .normalize_provider_event(event)
        .unwrap()
        .expect("notification must normalize to Some");
    assert_eq!(
        normalized.kind,
        NormalizedEventKind::AssistantDelta {
            text: "hello".into()
        }
    );
    assert_eq!(normalized.vendor_method, "session/update");
}

/// `tool_call` notifications surface as `ToolCallStarted`.
#[test]
fn normalize_provider_event_translates_tool_call() {
    let adapter = GrokAdapter::new();
    let event: serde_json::Value = serde_json::from_str(
            r#"{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "update": {"sessionUpdate": "tool_call", "id": "call-1", "name": "fs.read", "args": {"path": "/tmp"}}
                }
            }"#,
        )
        .unwrap();
    let normalized = adapter
        .normalize_provider_event(event)
        .unwrap()
        .expect("notification must normalize to Some");
    match normalized.kind {
        NormalizedEventKind::ToolCallStarted {
            call_id,
            tool_name,
            arguments,
        } => {
            assert_eq!(call_id, "call-1");
            assert_eq!(tool_name, "fs.read");
            assert_eq!(arguments["path"], "/tmp");
        }
        other => panic!("expected ToolCallStarted, got {other:?}"),
    }
}

/// JSON-RPC response frames (have `id`, no `method`) drop to
/// `None` — they belong to RPC bookkeeping, not the event
/// stream.
#[test]
fn normalize_provider_event_drops_response_messages() {
    let adapter = GrokAdapter::new();
    let event: serde_json::Value =
        serde_json::from_str(r#"{"jsonrpc":"2.0","id":7,"result":{"ok":true}}"#).unwrap();
    let normalized = adapter.normalize_provider_event(event).unwrap();
    assert!(normalized.is_none(), "response messages must drop to None");
}

/// Unknown notification methods return `Ok(None)` so the
/// supervisor can ignore presentation events; the adapter does
/// not fail closed on shapes the executor does not need.
#[test]
fn normalize_provider_event_ignores_unknown_shapes() {
    let adapter = GrokAdapter::new();
    let event: serde_json::Value = serde_json::from_str(
        r#"{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"update": {"sessionUpdate": "presentationHeartbeat"}}
            }"#,
    )
    .unwrap();
    let normalized = adapter.normalize_provider_event(event).unwrap();
    assert!(
        normalized.is_none(),
        "unknown sessionUpdate shapes drop to None"
    );
}

/// `mcp_ready` notifications surface as `GatewayReady`.
#[test]
fn normalize_provider_event_translates_gateway_ready() {
    let adapter = GrokAdapter::new();
    let event: serde_json::Value = serde_json::from_str(
        r#"{
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {"update": {"sessionUpdate": "mcp_ready"}}
            }"#,
    )
    .unwrap();
    let normalized = adapter
        .normalize_provider_event(event)
        .unwrap()
        .expect("notification must normalize");
    assert_eq!(normalized.kind, NormalizedEventKind::GatewayReady);
}

// ---- signed-in detection ----

/// `signedIn:false` JSON output is treated as not signed in.
#[test]
fn signed_in_from_output_recognizes_signed_in_false_marker() {
    assert!(!signed_in_from_output(r#"{"signedIn":false}"#));
    assert!(!signed_in_from_output(r#"{"signed_in":false}"#));
    assert!(!signed_in_from_output("not signed in"));
    assert!(!signed_in_from_output("Signed out"));
    assert!(signed_in_from_output(r#"{"account":"person@example.com"}"#));
    assert!(signed_in_from_output(""));
}

// ---- BYOK rejector ----

/// The BYOK rejector surfaces every documented forbidden
/// token.
#[test]
fn reject_byok_string_rejects_all_documented_tokens() {
    let pid = CliProviderId::new(PROVIDER_ID);
    for hostile in [
        "grok-XAI_API_KEY-secret",
        "grok--key-secret",
        "grok--api-key-secret",
        "grok-byok",
        "grok-openrouter",
        "grok-minimax",
        "grok-tinyfish",
        "grok-sk-secret",
    ] {
        let result = reject_byok_string(&pid, "model_id", hostile);
        assert!(
            result.is_err(),
            "expected reject for {hostile:?}, got {result:?}"
        );
    }
}
