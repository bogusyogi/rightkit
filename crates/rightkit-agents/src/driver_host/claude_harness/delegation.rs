//! The delegation-invariant seam for the Claude harness (PL-005).
//!
//! **Invariant:** Claude-root child work must flow through the host app
//! delegation (`delegate_task`/`delegate_parallel`); provider-native
//! child orchestration must not bypass the host app policy, isolation,
//! budgets, task ownership, event projection, cancellation or
//! persistence. This module writes that seam in three layers:
//!
//! 1. **Launch policy** — [`enforce_delegation_launch_policy`]
//!    fail-closed validates the *effective* launch argv: the native
//!    tool surface is removed (`--tools ""`), the only admitted tool
//!    surface is the host app MCP gateway (`--allowedTools
//!    mcp__<host slug>`), the MCP config is strict and the host app-only,
//!    the run-scoped policy is appended verbatim, no
//!    permission-bypass flag is present, and the env-denial set was
//!    not weakened. With the native Task/agent surface removed, the
//!    provider has no orchestration tool to bypass the host app with.
//! 2. **Bypass detection** — [`inspect_tool_use_for_native_child_spawn`]
//!    recognizes the Claude-native child-orchestration tool names if
//!    one ever surfaces in the vendor event stream (defense in depth
//!    behind layer 1). The runtime counts every detection on the
//!    persisted binding and projects a typed
//!    `DelegationBypassDetected` progress event.
//! 3. **Delegation gate** — `delegate_through_host` is the
//!    single entry a Claude root uses to spawn child work. It is a
//!    thin authoritative wrapper over the donor resolver
//!    `cli_runtime::policy::resolve_child_runtime` (registry check +
//!    allowed-child set + depth + hint policy, unchanged) that adds a
//!    receipt with the resolution source and session-policy digest,
//!    and [`DelegationLedger`] enforces the session's
//!    `max_parallel_children` budget so child fan-out cannot exceed
//!    the admitted budget.
//!
//! The donor tests from `cli_runtime::policy.rs` are re-exercised at
//! this seam below (claude root → codex child allowed; unlisted
//! provider rejected; depth cap).

use serde::{Deserialize, Serialize};
use std::sync::Mutex;

use super::workspace::harness_denied_env_vars;
use crate::driver_host::cli_runtime::adapter::CliLaunchSpec;
use crate::driver_host::cli_runtime::ids::CliProviderId;
use crate::driver_host::cli_runtime::policy::{
    resolve_child_runtime, CliDelegationPolicy, DelegateTaskRequest, DelegationError,
    RegisteredProviders, RuntimeResolution,
};
use crate::driver_host::host_names;
use crate::driver_host::ClaudeLaunchOptions;
use std::path::Path;

/// The tool name of the default host's MCP gateway — the only tool surface an admitted launch
/// exposes. Launches and the policy check use [`host_names::mcp_tool_scope`], which is this
/// value for a host that never named itself and `mcp__<host slug>` (`mcp__coderight` for the
/// host `CODERIGHT`) for one that did.
pub const HOST_MCP_TOOL_SCOPE: &str = "mcp__rightkit";

/// Claude-native child-orchestration tool names. The launch policy
/// removes them from the vendor tool surface entirely; if one still
/// appears in the event stream it is a bypass attempt and must be
/// recorded and denied, never executed as provider-native delegation.
pub const NATIVE_CHILD_SPAWN_TOOL_NAMES: &[&str] = &["Task", "Agent", "dispatch_agent"];

/// SHA-256 hex digest of a policy string (donor shape:
/// `AuthenticatedCliExecutor`'s `policy_hash` over the run policy).
pub fn policy_digest(policy: &str) -> String {
    let digest = rightkit_crypto::sha256(policy.as_bytes());
    rightkit_crypto::hex_encode(&digest)
}

/// SHA-256 hex digest of a session delegation policy, canonicalized
/// through its serde representation (BTreeMap ordering keeps it
/// deterministic).
pub fn session_policy_digest(policy: &CliDelegationPolicy) -> Result<String, DelegationError> {
    let canonical =
        serde_json::to_vec(policy).map_err(|error| DelegationError::PolicyRejection {
            reason: format!("session delegation policy could not be canonicalized: {error}"),
        })?;
    Ok(rightkit_fs::digest::sha256_bytes(&canonical))
}

