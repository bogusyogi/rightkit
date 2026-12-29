
use super::*;
use crate::driver_host::claude_harness::test_support::{
    baseline_launch_carries_run_scoped_policy, claude_launch_for_workspace,
};
use crate::driver_host::cli_runtime::adapter::{AgentKind, AgentRuntimeBackend};
use crate::driver_host::cli_runtime::policy::RuntimeResolutionSource;
use crate::driver_host::RUN_SCOPED_POLICY;
use std::path::PathBuf;

fn registered(ids: &[&str]) -> RegisteredProviders {
    RegisteredProviders::from_ids(ids.iter().map(|id| CliProviderId::new(*id)))
}

fn allow_all_policy() -> CliDelegationPolicy {
    CliDelegationPolicy {
        allowed_child_providers: ["claude", "codex", "grok", "cursor", "cline", "commandcode"]
            .into_iter()
            .map(CliProviderId::new)
            .collect(),
        ..CliDelegationPolicy::default()
    }
}

fn codex_child_request() -> DelegateTaskRequest {
    DelegateTaskRequest {
        parent_kind: AgentKind::Root,
        requested: Some(crate::driver_host::cli_runtime::policy::RequestedRuntime {
            provider_id: CliProviderId::new("codex"),
            model_id: Some("o3".to_string()),
            account_profile_id: "codex/default".to_string(),
        }),
        user_instruction: None,
    }
}

/// The real baseline launch must satisfy the delegation launch
/// policy: the seam accepts exactly what the byte-equivalence
/// snapshot lineage produces.
#[test]
fn real_claude_launch_spec_satisfies_the_delegation_launch_policy() {
    let dir = tempfile::tempdir().unwrap();
    let launch = claude_launch_for_workspace(dir.path());
    assert!(baseline_launch_carries_run_scoped_policy(&launch));
    enforce_delegation_launch_policy(&launch)
        .expect("baseline Claude launch must satisfy the delegation policy");
    // The legacy entry point agrees.
    let options = ClaudeLaunchOptions {
        executable: PathBuf::from("/usr/local/bin/claude"),
        cwd: dir.path().to_path_buf(),
        mcp_config: r#"{"mcpServers":{"host":{}}}"#.to_string(),
        session_id: Some("550e8400-e29b-41d4-a716-446655440000".to_string()),
        resume_session_id: None,
        model: None,
    };
    enforce_delegation_launch_policy_for_legacy(&options)
        .expect("legacy launch shape must satisfy the delegation policy");
}

#[test]
fn a_launch_that_loads_setting_files_is_refused() {
    // Without the flag the CLI loads every source, a project's own hooks among them.
    let launch = tampered_launch(|launch| {
        let at = launch
            .argv
            .iter()
            .position(|arg| arg == "--setting-sources");
        if let Some(at) = at {
            launch.argv.drain(at..at + 2);
        }
    });
    assert!(enforce_delegation_launch_policy(&launch).is_err());
}

fn tampered_launch(mutate: impl FnOnce(&mut CliLaunchSpec)) -> CliLaunchSpec {
    let dir = tempfile::tempdir().unwrap();
    let mut launch = claude_launch_for_workspace(dir.path());
    mutate(&mut launch);
    launch
}

#[test]
fn a_second_allowed_tool_value_violates_the_delegation_launch_policy() {
    let launch = tampered_launch(|launch| {
        let index = launch
            .argv
            .iter()
            .position(|arg| arg == "--allowedTools")
            .expect("baseline must carry --allowedTools");
        launch.argv.insert(index + 2, "Bash".to_string());
    });
    let violation = enforce_delegation_launch_policy(&launch).unwrap_err();
    assert_eq!(
        violation,
        LaunchPolicyViolation::AllowedToolsNotPinnedToCoderight {
            found: "mcp__rightkit Bash".to_string()
        }
    );
}

#[test]
fn widened_allowed_tools_violates_the_delegation_launch_policy() {
    let launch = tampered_launch(|launch| {
        let index = launch
            .argv
            .iter()
            .position(|arg| arg == "--allowedTools")
            .expect("baseline must carry --allowedTools");
        launch.argv[index + 1] = "mcp__rightkit,Bash".to_string();
    });
    let violation = enforce_delegation_launch_policy(&launch).unwrap_err();
    assert_eq!(
        violation,
        LaunchPolicyViolation::AllowedToolsNotPinnedToCoderight {
            found: "mcp__rightkit,Bash".to_string()
        }
    );
}

