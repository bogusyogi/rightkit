use super::*;

/// Rule id prefix of the fail-closed ABAC policy installed when a configured
/// policy cannot be loaded.
#[cfg(test)]
pub(in super::super) const ABAC_POLICY_INVALID_RULE: &str =
    rightkit_agent_policy::POLICY_INVALID_RULE_PREFIX;

/// A PDP that denies every tool call, for a policy that exists but cannot be
/// read or parsed. Falling back to "no ABAC" would silently drop every deny
/// rule the operator wrote, so the session fails closed instead. The rule id
/// (shown in every denial's reason and `abac:<id>` policy source) names the
/// file to fix and says a new session is needed; a read or edit of exactly
/// that file asks instead of being denied, so the user is never locked out of
/// the repair (audit 2026-11-05 round 2, M2).
pub(in super::super) fn fail_closed_abac_pdp(
    source: &str,
    error: &str,
    fix_target: &str,
    recovery_paths: &[String],
) -> rightkit_agent_policy::PolicyDecisionPoint {
    rightkit_agent_policy::PolicyDecisionPoint::fail_closed(
        source,
        error,
        fix_target,
        recovery_paths,
    )
}

/// The config files that can carry `permissions.abac_yaml`, in the forms a
/// tool call's `path` argument may name them.
pub(in super::super) fn inline_abac_recovery_paths(workspace_root: &str) -> (String, Vec<String>) {
    let workspace_config = std::path::Path::new(workspace_root.trim())
        .join(rightkit_agent_config::state_dir_name())
        .join("config.toml");
    let mut files = Vec::new();
    if let Some(root) = rightkit_agent_config::state_root() {
        files.push(root.join("config.toml").display().to_string());
    }
    files.push(workspace_config.display().to_string());
    let fix_target = format!("permissions.abac_yaml in {}", files.join(" or "));
    files.push(format!(
        "{}/config.toml",
        rightkit_agent_config::state_dir_name()
    ));
    files.push(format!(
        "./{}/config.toml",
        rightkit_agent_config::state_dir_name()
    ));
    (fix_target, files)
}

/// Load the session's ABAC policy (FM-026). Precedence: inline
/// `permissions.abac_yaml` wins over `<workspace>/<state folder>/policy.abac.yaml`.
/// The repository file takes effect only in a trusted workspace (rule 51).
/// A policy that exists but fails to read or parse fails closed.
pub(in super::super) fn load_session_abac_pdp(
    inline_yaml: Option<&str>,
    workspace_root: &str,
    workspace_trust: rightkit_agent_policy::WorkspaceTrust,
) -> Option<Arc<rightkit_agent_policy::PolicyDecisionPoint>> {
    if let Some(yaml) = inline_yaml.filter(|value| !value.trim().is_empty()) {
        return Some(Arc::new(
            match rightkit_agent_policy::PolicyDecisionPoint::from_yaml_like(yaml) {
                Ok(pdp) => pdp,
                Err(error) => {
                    tracing::error!(error = %error, "permissions.abac_yaml parse failed; denying every tool call");
                    let (fix_target, recovery) = inline_abac_recovery_paths(workspace_root);
                    fail_closed_abac_pdp("permissions.abac_yaml", &error, &fix_target, &recovery)
                }
            },
        ));
    }
    let path = std::path::Path::new(workspace_root.trim())
        .join(rightkit_agent_config::state_dir_name())
        .join("policy.abac.yaml");
    // Round 2 L1: `Path::exists` is false on any stat error (EACCES on
    // the state folder, a dangling symlink), which dropped the policy. Only a
    // definite "not found" means there is no policy; anything else is read
    // below and fails closed if it cannot be.
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        _ => {}
    }
    if !matches!(
        workspace_trust,
        rightkit_agent_policy::WorkspaceTrust::Trusted
    ) {
        tracing::warn!(path = %path.display(), "policy.abac.yaml ignored: the workspace is not trusted");
        return None;
    }
    let source = path.display().to_string();
    let recovery = vec![
        source.clone(),
        format!(
            "{}/policy.abac.yaml",
            rightkit_agent_config::state_dir_name()
        ),
        format!(
            "./{}/policy.abac.yaml",
            rightkit_agent_config::state_dir_name()
        ),
    ];
    let pdp = match std::fs::read_to_string(&path) {
        Ok(text) => match rightkit_agent_policy::PolicyDecisionPoint::from_yaml_like(&text) {
            Ok(pdp) => pdp,
            Err(error) => {
                tracing::error!(path = %source, error = %error, "policy.abac.yaml parse failed; denying every tool call");
                fail_closed_abac_pdp(&source, &error, &source, &recovery)
            }
        },
        Err(error) => {
            tracing::error!(path = %source, error = %error, "policy.abac.yaml read failed; denying every tool call");
            fail_closed_abac_pdp(&source, &error.to_string(), &source, &recovery)
        }
    };
    Some(Arc::new(pdp))
}