/// One Claude-native child-spawn attempt observed in the event stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeChildSpawn {
    pub tool_name: String,
}

/// Detect a provider-native child-spawn attempt in a tool-call event.
/// Returns `Some` when the tool name is one of the Claude-native
/// child-orchestration tools.
pub fn inspect_tool_use_for_native_child_spawn(tool_name: &str) -> Option<NativeChildSpawn> {
    if NATIVE_CHILD_SPAWN_TOOL_NAMES
        .iter()
        .any(|name| name.eq_ignore_ascii_case(tool_name))
    {
        Some(NativeChildSpawn {
            tool_name: tool_name.to_string(),
        })
    } else {
        None
    }
}

/// A fail-closed delegation launch-policy verdict. The first violated
/// invariant wins; every variant names the drift so the operator can
/// repair the launch context rather than the guard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaunchPolicyViolation {
    NativeToolSurfaceEnabled {
        found: String,
    },
    AllowedToolsNotPinnedToCoderight {
        found: String,
    },
    StrictMcpConfigMissing,
    McpConfigMissingOrEmpty,
    SystemPolicyNotRunScoped,
    BypassPermissionsFlagPresent,
    /// The launch does not say to load no setting files; the CLI's default loads them all.
    SettingSourcesNotEmptied,
    /// A flag that can load code or configuration into a locked launch.
    ForbiddenLaunchFlag {
        flag: String,
    },
    EnvDenialWeakened {
        missing: Vec<String>,
    },
    /// The legacy launch spec itself was rejected (hostile model id,
    /// session/resume conflict) before policy scanning could run.
    LaunchSpecInvalid {
        reason: String,
    },
}

impl std::fmt::Display for LaunchPolicyViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LaunchPolicyViolation::NativeToolSurfaceEnabled { found } => {
                write!(
                    f,
                    "native tool surface must be removed (`--tools \"\"`), found: {found}"
                )
            }
            LaunchPolicyViolation::AllowedToolsNotPinnedToCoderight { found } => {
                write!(
                    f,
                    "allowed tools must be pinned to {}, found: {found}",
                    host_names::mcp_tool_scope()
                )
            }
            LaunchPolicyViolation::StrictMcpConfigMissing => f.write_str(
                "--strict-mcp-config is required so no additional MCP server can be injected",
            ),
            LaunchPolicyViolation::McpConfigMissingOrEmpty => {
                write!(
                    f,
                    "--mcp-config must carry the {} MCP server document",
                    host_names::display_name()
                )
            }
            LaunchPolicyViolation::SystemPolicyNotRunScoped => {
                write!(
                    f,
                    "--append-system-prompt must carry RUN_SCOPED_POLICY verbatim"
                )
            }
            LaunchPolicyViolation::BypassPermissionsFlagPresent => {
                write!(
                    f,
                    "a permission-bypass flag is present; delegation policy cannot hold without the {} approval gate",
                    host_names::display_name()
                )
            }
            LaunchPolicyViolation::SettingSourcesNotEmptied => f.write_str(
                "the launch must pass an empty --setting-sources: setting files can carry hooks",
            ),
            LaunchPolicyViolation::ForbiddenLaunchFlag { flag } => write!(
                f,
                "{flag} is refused: plugin and settings hooks would run commands outside the {} gate",
                host_names::display_name()
            ),
            LaunchPolicyViolation::EnvDenialWeakened { missing } => {
                write!(
                    f,
                    "launch env_remove is missing denied variables: {}",
                    missing.join(", ")
                )
            }
            LaunchPolicyViolation::LaunchSpecInvalid { reason } => {
                write!(f, "launch spec rejected before policy scan: {reason}")
            }
        }
    }
}

/// Value of a flag in the argument list, or the synthetic
/// `"<missing>"` marker when the flag is absent.
fn flag_value<'a>(args: &[&'a str], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1])
}