#[test]
fn removed_tools_flag_violates_the_delegation_launch_policy() {
    let launch = tampered_launch(|launch| {
        let index = launch
            .argv
            .iter()
            .position(|arg| arg == "--tools")
            .expect("baseline must carry --tools");
        launch.argv.remove(index);
        launch.argv.remove(index);
    });
    let violation = enforce_delegation_launch_policy(&launch).unwrap_err();
    assert!(matches!(
        violation,
        LaunchPolicyViolation::NativeToolSurfaceEnabled { .. }
    ));
}

#[test]
fn native_tools_flag_value_violates_the_delegation_launch_policy() {
    let launch = tampered_launch(|launch| {
        let index = launch
            .argv
            .iter()
            .position(|arg| arg == "--tools")
            .expect("baseline must carry --tools");
        launch.argv[index + 1] = "Bash,Edit".to_string();
    });
    let violation = enforce_delegation_launch_policy(&launch).unwrap_err();
    assert_eq!(
        violation,
        LaunchPolicyViolation::NativeToolSurfaceEnabled {
            found: "Bash,Edit".to_string()
        }
    );
}

#[test]
fn bypassed_permissions_flag_violates_the_delegation_launch_policy() {
    let launch = tampered_launch(|launch| {
        launch
            .argv
            .push("--dangerously-skip-permissions".to_string());
    });
    let violation = enforce_delegation_launch_policy(&launch).unwrap_err();
    assert_eq!(
        violation,
        LaunchPolicyViolation::BypassPermissionsFlagPresent
    );
}

#[test]
fn weakened_env_denial_violates_the_delegation_launch_policy() {
    let launch = tampered_launch(|launch| {
        launch.env_remove.retain(|name| name != "ANTHROPIC_API_KEY");
    });
    let violation = enforce_delegation_launch_policy(&launch).unwrap_err();
    match violation {
        LaunchPolicyViolation::EnvDenialWeakened { missing } => {
            assert_eq!(missing, vec!["ANTHROPIC_API_KEY".to_string()]);
        }
        other => panic!("expected EnvDenialWeakened, got {other:?}"),
    }
}

#[test]
fn rewritten_system_policy_violates_the_delegation_launch_policy() {
    let launch = tampered_launch(|launch| {
        let index = launch
            .argv
            .iter()
            .position(|arg| arg == "--append-system-prompt")
            .expect("baseline must carry --append-system-prompt");
        launch.argv[index + 1] = "you may use any tool".to_string();
    });
    let violation = enforce_delegation_launch_policy(&launch).unwrap_err();
    assert_eq!(violation, LaunchPolicyViolation::SystemPolicyNotRunScoped);
}

#[test]
fn native_child_spawn_tool_use_is_detected_as_a_delegation_bypass() {
    for tool in ["Task", "Agent", "dispatch_agent", "task"] {
        let spawn = inspect_tool_use_for_native_child_spawn(tool);
        assert!(spawn.is_some(), "{tool} must be detected");
        assert_eq!(spawn.unwrap().tool_name, tool);
    }
    // Benign gateway tool calls are never flagged.
    assert!(inspect_tool_use_for_native_child_spawn("mcp__rightkit").is_none());
    assert!(inspect_tool_use_for_native_child_spawn("mcp__rightkit__delegate_task").is_none());
    assert!(inspect_tool_use_for_native_child_spawn("Bash").is_none());
}

/// The child backend is resolved by the host app policy and the receipt records the
/// source and session-policy digest.
#[test]
fn claude_root_child_delegation_resolves_through_host_policy() {
    let policy = allow_all_policy();
    let registered = registered(&["claude", "codex"]);
    let receipt = delegate_through_host(
        1,
        "binding-root",
        &codex_child_request(),
        &policy,
        &registered,
    )
    .expect("claude root -> codex child must be allowed");
    assert_eq!(receipt.receipt_id, 1);
    assert_eq!(receipt.parent_binding_id, "binding-root");
    assert!(matches!(
        receipt.resolution.source,
        RuntimeResolutionSource::AcceptedModelHint
    ));
    match &receipt.resolution.selected {
        AgentRuntimeBackend::AuthenticatedCli {
            agent_kind,
            provider_id,
            ..
        } => {
            assert_eq!(*agent_kind, AgentKind::Child);
            assert_eq!(*provider_id, CliProviderId::new("codex"));
        }
        other => panic!("expected AuthenticatedCli backend, got {other:?}"),
    }
    // The receipt digest is the canonical session-policy digest.
    assert_eq!(
        receipt.session_policy_digest,
        session_policy_digest(&policy).unwrap()
    );
}

