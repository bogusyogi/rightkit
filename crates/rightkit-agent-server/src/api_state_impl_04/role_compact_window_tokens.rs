use super::*;

/// The role's `[orchestration.agents.<role>] compact-window-tokens` (0 when the role or the key is absent).
pub(crate) fn role_compact_window_tokens(
    config: &rightkit_agent_config::HostConfig,
    role: Option<&str>,
) -> u64 {
    role.and_then(|role| config.orchestration.agents.get(role))
        .map(|agent| agent.compact_window_tokens)
        .unwrap_or(0)
}

/// `[orchestration.agents.<role>] compact-window-tokens`: the window this role's automatic compaction counts
/// against. It only lowers the policy's window: a larger value, a zero, or an unknown role leaves `policy` as
/// it is, so a child can compact early but never plan past what its model holds.
pub(crate) fn apply_role_compact_window(
    policy: rightkit_agent_engine_core::CompactionModelPolicy,
    window: u64,
) -> rightkit_agent_engine_core::CompactionModelPolicy {
    crate::provider_client::lower_policy_to_window(policy, window)
}

/// The loop guard's thresholds with the `[loop-detector]` and `[turn] tool-timeout-secs` keys
/// applied over the built-in values. A threshold of zero would stop every call, so it reads as 1.
pub(in super::super) fn loop_detector_config_for(
    config: &rightkit_agent_config::HostConfig,
) -> rightkit_agent_engine_core::engine::LoopDetectorConfig {
    let mut out = rightkit_agent_engine_core::engine::LoopDetectorConfig::default();
    let settings = &config.loop_detector;
    let pick = |value: Option<u32>, default: usize| value.map_or(default, |v| (v as usize).max(1));
    out.tool_loop_window_size = pick(settings.window_size, out.tool_loop_window_size);
    out.exact_warn_threshold = pick(settings.exact_warn_threshold, out.exact_warn_threshold);
    out.exact_stop_threshold = pick(settings.exact_stop_threshold, out.exact_stop_threshold);
    out.kind_warn_threshold = pick(settings.kind_warn_threshold, out.kind_warn_threshold);
    out.kind_stop_threshold = pick(settings.kind_stop_threshold, out.kind_stop_threshold);
    out.tool_await_secs = config.turn.tool_timeout_secs.map(u64::from);
    out
}

/// The wall-clock limit for one turn, from `max-wall-clock-minutes`. Zero
/// means no limit.
pub(in super::super) fn turn_wall_clock_limit(
    max_wall_clock_minutes: u32,
) -> Option<std::time::Duration> {
    (max_wall_clock_minutes > 0)
        .then(|| std::time::Duration::from_secs(u64::from(max_wall_clock_minutes) * 60))
}

/// The cost ceiling a new session starts with. A caller-supplied ceiling wins
/// as given. Otherwise the configured one applies: `per_session_max_usd` for a
/// root, `per_agent_call_max_usd` for a child. A configured value of zero means
/// no ceiling: a delegated child has no default cap (sessions rule 38).
pub(in super::super) fn effective_session_budget_ceiling(
    explicit: Option<f64>,
    configured: f64,
) -> f64 {
    match explicit.filter(|value| value.is_finite() && *value > 0.0) {
        Some(explicit) => explicit,
        None if configured.is_finite() && configured > 0.0 => configured,
        None => 0.0,
    }
}

/// Effective deny-glob lists: built-in defaults plus `[permissions]
/// deny-read-globs` / `deny-write-globs`. `None` when nothing is configured.
pub(in super::super) fn deny_globs_for_config(
    config: &rightkit_agent_config::HostConfig,
) -> Option<Arc<rightkit_agent_policy::DenyGlobSet>> {
    let permissions = &config.permissions;
    if permissions.deny_read_globs.is_empty() && permissions.deny_write_globs.is_empty() {
        return None;
    }
    match rightkit_agent_policy::DenyGlobSet::with_additional_patterns(
        permissions.deny_read_globs.clone(),
        permissions.deny_write_globs.clone(),
    ) {
        Ok(set) => Some(Arc::new(set)),
        Err(error) => {
            // Reject only the malformed entries; well-formed user denies stay
            // in force on top of the defaults.
            tracing::warn!(%error, "permissions deny globs invalid; dropping malformed entries");
            let valid = |p: &String| {
                rightkit_agent_policy::DenyGlobSet::with_patterns([p.clone()], []).is_ok()
            };
            let read: Vec<String> = permissions
                .deny_read_globs
                .iter()
                .filter(|p| valid(p))
                .cloned()
                .collect();
            let write: Vec<String> = permissions
                .deny_write_globs
                .iter()
                .filter(|p| valid(p))
                .cloned()
                .collect();
            rightkit_agent_policy::DenyGlobSet::with_additional_patterns(read, write)
                .ok()
                .map(Arc::new)
        }
    }
}