/// What a session git made no worktree for answers, when its workspace is a repository with a
/// commit and so could have had one. `None` otherwise: there is no worktree to have, and the session
/// runs in place.
pub(in super::super) fn isolation_refused(
    workspace: &std::path::Path,
    why: &str,
) -> Option<String> {
    crate::git_workspace::has_commit(workspace).then(|| format!(
        "Session refused: in bypass mode this workspace's session must run in a git worktree of its own, and git could not make one ({why}). Nothing runs in your folder. Choose another permission mode, or fix the repository, and start a new session."
    ))
}

impl LiveSession {
    /// Why this running session may not be switched to `mode`: a session starting in it would be
    /// given a worktree of its own and this one has none. `None` also for a session already in
    /// `mode`, and for a folder that can have no worktree, where such a session runs in place.
    pub(crate) fn bypass_switch_refusal(
        &self,
        mode: rightkit_agent_policy::PermissionMode,
        trust: rightkit_agent_policy::WorkspaceTrust,
    ) -> Option<String> {
        let unchanged = self
            .permission_mode_tx
            .as_ref()
            .is_some_and(|tx| *tx.borrow() == mode);
        if unchanged || !rightkit_agent_policy::TrustPolicy::requires_isolation(mode, trust) {
            return None;
        }
        let folder = std::path::Path::new(self.workspace_root.trim());
        // A sub-agent may share its parent's worktree; any other session needs the one in its name.
        let isolated = is_engine_isolation_worktree(folder)
            && (self.parent_session_id.is_some()
                || folder
                    .file_name()
                    .is_some_and(|name| name == self.id.as_str()));
        // With no folder, or the root of the disk, a starting session gets a temporary one.
        let in_place = !folder.as_os_str().is_empty()
            && folder != std::path::Path::new("/")
            && !crate::git_workspace::has_commit(folder);
        (!isolated && !in_place).then(|| {
            "Bypass is refused for this running session: it works in your folder, and in bypass mode \
             a session must run in a git worktree of its own. Start a new session in bypass mode."
                .to_string()
        })
    }
}

#[cfg(test)]
mod isolation_refusal_tests {
    use super::*;

    fn git(folder: &std::path::Path, args: &[&str]) {
        let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let done = rightkit_child_process::command_std("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", nowhere)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(folder)
            .status()
            .expect("git runs");
        assert!(done.success(), "git {args:?}");
    }