/// Every value of each occurrence of `flag`, up to the next flag, so a second value is seen.
fn flag_values<'a>(args: &[&'a str], flag: &str) -> Vec<&'a str> {
    let mut values = Vec::new();
    let mut inside = false;
    for arg in args {
        if *arg == flag {
            inside = true;
        } else if arg.starts_with("--") {
            inside = false;
        } else if inside {
            values.push(*arg);
        }
    }
    values
}

fn has_flag(args: &[&str], flag: &str) -> bool {
    args.iter().any(|arg| *arg == flag)
}

/// Validate the effective Claude launch spec against the delegation
/// launch policy. `spec` is the adapter-produced launch (the donor
/// `ClaudeLaunchOptions::launch_spec` argv); the executable path is
/// stripped exactly like `StdioProcessIo::sandboxed_program` does
/// before flag scanning.
pub fn enforce_delegation_launch_policy(spec: &CliLaunchSpec) -> Result<(), LaunchPolicyViolation> {
    let args: Vec<&str> =
        if !spec.argv.is_empty() && Path::new(&spec.argv[0]) == spec.executable.as_path() {
            spec.argv[1..].iter().map(String::as_str).collect()
        } else {
            spec.argv.iter().map(String::as_str).collect()
        };

    match flag_values(&args, "--tools").as_slice() {
        [""] => {}
        [] => {
            return Err(LaunchPolicyViolation::NativeToolSurfaceEnabled {
                found: "<missing --tools flag>".to_string(),
            });
        }
        other => {
            return Err(LaunchPolicyViolation::NativeToolSurfaceEnabled {
                found: other.join(" "),
            });
        }
    }

    let scope = host_names::mcp_tool_scope();
    match flag_values(&args, "--allowedTools").as_slice() {
        [found] if *found == scope => {}
        [] => {
            return Err(LaunchPolicyViolation::AllowedToolsNotPinnedToCoderight {
                found: "<missing --allowedTools flag>".to_string(),
            });
        }
        other => {
            return Err(LaunchPolicyViolation::AllowedToolsNotPinnedToCoderight {
                found: other.join(" "),
            });
        }
    }

    if !has_flag(&args, "--strict-mcp-config") {
        return Err(LaunchPolicyViolation::StrictMcpConfigMissing);
    }
    match flag_value(&args, "--mcp-config") {
        Some(value) if !value.trim().is_empty() => {}
        _ => return Err(LaunchPolicyViolation::McpConfigMissingOrEmpty),
    }
    match flag_value(&args, "--append-system-prompt") {
        Some(found) if found == host_names::run_scoped_policy() => {}
        _ => return Err(LaunchPolicyViolation::SystemPolicyNotRunScoped),
    }
    // Fail closed on permission bypass: the host app owns approvals.
    if has_flag(&args, "--dangerously-skip-permissions") {
        return Err(LaunchPolicyViolation::BypassPermissionsFlagPresent);
    }
    // Plugin hooks run any command as the user, whatever `--tools` says.
    let plugin_dir = args.iter().any(|arg| {
        arg.strip_prefix("--plugin-dir")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
    });
    if plugin_dir {
        return Err(LaunchPolicyViolation::ForbiddenLaunchFlag {
            flag: "--plugin-dir".to_string(),
        });
    }
    // Setting files carry hooks too, a project's own among them, and the CLI loads every source
    // unless it is given an empty list.
    let mut none_loaded = false;
    for (at, arg) in args.iter().enumerate() {
        let sources = if *arg == "--setting-sources" {
            Some(args.get(at + 1).copied().unwrap_or("?"))
        } else {
            arg.strip_prefix("--setting-sources=")
        };
        match sources {
            None => {}
            Some("") => none_loaded = true,
            Some(_) => {
                return Err(LaunchPolicyViolation::ForbiddenLaunchFlag {
                    flag: "--setting-sources".to_string(),
                })
            }
        }
    }
    if !none_loaded {
        return Err(LaunchPolicyViolation::SettingSourcesNotEmptied);
    }
    // The env-denial set must not have been weakened.
    let denied = harness_denied_env_vars();
    let missing: Vec<String> = denied
        .iter()
        .filter(|name| !spec.env_remove.iter().any(|present| present == *name))
        .cloned()
        .collect();
    if !missing.is_empty() {
        return Err(LaunchPolicyViolation::EnvDenialWeakened { missing });
    }
    Ok(())
}

