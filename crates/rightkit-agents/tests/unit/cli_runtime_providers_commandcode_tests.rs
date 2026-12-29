
use super::*;
use crate::driver_host::cli_runtime::ids::CliAccountProfileId;
use crate::driver_host::cli_runtime::transports::resumable_ndjson::{
    CommandCodeDialect, ResumableNdjsonTransport,
};

fn sample_profile() -> CliAccountProfile {
    CliAccountProfile {
        id: CliAccountProfileId::new("commandcode/default"),
        provider_id: CliProviderId::new(PROVIDER_ID),
        label: "default".into(),
        managed_home: PathBuf::from("/var/rightkit-agent/cli-profiles/commandcode/default"),
        auth_mode: crate::driver_host::cli_runtime::ids::CliAuthMode::NativeCliAccount,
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
        executable: PathBuf::from("/usr/local/bin/commandcode"),
        profile: sample_profile(),
        model_id: model.map(str::to_string),
        session_id_seed: if resume {
            "vendor-session-abc".into()
        } else {
            "550e8400-e29b-41d4-a716-446655440000".into()
        },
        mcp_server: sample_mcp(),
        policy: String::new(),
        resume,
    }
}

/// `build_launch` emits `--managed-home <path>` and `--mcp-config <path>`.
#[tokio::test]
async fn build_launch_includes_managed_home_and_mcp_config() {
    let adapter = CommandCodeAdapter::new();
    let request = sample_request(None, false);
    let expected_mcp_config = request
        .profile
        .managed_home
        .join("mcp.json")
        .to_string_lossy()
        .into_owned();
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv.windows(2).any(|w| w[0] == "--managed-home"
            && w[1] == "/var/rightkit-agent/cli-profiles/commandcode/default"),
        "argv must carry --managed-home <managed_home>; argv = {:?}",
        spec.argv
    );
    assert!(
        spec.argv
            .windows(2)
            .any(|w| w[0] == "--mcp-config" && w[1] == expected_mcp_config),
        "argv must carry --mcp-config <path>; argv = {:?}",
        spec.argv
    );
}

/// The launch names the hooks config inside the managed home and switches off the native
/// skill and update surfaces.
#[tokio::test]
async fn build_launch_registers_native_file_shell_read_write_hooks_deny() {
    let adapter = CommandCodeAdapter::new();
    let request = sample_request(None, false);
    let expected_hooks = request
        .profile
        .managed_home
        .join("hooks.json")
        .display()
        .to_string();
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv
            .windows(2)
            .any(|w| w[0] == "--hooks-config" && w[1] == expected_hooks),
        "argv must carry --hooks-config <managed_home>/hooks.json; argv = {:?}",
        spec.argv
    );
    for deny in ["--disable-skills", "--disable-updates"] {
        assert!(
            spec.argv.iter().any(|a| a == deny),
            "argv must carry {deny}; argv = {:?}",
            spec.argv
        );
    }
}

/// Skills and updates are explicitly disabled by flag so a
/// vendor upgrade or user-installed plugin cannot escape the
/// gateway.
#[tokio::test]
async fn build_launch_disables_skills_and_updates() {
    let adapter = CommandCodeAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv.iter().any(|a| a == "--disable-skills"),
        "argv must disable native skills; argv = {:?}",
        spec.argv
    );
    assert!(
        spec.argv.iter().any(|a| a == "--disable-updates"),
        "argv must disable native updates; argv = {:?}",
        spec.argv
    );
}