    fn bypass_session(state: &DaemonState, id: &str, workspace: &str) -> Arc<LiveSession> {
        use rightkit_agent_coding_tools::process_resource_authority as authority;
        let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
        state.create_session_with_options(
            id,
            None,
            workspace,
            id,
            None,
            SessionRuntimeOptions {
                permission_mode: Some(rightkit_agent_policy::PermissionMode::Bypass),
                ..SessionRuntimeOptions::default()
            },
        )
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_repository_git_can_make_no_worktree_of_is_refused_not_run_in_place() {
        let state = crate::scratch_state::scratch_daemon();
        let folder = tempfile::tempdir().expect("folder");
        let repo = folder.path().join("repo");
        std::fs::create_dir(&repo).expect("repo");
        // Its data lies elsewhere, so the sandboxed `git worktree add` is refused.
        let data = folder.path().join("data");
        let separate = format!("--separate-git-dir={}", data.display());
        git(&repo, &["init", "--quiet", &separate]);
        git(
            &repo,
            &["commit", "--quiet", "--allow-empty", "-m", "first"],
        );
        let workspace = repo.to_string_lossy().into_owned();
        let live = bypass_session(&state, "refused-isolation", &workspace);
        assert!(live.msg_tx.is_none());
        assert_ne!(live.workspace_root, workspace);
        assert!(live.no_engine_reply().starts_with("Session refused"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_folder_that_can_have_no_worktree_runs_in_place() {
        let state = crate::scratch_state::scratch_daemon();
        let plain = tempfile::tempdir().expect("plain folder");
        let unborn = tempfile::tempdir().expect("repository without a commit");
        git(unborn.path(), &["init", "--quiet"]);
        for (id, folder) in [("in-place-plain", &plain), ("in-place-unborn", &unborn)] {
            let workspace = folder.path().to_string_lossy().into_owned();
            let live = bypass_session(&state, id, &workspace);
            assert_eq!(live.workspace_root, workspace, "{id}");
            assert!(live.isolation_refusal.is_none(), "{id}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_running_session_switches_to_bypass_only_where_it_could_have_started_in_it() {
        use rightkit_agent_coding_tools::process_resource_authority as authority;
        use rightkit_agent_policy::PermissionMode;
        let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
        let state = crate::scratch_state::scratch_daemon();
        let plain = tempfile::tempdir().expect("plain folder");
        let repo = tempfile::tempdir().expect("repository");
        git(repo.path(), &["init", "--quiet"]);
        git(
            repo.path(),
            &["commit", "--quiet", "--allow-empty", "-m", "first"],
        );
        let trusted = |folder: &tempfile::TempDir| {
            let workspace = folder.path().to_string_lossy().into_owned();
            let record = crate::api_stores::WorkspaceTrustRecord {
                trust: "trusted".to_string(),
                // The other in-memory records are dropped at the next read of the trust file.
                approved_by: Some("--trust-workspace".to_string()),
                updated_at: rightkit_agent_engine_protocol::now_iso(),
            };
            let key = crate::api::workspace_trust_key(&workspace);
            crate::api::lock_recover(&state.workspace_trust_store, "state.workspace_trust_store")
                .projects
                .insert(key, record);
            workspace
        };
        let (plain, repo) = (trusted(&plain), trusted(&repo));
        let switch = |live: &Arc<LiveSession>| {
            crate::api_permissions::apply_live_permission_mode(
                &state,
                live,
                PermissionMode::Bypass,
                false,
            )
        };

        let in_folder = state.create_session("switch-in-repo", None, &repo, "in repo", None);
        let refusal = switch(&in_folder).expect_err("it works in the folder itself");
        assert!(refusal.contains("worktree of its own"), "{refusal}");
        let tx = in_folder.permission_mode_tx.as_ref().expect("mode channel");
        assert_ne!(*tx.borrow(), PermissionMode::Bypass);

        let in_plain = state.create_session("switch-plain", None, &plain, "plain", None);
        assert_eq!(switch(&in_plain), Ok(()));

        let isolated = bypass_session(&state, "switch-isolated", &repo);
        assert_ne!(isolated.workspace_root, repo);
        let tx = isolated.permission_mode_tx.as_ref().expect("mode channel");
        tx.send_replace(PermissionMode::Ask);
        assert_eq!(switch(&isolated), Ok(()));
        assert_eq!(*tx.borrow(), PermissionMode::Bypass);
    }
}

/// Serialises the check-then-insert window of session creation (CR3).
pub(in super::super) static SESSION_CREATE_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Run `act` while no session can be constructed, so what it finds not live stays so until it is done.
pub(crate) fn while_no_session_is_created<T>(act: impl FnOnce() -> T) -> T {
    let _paused = SESSION_CREATE_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    act()
}

#[cfg(test)]
mod abac_load_tests {
    use super::{load_session_abac_pdp, ABAC_POLICY_INVALID_RULE};
    use rightkit_agent_policy::{
        CapabilityClass, PermissionDecision, PermissionEngine, PermissionMode, PolicyRequest,
        WorkspaceTrust,
    };

    fn verdict_under_bypass(
        pdp: &rightkit_agent_policy::PolicyDecisionPoint,
        tool: &str,
    ) -> rightkit_agent_policy::PermissionVerdict {
        let mut engine = PermissionEngine::new();
        engine.set_pdp(pdp.clone());
        engine.evaluate_with_request(
            Some(&PolicyRequest::new(tool)),
            CapabilityClass::ReadFile,
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
            None,
            false,
        )
    }

    /// A misspelt effect is refused by `from_yaml_like` (policy M1/M2).
    const BROKEN_POLICY: &str = "rules:\n  - id: block-shell\n    effect: denny\n    tool: shell\n";

    fn write_policy(dir: &std::path::Path, text: &str) {
        std::fs::create_dir_all(dir.join(rightkit_agent_config::state_dir_name())).unwrap();
        std::fs::write(
            dir.join(rightkit_agent_config::state_dir_name())
                .join("policy.abac.yaml"),
            text,
        )
        .unwrap();
    }

    #[test]
    fn unparseable_policy_file_denies_every_tool_call() {
        let dir = tempfile::tempdir().unwrap();
        write_policy(dir.path(), BROKEN_POLICY);
        let pdp =
            load_session_abac_pdp(None, dir.path().to_str().unwrap(), WorkspaceTrust::Trusted)
                .expect("an existing but broken policy must not be dropped");
        for tool in ["read_file", "shell", "write_file"] {
            let verdict = verdict_under_bypass(&pdp, tool);
            assert_eq!(verdict.decision, PermissionDecision::Deny, "{tool}");
            assert!(
                verdict
                    .policy_source
                    .starts_with(&format!("abac:{ABAC_POLICY_INVALID_RULE}")),
                "{}",
                verdict.policy_source
            );
            assert!(
                verdict.reason.contains("policy.abac.yaml"),
                "{}",
                verdict.reason
            );
        }
    }

    #[test]
    fn unparseable_inline_policy_denies_every_tool_call() {
        crate::scratch_state::use_scratch_state();
        let dir = tempfile::tempdir().unwrap();
        let pdp = load_session_abac_pdp(
            Some(BROKEN_POLICY),
            dir.path().to_str().unwrap(),
            WorkspaceTrust::Trusted,
        )
        .expect("a broken inline policy must not be dropped");
        let verdict = verdict_under_bypass(&pdp, "shell");
        assert_eq!(verdict.decision, PermissionDecision::Deny);
        assert!(
            verdict.reason.contains("permissions.abac_yaml"),
            "{}",
            verdict.reason
        );
    }

    /// Round 2 M2: the broken policy file itself stays reachable (with
    /// approval), and every other denial says which file to fix and that a
    /// new session is needed.
    #[test]
    fn broken_policy_leaves_a_recovery_path_to_the_file() {
        let dir = tempfile::tempdir().unwrap();
        write_policy(dir.path(), "rules:\n  - id: r\n    effect: allow\n    tool: shell\n    atribute: command\n    op: eq\n    value: ls\n");
        let pdp =
            load_session_abac_pdp(None, dir.path().to_str().unwrap(), WorkspaceTrust::Trusted)
                .expect("a broken policy fails closed");
        let shell = verdict_under_bypass(&pdp, "shell");
        assert_eq!(shell.decision, PermissionDecision::Deny);
        assert!(shell.reason.contains("new session"), "{}", shell.reason);
        assert!(shell.reason.contains("atribute"), "{}", shell.reason);
        let file = dir
            .path()
            .join(rightkit_agent_config::state_dir_name())
            .join("policy.abac.yaml");
        for path in [
            file.display().to_string(),
            format!(
                "{}/policy.abac.yaml",
                rightkit_agent_config::state_dir_name()
            ),
        ] {
            let mut engine = PermissionEngine::new();
            engine.set_pdp((*pdp).clone());
            let verdict = engine.evaluate_with_request(
                Some(&PolicyRequest::new("edit_file").with_attribute("path", path.clone())),
                CapabilityClass::WriteFile,
                PermissionMode::Bypass,
                WorkspaceTrust::Trusted,
                Some(&path),
                false,
            );
            assert_eq!(
                verdict.decision,
                PermissionDecision::Ask,
                "{path}: {}",
                verdict.reason
            );
        }
    }

    /// Round 2 L1: a policy path that exists but cannot be stat'ed or read
    /// (here a dangling symlink, which `Path::exists` reports as absent)
    /// fails closed instead of installing no policy.
    #[cfg(unix)]
    #[test]
    fn dangling_policy_symlink_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(rightkit_agent_config::state_dir_name())).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("missing-target.yaml"),
            dir.path()
                .join(rightkit_agent_config::state_dir_name())
                .join("policy.abac.yaml"),
        )
        .unwrap();
        let pdp =
            load_session_abac_pdp(None, dir.path().to_str().unwrap(), WorkspaceTrust::Trusted)
                .expect("an unreadable policy must not be dropped");
        assert_eq!(
            verdict_under_bypass(&pdp, "shell").decision,
            PermissionDecision::Deny
        );
    }

    #[test]
    fn missing_policy_file_installs_no_pdp() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            load_session_abac_pdp(None, dir.path().to_str().unwrap(), WorkspaceTrust::Trusted)
                .is_none()
        );
    }

    #[test]
    fn untrusted_workspace_still_ignores_the_repository_file() {
        let dir = tempfile::tempdir().unwrap();
        write_policy(dir.path(), BROKEN_POLICY);
        assert!(load_session_abac_pdp(
            None,
            dir.path().to_str().unwrap(),
            WorkspaceTrust::Untrusted
        )
        .is_none());
    }
}

/// The tool servers the user set up, as a session's engine reaches them. Both engines of a session
/// (the one that asks the model, and the one behind a wrapped CLI) are given this.
pub(crate) async fn load_session_mcp(
    workspace: &str,
    none: bool,
    safe_mode: bool,
    mcp_config: Option<&str>,
    workspace_trust: rightkit_agent_policy::WorkspaceTrust,
    pool: &Arc<rightkit_mcp::agent_mcp::McpTransportPool>,
) -> rightkit_mcp::agent_mcp::McpManager {
    if none {
        return rightkit_mcp::agent_mcp::McpManager::new();
    }
    // Canonical pooling (master-change 3.4): sessions in this workspace that configure the same
    // server share one transport.
    let launcher = rightkit_agent_server_config::governed_mcp_process_launcher()
        .expect("MCP process authority must be installed by host composition");
    let launch_context = rightkit_sandbox::execution::ProcessLaunchContext {
        workspace_root: workspace.to_string(),
        sandbox_profile: safe_mode.then(|| "mcp".to_string()),
        sandbox_required: safe_mode,
        network_required: false,
    };
    // A203: project-scoped MCP declarations (`.mcp.json`, `<state folder>/mcp.json`) load only for
    // a workspace this session resolved as explicitly Trusted; every other posture is fail-closed.
    let project_trust = if workspace_trust == rightkit_agent_policy::WorkspaceTrust::Trusted {
        rightkit_mcp::agent_mcp::ProjectTrust::Trusted
    } else {
        rightkit_mcp::agent_mcp::ProjectTrust::Untrusted
    };
    rightkit_mcp::agent_mcp::load_for_session(
        Some(std::path::Path::new(workspace)),
        mcp_config.map(std::path::Path::new),
        pool,
        launcher,
        launch_context,
        project_trust,
    )
    .await
}

/// The tool lists this session's registry is built from: the inherited ceiling (`allowed_tools`,
/// `disallowed_tools`) narrowed by its own profile (`own_toolset`), which children do not inherit.
/// An unknown own profile fails closed: the session is offered no tools (issue 489).
pub(in super::super) fn own_tool_limit(
    options: &SessionRuntimeOptions,
    workspace_config: &rightkit_agent_config::HostConfig,
) -> (Vec<String>, Vec<String>) {
    let ceiling = (
        options.allowed_tools.clone(),
        options.disallowed_tools.clone(),
    );
    let Some(own) = options
        .own_toolset
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return ceiling;
    };
    match crate::api_toolsets::resolve_toolset_profile_with_config(own, workspace_config) {
        Ok(profile) => {
            crate::api_toolsets::apply_toolset_profile(Some(&profile), ceiling.0, ceiling.1)
        }
        Err(_) => {
            // Issue 489: fail closed. An unknown name grants no tools (an allowlist that
            // matches nothing), never the full surface.
            tracing::error!(toolset = %own, "own toolset is not a known profile; the session gets no tools");
            (
                vec!["__unknown_toolset_grants_nothing__".to_string()],
                ceiling.1,
            )
        }
    }
}