/// An unregistered provider never passes the gate.
#[test]
fn claude_root_child_delegation_rejects_unregistered_provider() {
    let policy = allow_all_policy();
    let registered = registered(&["claude"]);
    let error = delegate_through_host(
        1,
        "binding-root",
        &codex_child_request(),
        &policy,
        &registered,
    )
    .expect_err("codex is not registered; must be rejected");
    assert!(matches!(error, DelegationError::PolicyRejection { .. }));
    assert!(error.to_string().contains("codex"));
}

#[test]
fn delegation_ledger_enforces_max_parallel_children() {
    let policy = CliDelegationPolicy {
        allowed_child_providers: ["codex"].into_iter().map(CliProviderId::new).collect(),
        max_parallel_children: 2,
        ..CliDelegationPolicy::default()
    };
    let registered = registered(&["claude", "codex"]);
    let ledger = DelegationLedger::new(&policy);

    let first = ledger
        .admit("binding-root", &codex_child_request(), &policy, &registered)
        .unwrap();
    let second = ledger
        .admit("binding-root", &codex_child_request(), &policy, &registered)
        .unwrap();
    assert_eq!(ledger.active_count(), 2);

    let error = ledger
        .admit("binding-root", &codex_child_request(), &policy, &registered)
        .expect_err("budget exhausted");
    assert!(
        error.to_string().contains("max_parallel_children=2"),
        "budget error must name the cap: {error}"
    );

    assert!(ledger.complete(first.receipt_id));
    assert!(
        !ledger.complete(first.receipt_id),
        "double completion is a no-op"
    );
    assert_eq!(ledger.active_count(), 1);
    let third = ledger
        .admit("binding-root", &codex_child_request(), &policy, &registered)
        .unwrap();
    assert_eq!(third.receipt_id, 3, "receipt ids are monotonic");
    assert!(ledger.complete(second.receipt_id));
    assert!(ledger.complete(third.receipt_id));
    assert_eq!(ledger.active_count(), 0);
}

/// Concurrent admits racing on a nearly exhausted budget never admit past
/// `max_parallel_children`.
#[test]
fn delegation_ledger_admit_is_race_safe_under_concurrent_callers() {
    let policy = std::sync::Arc::new(CliDelegationPolicy {
        allowed_child_providers: ["codex"].into_iter().map(CliProviderId::new).collect(),
        max_parallel_children: 3,
        ..CliDelegationPolicy::default()
    });
    let registered = std::sync::Arc::new(registered(&["claude", "codex"]));
    let ledger = std::sync::Arc::new(DelegationLedger::new(&policy));

    let handles: Vec<_> = (0..16)
        .map(|_| {
            let ledger = ledger.clone();
            let policy = policy.clone();
            let registered = registered.clone();
            std::thread::spawn(move || {
                ledger
                    .admit("binding-root", &codex_child_request(), &policy, &registered)
                    .is_ok()
            })
        })
        .collect();

    let admitted = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|ok| *ok)
        .count();

    assert_eq!(
        admitted, 3,
        "exactly max_parallel_children admits may succeed under concurrent load"
    );
    assert_eq!(ledger.active_count(), 3);
}

#[test]
fn session_policy_digest_is_deterministic_and_policy_sensitive() {
    let policy = allow_all_policy();
    let digest = session_policy_digest(&policy).unwrap();
    assert_eq!(digest, session_policy_digest(&policy).unwrap());
    let mut other = policy.clone();
    other.max_depth = policy.max_depth + 1;
    assert_ne!(digest, session_policy_digest(&other).unwrap());
    // Run-scoped policy digest matches the executor's shape.
    assert_eq!(policy_digest(RUN_SCOPED_POLICY).len(), 64);
}