/// Model override flows through to argv as `--model <id>`.
#[tokio::test]
async fn build_launch_appends_model_flag_when_set() {
    let adapter = CommandCodeAdapter::new();
    let request = sample_request(Some("commandcode-reasoning"), false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert!(
        spec.argv
            .windows(2)
            .any(|w| w == ["--model", "commandcode-reasoning"]),
        "model flag must be appended when request carries a model_id"
    );
}

/// Resume with an empty session id seed is a hard error: the
/// dialect has no way to express a resume without a target
/// session id.
#[tokio::test]
async fn build_launch_rejects_resume_without_session_seed() {
    let adapter = CommandCodeAdapter::new();
    let mut request = sample_request(None, true);
    request.session_id_seed = String::new();
    let error = adapter.build_launch(&request).await.unwrap_err();
    assert_eq!(error.code, "commandcode_resume_missing_session");
}

/// The spec must strip the forbidden BYOK env vars. Same list
/// as Claude / Codex.
#[tokio::test]
async fn build_launch_forwards_forbidden_env_var_strip_list() {
    let adapter = CommandCodeAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    for name in [
        "OPENROUTER_API_KEY",
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "RIGHTKIT_DAEMON_TOKEN",
    ] {
        assert!(
            spec.env_remove.contains(&name.to_string()),
            "adapter must strip {name}"
        );
    }
}

/// Transport kind must be `ResumableNdjson` on every spec.
#[tokio::test]
async fn build_launch_uses_resumable_ndjson_transport() {
    let adapter = CommandCodeAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert_eq!(spec.transport, CliTransportKind::ResumableNdjson);
}

/// The session_id field encodes resume with a `resume:` prefix
/// so the wire form is unambiguous.
#[tokio::test]
async fn build_launch_session_id_carries_resume_prefix() {
    let adapter = CommandCodeAdapter::new();
    let request = sample_request(None, true);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    assert_eq!(spec.session_id, "resume:vendor-session-abc");
}

/// The full qualification suite covers every default probe so
/// a future maintainer cannot silently drop a probe.
#[test]
fn qualification_suite_includes_default_positive_and_negative_probes() {
    let suite = CommandCodeAdapter::new().qualification_suite();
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
            "missing Command Code qualification probe {required}"
        );
    }
}

/// HarnessRequirements must reflect every Command-Code-
/// specific restriction. Drift here is a security-relevant
/// diff because the activation gate depends on every flag.
#[test]
fn harness_requirements_match_commandcode_policy() {
    let adapter = CommandCodeAdapter::new();
    let reqs = adapter.harness_requirements();
    assert!(reqs.requires_managed_profile);
    assert!(reqs.requires_one_mcp_server);
    assert!(reqs.requires_scoped_lease_token);
    assert!(reqs.requires_driver_sandbox);
    // The whole point of the adapter is that native subagent
    // / delegation is structurally absent or denied.
    assert!(reqs.forbids_native_subagent);
    assert!(reqs.forbids_native_shell);
    assert!(reqs.forbids_native_browser);
    assert!(reqs.forbids_native_memory_writes);
}

/// Identity round-trip.
#[test]
fn identity_matches_canonical_strings() {
    let adapter = CommandCodeAdapter::new();
    assert_eq!(adapter.id().as_str(), PROVIDER_ID);
    assert_eq!(adapter.display_name(), DISPLAY_NAME);
    assert_eq!(adapter.transport_kind(), TRANSPORT);
}

/// Capabilities target `NativeReadOnlyCompatibility`: Command Code is the read-only
/// compatibility provider.
#[test]
fn capabilities_target_native_read_only_compatibility() {
    let adapter = CommandCodeAdapter::new();
    let caps = adapter.capabilities();
    assert_eq!(
        caps.isolation_mode,
        HarnessIsolationMode::NativeReadOnlyCompatibility
    );
    assert!(!caps.supports_child_delegation);
}

/// The activation gate is `false`: the adapter is default-off.
#[test]
fn activation_gate_is_closed_by_default() {
    assert!(!CommandCodeAdapter::is_activation_passed());
}