#[cfg(test)]
mod role_compact_window_tests {
    use super::*;

    fn config_with(role: &str, window: u64) -> rightkit_agent_config::HostConfig {
        let mut config = rightkit_agent_config::HostConfig::default();
        config.orchestration.agents.insert(
            role.to_string(),
            rightkit_agent_config::AgentOverride {
                compact_window_tokens: window,
                ..Default::default()
            },
        );
        config
    }

    fn policy() -> rightkit_agent_engine_core::CompactionModelPolicy {
        rightkit_agent_engine_core::CompactionModelPolicy::known("m", 200_000, 80, 20_000, 8_000)
    }

    #[test]
    fn a_smaller_role_window_lowers_the_policy_window() {
        let window = role_compact_window_tokens(&config_with("coder", 50_000), Some("coder"));
        let lowered = apply_role_compact_window(policy(), window);
        assert_eq!(lowered.context_window_tokens, Some(50_000));
        assert_eq!(lowered.model_id, "m");
    }

    #[test]
    fn a_zero_larger_or_unlisted_role_window_changes_nothing() {
        let window = |config: &rightkit_agent_config::HostConfig, role: Option<&str>| {
            role_compact_window_tokens(config, role)
        };
        assert_eq!(
            apply_role_compact_window(policy(), window(&config_with("coder", 0), Some("coder"))),
            policy()
        );
        assert_eq!(
            apply_role_compact_window(
                policy(),
                window(&config_with("coder", 900_000), Some("coder"))
            ),
            policy()
        );
        assert_eq!(
            apply_role_compact_window(
                policy(),
                window(&config_with("coder", 50_000), Some("other"))
            ),
            policy()
        );
        assert_eq!(
            apply_role_compact_window(policy(), window(&config_with("coder", 50_000), None)),
            policy()
        );
    }
}