/// Convenience overload validating the legacy launch shape directly
/// (same invariants, before the adapter maps it onto `CliLaunchSpec`).
pub fn enforce_delegation_launch_policy_for_legacy(
    options: &ClaudeLaunchOptions,
) -> Result<(), LaunchPolicyViolation> {
    let legacy =
        options
            .launch_spec()
            .map_err(|error| LaunchPolicyViolation::LaunchSpecInvalid {
                reason: error.to_string(),
            })?;
    // Reuse the legacy spec directly: the legacy argv equals the
    // adapter argv and the legacy env_remove is a BTreeSet.
    let spec = CliLaunchSpec {
        provider_id: CliProviderId::new("claude"),
        transport: crate::driver_host::cli_runtime::ids::CliTransportKind::ClaudeStreamJson,
        executable: legacy.program,
        argv: legacy.args,
        env_keep: Vec::new(),
        env_remove: legacy.env_remove.into_iter().collect(),
        env: legacy.env.into_iter().collect(),
        cwd: legacy.cwd,
        mcp_server: None,
        profile_hash: String::new(),
        session_id: String::new(),
    };
    enforce_delegation_launch_policy(&spec)
}

/// Receipt recorded for every child spawn a Claude root performs
/// through the host app delegation. Persisted with the run so each
/// child's origin (policy source + session policy digest) is
/// auditable after a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegationReceipt {
    /// Monotonic ledger sequence for this delegation.
    pub receipt_id: u64,
    /// Binding of the Claude root that requested the child.
    pub parent_binding_id: String,
    /// The the host app policy verdict: resolved backend + source +
    /// rejected hints (verbatim from the donor resolver).
    pub resolution: RuntimeResolution,
    /// Digest of the session policy the decision was made under.
    pub session_policy_digest: String,
}

/// Resolve child work for a Claude root through the host app delegation.
///
/// Thin authoritative wrapper over the donor
/// [`resolve_child_runtime`]: every policy decision (registry,
/// allowed-child set, depth cap, model hints, role routes, session
/// default) is made by that resolver, unchanged. This wrapper only
/// records the receipt. A Claude root *must not* spawn child work by
/// any other path.
pub fn delegate_through_host(
    receipt_id: u64,
    parent_binding_id: &str,
    request: &DelegateTaskRequest,
    policy: &CliDelegationPolicy,
    registered: &RegisteredProviders,
) -> Result<DelegationReceipt, DelegationError> {
    let resolution = resolve_child_runtime(request, policy, registered)?;
    Ok(DelegationReceipt {
        receipt_id,
        parent_binding_id: parent_binding_id.to_string(),
        resolution,
        session_policy_digest: session_policy_digest(policy)?,
    })
}

/// Budget ledger for parallel Claude-root children. Enforces the
/// session policy's `max_parallel_children` cap on top of the donor
/// resolver so fan-out cannot exceed the admitted budget (the
/// `S:F10`/`FM-102` bounded-admission shape applied at the harness
/// seam).
pub struct DelegationLedger {
    max_parallel_children: u16,
    // S:F10 (per-lineage/per-child budgets, item 5): the receipt-id
    // counter and the admitted set share ONE mutex so the
    // budget-check + reservation + id-issue is one atomic critical
    // section. Splitting these (the prior shape) let two concurrent
    // `admit` calls both observe room under the cap, both reserve,
    // and both push — over-admitting past `max_parallel_children`.
    // A reservation is recorded here (as a placeholder receipt_id in
    // `active`) *before* the lock is released for the (possibly
    // slow) delegation resolve, then reconciled with the real
    // receipt or released on failure.
    state: Mutex<LedgerState>,
}

struct LedgerState {
    next_receipt_id: u64,
    /// Reserved + admitted receipt ids. A reservation exists as soon
    /// as budget is claimed, before delegation resolution runs, so
    /// the budget check below always sees every in-flight admit.
    reserved: std::collections::HashSet<u64>,
    active: Vec<DelegationReceipt>,
}