pub(in super::super) struct DaemonHookProcessLauncher;

/// Providerless sessions still need the canonical engine-owned tool dispatcher.
/// This client makes any accidental model turn fail closed while leaving tool
/// admission, permission, execution, & result shaping under `SessionEngine`.
pub(in super::super) struct ProviderlessLlm;

#[async_trait::async_trait]
impl rightkit_agent_engine_core::llm::LlmClient for ProviderlessLlm {
    async fn complete(
        &self,
        _messages: &[rightkit_agent_engine_protocol::TranscriptMessage],
    ) -> Result<rightkit_agent_engine_core::llm::LlmResponse, String> {
        Err("provider is not configured for this session".to_string())
    }
}

/// Binding identity for the host-issued compaction decision (see
/// `CompactionDecisionProvider`); stable across sessions of this host build.
pub(in super::super) const HOST_LOCAL_COMPACTION_BINDING: &str =
    "host-local:compaction-decision:v1";

pub(in super::super) fn hook_launch_spec(
    command: String,
    envs: Vec<(&'static str, String)>,
    context: rightkit_sandbox::execution::ProcessLaunchContext,
) -> rightkit_sandbox::execution::CommandLaunchSpec {
    rightkit_sandbox::execution::CommandLaunchSpec {
        program: if cfg!(windows) { "cmd" } else { "sh" }.to_string(),
        argv: if cfg!(windows) {
            vec!["/C".into(), command]
        } else {
            vec!["-c".into(), command]
        },
        cwd: context.workspace_root.clone(),
        context,
        env: envs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    }
}

/// A running hook. Dropped before its exit was read (the chain's timeout, a stopped turn), it stops
/// the hook's whole process tree, so no hook outlives the answer it was asked for.
pub(in super::super) struct RunningHook(
    pub(in super::super) Option<Box<dyn rightkit_sandbox::execution::ManagedChild>>,
);

impl Drop for RunningHook {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(async move {
                    if let Err(error) = child.cancel().await {
                        tracing::warn!(?error, "an abandoned hook could not be stopped");
                    }
                });
            }
            Err(_) => {
                child.start_kill();
            }
        }
    }
}

/// Spawn one hook and collect its bounded output. `stdin` (the event JSON) is written while the
/// output is drained and then closed; with `None` the pipe is closed at once. A hook that exits
/// or times out without reading never holds up the caller.
pub(in super::super) async fn run_hook_process(
    launcher: &dyn rightkit_sandbox::execution::ProcessLaunchAdapter,
    spec: rightkit_sandbox::execution::CommandLaunchSpec,
    stdin: Option<Vec<u8>>,
) -> Result<std::process::Output, String> {
    let mut running = RunningHook(Some(
        rightkit_sandbox::execution::ProcessLaunchAdapter::spawn(launcher, spec)
            .await
            .map_err(|error| format!("hook launch failed: {error:?}"))?,
    ));
    let child = running.0.as_mut().ok_or("hook launch failed")?;
    let pipe = child.take_stdin();
    let stdin_write = match (stdin, pipe) {
        (Some(bytes), Some(mut pipe)) => Some(tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            // A hook may exit without reading; that is its choice, not a hook failure.
            if pipe.write_all(&bytes).await.is_ok() {
                let _ = pipe.shutdown().await;
            }
        })),
        // Large arguments travel only here: a hook that cannot receive them must not run.
        (Some(_), None) => return Err("hook standard input is unavailable".to_string()),
        (None, _) => None,
    };
    // Both pipes are drained concurrently with the wait: an unread pipe
    // can deadlock the child, and capture is bounded so a runaway hook
    // cannot grow daemon memory without limit. After the hook exits the readers get a short
    // grace, so a process it left in the background holding a pipe cannot stall the turn; an answer
    // that is not complete by then is an error (`into_stdout`).
    let stdout_read = child.take_stdout().map(read_capped);
    let stderr_read = child.take_stderr().map(read_capped);
    let code = child
        .wait()
        .await
        .map_err(|error| format!("hook wait failed: {error:?}"))?;
    // It has exited: there is nothing left to stop. The handle is kept until the output is read: on
    // Windows, closing it ends a background process that still writes.
    let _exited = running.0.take();
    if let Some(task) = stdin_write {
        task.abort();
    }
    let (stdout, stderr) = tokio::join!(finish_capped(stdout_read), finish_capped(stderr_read));
    let stdout = stdout.into_stdout(code)?;
    // `ManagedChild::wait` returns a bare exit code, but Unix
    // `ExitStatus::from_raw` expects a *wait status* — the raw waitpid
    // word in which a normal exit encodes `code << 8`. Passing the code
    // itself made every nonzero-exit hook report `code() == None`,
    // which the outcome matcher treated like a clean exit — a deny
    // (exit 2) would have been silently honored as Proceed. A negative
    // code means the child died on a signal and no exit evidence exists.
    #[cfg(windows)]
    let status = std::process::ExitStatus::from_raw(code as u32);
    #[cfg(unix)]
    let status = {
        if code < 0 {
            return Err("hook terminated by signal (no exit status)".to_string());
        }
        std::process::ExitStatus::from_raw((code & 0xff) << 8)
    };
    Ok(std::process::Output {
        status,
        stdout,
        stderr: stderr.bytes,
    })
}