/// True when `<base>/<below>` is that very folder: no link below `base` leads somewhere else.
/// Both sides start from a canonical path, so Windows spells both `\\?\`.
pub(in super::super) fn is_unlinked_worktree_folder(
    base: &std::path::Path,
    below: &std::path::Path,
) -> bool {
    match (base.canonicalize(), base.join(below).canonicalize()) {
        (Ok(root), Ok(real)) => real == root.join(below),
        _ => false,
    }
}

/// True when something already on disk on the way from `base` down `below` is a link, or cannot be
/// told apart from one. Folders not made yet are fine.
pub(in super::super) fn leads_elsewhere(base: &std::path::Path, below: &std::path::Path) -> bool {
    let mut walked = std::path::PathBuf::new();
    for part in below.components() {
        walked.push(part);
        // `symlink_metadata` also finds a link whose target is missing.
        match base.join(&walked).symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
            _ if !is_unlinked_worktree_folder(base, &walked) => return true,
            _ => {}
        }
    }
    false
}

impl DaemonState {
    /// Why `mode` may not be applied to `live`: it calls for the session's own worktree, and a link
    /// on the way there stops that being made.
    pub(crate) fn linked_isolation_refusal(
        &self,
        live: &LiveSession,
        mode: rightkit_agent_policy::PermissionMode,
        trust: rightkit_agent_policy::WorkspaceTrust,
    ) -> Option<String> {
        let root = std::path::Path::new(live.workspace_root.trim());
        let below = std::path::Path::new(rightkit_agent_config::state_dir_name())
            .join("worktrees")
            .join(&live.id);
        (rightkit_agent_policy::TrustPolicy::requires_isolation(mode, trust)
            // Session create does not look below an empty or filesystem root either.
            && root.parent().is_some()
            && leads_elsewhere(root, &below))
        .then(|| "Bypass is refused: the folder for this session's isolated worktree is a link or cannot be checked".to_string())
    }
}