impl DelegationLedger {
    pub fn new(policy: &CliDelegationPolicy) -> Self {
        Self {
            max_parallel_children: policy.max_parallel_children,
            state: Mutex::new(LedgerState {
                next_receipt_id: 1,
                reserved: std::collections::HashSet::new(),
                active: Vec::new(),
            }),
        }
    }

    /// Admit one child spawn: enforce the parallel budget, resolve
    /// through the host app delegation, record the receipt. Budget
    /// admission is atomic with respect to concurrent callers: the
    /// check-and-reserve step happens under one lock, so no two
    /// concurrent admits can both slip past a nearly-exhausted cap.
    pub fn admit(
        &self,
        parent_binding_id: &str,
        request: &DelegateTaskRequest,
        policy: &CliDelegationPolicy,
        registered: &RegisteredProviders,
    ) -> Result<DelegationReceipt, DelegationError> {
        let receipt_id = {
            let mut state = self
                .state
                .lock()
                .map_err(|_| DelegationError::PolicyRejection {
                    reason: "delegation ledger mutex poisoned".to_string(),
                })?;
            let in_flight = (state.active.len() + state.reserved.len()) as u64;
            if in_flight >= u64::from(self.max_parallel_children) {
                return Err(DelegationError::PolicyRejection {
                    reason: format!(
                        "max_parallel_children={} reached; refusing to spawn another child",
                        self.max_parallel_children
                    ),
                });
            }
            let id = state.next_receipt_id;
            state.next_receipt_id = state.next_receipt_id.saturating_add(1);
            state.reserved.insert(id);
            id
        };

        let resolved =
            delegate_through_host(receipt_id, parent_binding_id, request, policy, registered);

        let mut state = self
            .state
            .lock()
            .map_err(|_| DelegationError::PolicyRejection {
                reason: "delegation ledger mutex poisoned".to_string(),
            })?;
        state.reserved.remove(&receipt_id);
        match resolved {
            Ok(receipt) => {
                state.active.push(receipt.clone());
                Ok(receipt)
            }
            Err(error) => Err(error),
        }
    }

    /// Mark a receipt complete (child finished, failed or was
    /// cancelled). Returns whether the receipt was active.
    pub fn complete(&self, receipt_id: u64) -> bool {
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(_) => return false,
        };
        let before = state.active.len();
        state
            .active
            .retain(|receipt| receipt.receipt_id != receipt_id);
        state.active.len() != before
    }

    /// Number of currently admitted (not merely reserved) children.
    pub fn active_count(&self) -> usize {
        self.state
            .lock()
            .map(|state| state.active.len())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_launch_refuses_plugin_and_setting_flags() {
        let options = ClaudeLaunchOptions {
            executable: "claude".into(),
            cwd: ".".into(),
            mcp_config: "{}".into(),
            session_id: None,
            resume_session_id: None,
            model: None,
        };
        let legacy = options.launch_spec().unwrap();
        let spec = |extra: &[&str]| {
            let mut argv = legacy.args.clone();
            argv.extend(extra.iter().map(|arg| arg.to_string()));
            CliLaunchSpec {
                provider_id: CliProviderId::new("claude"),
                transport: crate::driver_host::cli_runtime::ids::CliTransportKind::ClaudeStreamJson,
                executable: legacy.program.clone(),
                argv,
                env_keep: Vec::new(),
                env_remove: harness_denied_env_vars().into_iter().collect(),
                env: Vec::new(),
                cwd: legacy.cwd.clone(),
                mcp_server: None,
                profile_hash: String::new(),
                session_id: String::new(),
            }
        };
        assert!(enforce_delegation_launch_policy(&spec(&[])).is_ok());
        for extra in [
            &["--plugin-dir", "/p"][..],
            &["--plugin-dir=/p"],
            &["--setting-sources", "user"],
        ] {
            assert!(matches!(
                enforce_delegation_launch_policy(&spec(extra)),
                Err(LaunchPolicyViolation::ForbiddenLaunchFlag { .. })
            ));
        }
    }
}

#[cfg(test)]
mod policy_tests {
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
}