/// `normalize_provider_event` round-trips the canonical
/// `assistant.delta` event into the same `NormalizedEvent`
/// kind the dialect produces.
#[test]
fn normalize_provider_event_matches_dialect_for_assistant_delta() {
    let adapter = CommandCodeAdapter::new();
    let event: serde_json::Value =
        serde_json::from_str(r#"{"type":"assistant.delta","session_id":"sess-1","delta":"hello"}"#)
            .unwrap();
    let normalized = adapter
        .normalize_provider_event(event)
        .unwrap()
        .expect("assistant.delta must normalize to Some");
    assert_eq!(
        normalized.kind,
        crate::driver_host::contracts::NormalizedEventKind::AssistantDelta {
            text: "hello".into()
        }
    );
    assert_eq!(normalized.vendor_method, "assistant.delta");
}

/// `normalize_provider_event` drops heartbeat / ping events
/// the dialect treats as presentation bookkeeping.
#[test]
fn normalize_provider_event_returns_none_for_heartbeat() {
    let adapter = CommandCodeAdapter::new();
    let event: serde_json::Value = serde_json::from_str(r#"{"type":"heartbeat","ts":1}"#).unwrap();
    let normalized = adapter.normalize_provider_event(event).unwrap();
    assert!(normalized.is_none(), "heartbeat must drop to None");
}

/// Unknown required events fail closed through the adapter.
#[test]
fn normalize_provider_event_fails_closed_on_unknown_required_event() {
    let adapter = CommandCodeAdapter::new();
    let event: serde_json::Value =
        serde_json::from_str(r#"{"type":"subagent.spawn","team":"research"}"#).unwrap();
    let error = adapter.normalize_provider_event(event).unwrap_err();
    assert_eq!(error.code, "commandcode_event_parse");
}

/// End-to-end: the adapter's launch spec, when paired with
/// the dialect and the transport, produces a launch argv that
/// includes every security-relevant flag.
#[tokio::test]
async fn build_launch_argv_satisfies_security_baseline() {
    let adapter = CommandCodeAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    let argv_refs: Vec<&str> = spec.argv.iter().map(String::as_str).collect();
    for required in [
        "--managed-home",
        "--mcp-config",
        "--hooks-config",
        "--disable-skills",
        "--disable-updates",
        "--print-events",
        "--session-id",
    ] {
        assert!(
            argv_refs.contains(&required),
            "argv must carry {required}; argv = {argv_refs:?}"
        );
    }
}

/// End-to-end: the transport builds argv from the spec via
/// the dialect. This guards the contract that the adapter's
/// argv matches what the transport would emit so byte-
/// equivalence survives a dialect swap.
#[tokio::test]
async fn build_launch_argv_matches_transport_build_argv() {
    let adapter = CommandCodeAdapter::new();
    let request = sample_request(None, false);
    let spec = adapter.build_launch(&request).await.expect("build_launch");
    let managed_home = request.profile.managed_home.clone();
    let mcp_config_path = managed_home.join("mcp.json");
    let hooks_config_path = managed_home.join("hooks.json");
    let transport_request = ResumableNdjsonRequest {
        session_id_seed: request.session_id_seed.clone(),
        resume: request.resume,
        model_id: request.model_id.clone(),
        managed_home,
        mcp_config_path,
        hooks_config_path,
    };
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let transport_argv = transport
        .build_argv(&spec, &transport_request)
        .expect("transport build_argv");
    assert_eq!(
        transport_argv, spec.argv,
        "transport-built argv must equal adapter-built argv byte-for-byte"
    );
}

/// End-to-end: parsing a fixture NDJSON stream through the
/// transport yields the same `NormalizedEvent` stream the
/// adapter's `normalize_provider_event` produces.
#[test]
fn transport_parser_matches_adapter_normalize_for_fixture_stream() {
    let transport = ResumableNdjsonTransport::new(Box::new(CommandCodeDialect::new()));
    let adapter = CommandCodeAdapter::new();
    let lines = [
        r#"{"type":"session.created","session_id":"vendor-sess-1"}"#,
        r#"{"type":"turn.started","turn_id":"t-1"}"#,
        r#"{"type":"assistant.delta","delta":"hello"}"#,
        r#"{"type":"assistant.completed","text":"hello"}"#,
        r#"{"type":"turn.completed"}"#,
    ];
    let mut offset: u64 = 0;
    for line in lines {
        let transport_event = transport
            .parse_line(line, offset)
            .unwrap()
            .unwrap_or_else(|| panic!("event must parse to Some: {line}"));
        let adapter_event = adapter
            .normalize_provider_event(serde_json::from_str(line).unwrap())
            .unwrap()
            .unwrap_or_else(|| panic!("event must normalize to Some: {line}"));
        let transport_kind = std::mem::discriminant(&transport_event.kind);
        let adapter_kind = std::mem::discriminant(&adapter_event.kind);
        assert_eq!(
            transport_kind, adapter_kind,
            "kind discriminants must match for {line}"
        );
        assert_eq!(
            transport_event.vendor_method, adapter_event.vendor_method,
            "vendor method must match for {line}"
        );
        offset += line.len() as u64 + 1;
    }
}