/// False when a stored session root is no longer reached without a link: from `top`, its top
/// session's root, when it lies under that, and from the folder holding an engine checkout
/// (`<state dir>/worktrees/<name>` or a pooled one) when it runs through one.
pub(in super::super) fn is_unlinked_stored_root(
    top: &std::path::Path,
    root: &std::path::Path,
) -> bool {
    // A caller may have spelled the root from the canonical form of `top`.
    let real_top = top.canonicalize().unwrap_or_else(|_| top.to_path_buf());
    let plain_top = crate::api_permissions::strip_verbatim_prefix(&real_top.to_string_lossy());
    let linked_below_top = root
        .strip_prefix(top)
        .or_else(|_| root.strip_prefix(&real_top))
        .or_else(|_| root.strip_prefix(&plain_top))
        .is_ok_and(|rest| {
            top.parent().is_some()
                && !rest.as_os_str().is_empty()
                && !is_unlinked_worktree_folder(top, rest)
        });
    if linked_below_top {
        return false;
    }
    let state = rightkit_agent_config::state_dir_name();
    let parts: Vec<_> = root.components().collect();
    let first_checkout = parts.windows(3).position(|level| {
        level[0].as_os_str() == std::ffi::OsStr::new(state)
            && ["worktrees", "subagent-worktree-pool"]
                .iter()
                .any(|folder| level[1].as_os_str() == *folder)
    });
    // One comparison from the outermost checkout down covers every level nested in it.
    first_checkout.is_none_or(|at| {
        let base: std::path::PathBuf = parts[..at].iter().collect();
        let below: std::path::PathBuf = parts[at..].iter().collect();
        is_unlinked_worktree_folder(&base, &below)
    })
}