#[async_trait::async_trait]
impl rightkit_hooks::agent_hooks::ProcessLaunchAdapter for DaemonHookProcessLauncher {
    async fn run(
        &self,
        command: String,
        envs: Vec<(&'static str, String)>,
        context: rightkit_sandbox::execution::ProcessLaunchContext,
    ) -> Result<std::process::Output, String> {
        let launcher = rightkit_agent_server_config::governed_child_process_launcher()
            .map_err(|error| format!("hook process admission denied: {error}"))?;
        run_hook_process(
            launcher.as_ref(),
            hook_launch_spec(command, envs, context),
            None,
        )
        .await
    }

    fn accepts_stdin(&self) -> bool {
        true
    }

    async fn run_with_stdin(
        &self,
        command: String,
        envs: Vec<(&'static str, String)>,
        context: rightkit_sandbox::execution::ProcessLaunchContext,
        stdin: Vec<u8>,
    ) -> Result<std::process::Output, String> {
        // The daemon's own Stop gate stands in the hook chain; it is not a program to start.
        if crate::harness_options::run_tests() && command == crate::completion_tests::STOP_GATE {
            return Ok(crate::completion_tests::answer_stop(&stdin).await);
        }
        let launcher = rightkit_agent_server_config::governed_child_process_launcher()
            .map_err(|error| format!("hook process admission denied: {error}"))?;
        run_hook_process(
            launcher.as_ref(),
            hook_launch_spec(command, envs, context),
            Some(stdin),
        )
        .await
    }
}

pub(in super::super) struct DaemonCompactionRouteResolver {
    pub(in super::super) state: DaemonState,
    pub(in super::super) selection: crate::inference_runtime::InferenceSelection,
    pub(in super::super) scheduler: crate::inference_runtime::InferenceScheduler,
    pub(in super::super) tools: std::sync::Arc<rightkit_agent_coding_tools::ToolRegistry>,
    pub(in super::super) active_requests: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// Admit one idle automatic retry after its wake has been observed.
///
/// Keeping reserve, refresh, eligibility, send, & pending reset together is
/// important: a full queue must suspend only at `reserve`, while each wake is
/// consumed once the queue has capacity.
pub(in super::super) fn process_idle_compaction_retry<Prepare>(
    permit: Result<
        tokio::sync::mpsc::Permit<'_, rightkit_agent_engine_core::CompactionCommandV1>,
        tokio::sync::mpsc::error::SendError<()>,
    >,
    wake_pending: &mut bool,
    mut prepare: Prepare,
) -> Result<bool, tokio::sync::mpsc::error::SendError<()>>
where
    Prepare: FnMut() -> bool,
{
    if !*wake_pending {
        return Ok(false);
    }
    let permit = permit?;
    let admitted = prepare();
    if admitted {
        permit.send(rightkit_agent_engine_core::CompactionCommandV1 {
            id: rightkit_agent_engine_core::compactor::next_compaction_command_id(),
            kind: rightkit_agent_engine_core::CompactionCommandKindV1::AutomaticRetry,
            instructions: None,
            response: None,
        });
    }
    *wake_pending = false;
    Ok(admitted)
}

#[async_trait::async_trait]
impl rightkit_agent_engine_core::CompactionModelRouteResolver for DaemonCompactionRouteResolver {
    async fn resolve(
        &self,
        slug: &str,
    ) -> Result<std::sync::Arc<dyn rightkit_agent_engine_core::llm::LlmClient>, String> {
        let mut selection = self.selection.clone();
        selection.model_id = slug.to_string();

        let route = crate::inference_runtime::ensure_inference_selection_qualified(
            self.state.storage.as_ref(),
            &selection,
        )
        .await
        .map_err(|error| error.to_string())?;
        let (_updates_tx, updates_rx) = tokio::sync::mpsc::channel(1);
        let request_authority = std::sync::Arc::new(
            crate::provider_client::HostRequestAuthority::new(self.state.clone()),
        );
        let client = match route.selection.authority {
            crate::inference_runtime::InferenceAuthority::Direct => {
                crate::provider_client::ProviderLlmClient::new_direct(
                    route,
                    self.scheduler.clone(),
                    self.tools.clone(),
                    updates_rx,
                    self.active_requests.clone(),
                )
                .map(|client| client.with_host_request_authority(request_authority.clone()))
            }
        }
        .map_err(|error| error.to_string())?;
        Ok(std::sync::Arc::new(client))
    }
}

pub(in super::super) fn native_provider_fallback_route(
    provider_id: &str,
    model_id: &str,
    effort: Option<String>,
    thinking_budget_tokens: Option<u32>,
    disable_thinking: bool,
    fallback_models: Vec<String>,
) -> crate::provider_client::ProviderRoute {
    let (base_url, api_key) = rightkit_agent_server_config::provider_base_url(provider_id)
        .map(|base_url| {
            (
                base_url.to_string(),
                rightkit_llm::agent_providers::load_api_key(provider_id).unwrap_or_default(),
            )
        })
        .unwrap_or_default();
    // OAuth/API-key material is resolved asynchronously by provider_client at
    // request construction; keep catalog route usable even before login.
    let mut route = crate::provider_client::ProviderRoute {
        api_key,
        model_id: rightkit_llm::agent_providers::provider_model_id(provider_id, model_id),
        base_url,
        effort: None,
        thinking_budget_tokens: None,
        disable_thinking: false,
        fallback_models: Vec::new(),
        approved_private: false,
        api_key_required: false,
        compat: Default::default(),
    };
    route.effort = effort;
    route.thinking_budget_tokens = thinking_budget_tokens;
    route.disable_thinking = disable_thinking;
    route.fallback_models = fallback_models;
    route.approved_private = false;
    route
}

impl DaemonState {
    /// The skill folders a session in `workspace_root` scans: the daemon's installed folders plus,
    /// in a `trusted` workspace, the staged copy of its activated project skills (mcp R13).
    pub(crate) fn session_skill_dirs(
        &self,
        workspace_root: &str,
        trust: rightkit_agent_policy::WorkspaceTrust,
    ) -> Vec<std::path::PathBuf> {
        let mut dirs = self.skill_dirs.clone();
        if let Some(staged) = crate::api_skills::stage_activated_project_skills(
            std::path::Path::new(workspace_root),
            trust == rightkit_agent_policy::WorkspaceTrust::Trusted,
        ) {
            dirs.push(staged);
        }
        dirs
    }

    /// The trust a session in `workspace_root` is created with (CG-A06): the project is bound
    /// first, and an unresolvable or outside root fails closed to `Untrusted`. The nearest
    /// recorded ancestor decides (tools rule 60). Session create and rule 62's Bypass refusal
    /// share this one answer.
    pub(crate) fn session_workspace_trust(
        &self,
        workspace_root: &str,
    ) -> rightkit_agent_policy::WorkspaceTrust {
        let project_binding = crate::project_binding::ProjectBinding::bind(workspace_root);
        match project_binding.evaluate(workspace_root) {
            crate::project_binding::NavigationOutcome::Inside => {
                self.workspace_trust_for(project_binding.raw_root())
            }
            crate::project_binding::NavigationOutcome::Outside
            | crate::project_binding::NavigationOutcome::Unresolvable => {
                rightkit_agent_policy::WorkspaceTrust::Untrusted
            }
        }
    }
}