/// The stored root of a session as an absolute path. Older sub-sessions hold a worktree path as the
/// caller spelled it, from the parent's workspace. Only a direct child's parent is known to be the
/// top session, so `None` for any other relative root and for one that does not lie under `top`.
pub(in super::super) fn absolute_stored_root(
    top: &str,
    direct_child: bool,
    root: String,
) -> Option<String> {
    let path = std::path::Path::new(root.trim());
    if root.trim().is_empty() || root.trim() == top || path.is_absolute() {
        return Some(root);
    }
    let joined = std::path::Path::new(top).join(path);
    (direct_child && joined.is_absolute() && joined.starts_with(top))
        .then(|| joined.to_string_lossy().into_owned())
}

/// The folder a fork of the sub-session `child` starts in, or `None` when a resume of `child` would
/// refuse its stored one.
pub(crate) fn inherited_child_root(
    child: &rightkit_agent_engine_storage::SessionRow,
    rows: &[rightkit_agent_engine_storage::SessionRow],
) -> Option<String> {
    let top_id = persisted_lineage_root_id(&child.id, rows);
    let top = rows
        .iter()
        .find(|row| row.id == top_id)
        .map(|row| row.workspace_root.trim())
        .unwrap_or_default();
    let direct = child.parent_session_id.as_deref() == Some(top_id.as_str());
    let root = absolute_stored_root(top, direct, child.workspace_root.clone())?;
    let kept = root.trim().is_empty()
        || is_unlinked_stored_root(std::path::Path::new(top), std::path::Path::new(root.trim()));
    kept.then_some(root)
}

/// True when `workspace` is a linked git worktree the engine made under
/// `<workspace>/<state dir>/worktrees/<name>`.
pub(in super::super) fn is_engine_isolation_worktree(workspace: &std::path::Path) -> bool {
    let Some(worktrees) = workspace.parent() else {
        return false;
    };
    worktrees
        .file_name()
        .is_some_and(|name| name == "worktrees")
        && worktrees
            .parent()
            .and_then(|state| state.file_name())
            .is_some_and(|name| {
                name == std::ffi::OsStr::new(&rightkit_agent_config::state_dir_name())
            })
        && rightkit_agent_coding_tools::repository_root::linked_worktree_source(workspace).is_some()
}

#[cfg(test)]
mod hook_launch_tests {
    async fn run_local(command: String, stdin: Vec<u8>) -> std::process::Output {
        try_local(command, stdin).await.expect("hook runs")
    }

    async fn try_local(command: String, stdin: Vec<u8>) -> Result<std::process::Output, String> {
        let workspace = tempfile::tempdir().expect("workspace");
        let context = rightkit_sandbox::execution::ProcessLaunchContext {
            workspace_root: workspace.path().to_string_lossy().into_owned(),
            sandbox_profile: None,
            sandbox_required: false,
            network_required: false,
        };
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            super::run_hook_process(
                &rightkit_agent_coding_tools::process_launch::LocalProcessLaunchAdapter,
                super::hook_launch_spec(command, Vec::new(), context),
                Some(stdin),
            ),
        )
        .await
        .expect("hook finishes")
    }

    #[tokio::test]
    async fn a_daemon_hook_reads_the_event_on_stdin_and_one_that_ignores_it_finishes() {
        let echo = if cfg!(windows) {
            "findstr \"^\""
        } else {
            "cat"
        };
        let event = b"{\"tool_name\":\"write_file\"}\n".to_vec();
        let output = run_local(echo.to_string(), event).await;
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("\"tool_name\":\"write_file\""),
            "{output:?}"
        );
        let output = run_local("exit 2".to_string(), vec![b'x'; 1024 * 1024]).await;
        assert_eq!(output.status.code(), Some(2), "{output:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_daemon_hook_whose_answer_comes_after_its_exit_is_an_error() {
        let late = r#"(sleep 4; echo '{"decision":"deny"}') & exit 0"#;
        let error = try_local(late.to_string(), Vec::new())
            .await
            .expect_err("the denial was not read");
        assert!(error.contains("may be incomplete"), "{error}");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_daemon_hook_with_a_quoted_path_keeps_its_quotes() {
        let dir = tempfile::tempdir().expect("dir");
        let folder = dir.path().join("with space");
        std::fs::create_dir(&folder).expect("folder");
        std::fs::write(folder.join("hook.cmd"), "@echo quoted-ran\r\n").expect("script");
        let command = format!("\"{}\"", folder.join("hook.cmd").display());
        let output = run_local(command, Vec::new()).await;
        assert!(String::from_utf8_lossy(&output.stdout).contains("quoted-ran"));
    }
}
