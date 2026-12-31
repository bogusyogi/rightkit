use super::*;
#[path = "engine_tool_dispatch_concurrent.rs"]
pub(in crate::engine) mod concurrent;
#[path = "engine_tool_dispatch_single.rs"]
mod single;
#[path = "engine_tool_dispatch_approval.rs"]
mod single_approval;
#[path = "engine_tool_dispatch_execute.rs"]
mod single_execute;
#[path = "engine_tool_dispatch_result.rs"]
mod single_result;

/// Run the `PostToolUse` hooks (and `PostToolUseFailure` after a failed call) on a finished call
/// and wait for them, as Claude Code does. A `"rewrite": true` hook may change the result before
/// it is stored; the returned report carries the other hooks' feedback for the model. Stopping the
/// turn stops the hooks and keeps the result as the tool produced it, and after a stop none starts;
/// the flag beside the report says a stop kept a configured hook from running to its end.
async fn run_post_tool_hooks(
    bus: &Option<rightkit_hooks::agent_hooks::HookBus>,
    interrupt: Option<tokio::sync::watch::Receiver<bool>>,
    session_id: &str,
    call: &ToolCall,
    result: &mut rightkit_agent_coding_tools::ToolResult,
) -> (rightkit_hooks::agent_hooks::PostToolUseReport, bool) {
    let Some(bus) = bus else {
        return Default::default();
    };
    let tool_input = serde_json::from_str(&call.arguments_json).unwrap_or(serde_json::Value::Null);
    let tool = crate::tool_policy::hook_tool_name(call);
    let hooks = bus.run_post_tool_use(rightkit_hooks::agent_hooks::PostToolUseCall {
        session_id,
        tool: &tool,
        tool_use_id: &call.id,
        tool_input: &tool_input,
        content: &result.content,
        is_error: result.is_error,
    });
    let stopped = async {
        match interrupt {
            Some(rx) => super::engine_loop::wait_for_interrupt_signal(rx).await,
            None => std::future::pending().await,
        }
    };
    // Read the stop first: a hook is a process, and a stopped turn starts none.
    let mut report = tokio::select! {
        biased;
        () = stopped => {
            let skipped = hooks_configured(bus, "PostToolUse", Some(&tool))
                || (result.is_error && hooks_configured(bus, "PostToolUseFailure", Some(&tool)));
            return (Default::default(), skipped);
        }
        report = hooks => report,
    };
    if let Some(text) = report.content.take() {
        result.content = text;
    }
    (report, false)
}

/// True when a hook of `event` would run for `target`; an invalid configuration counts as one.
pub(in crate::engine) fn hooks_configured(
    bus: &rightkit_hooks::agent_hooks::HookBus,
    event: &str,
    target: Option<&str>,
) -> bool {
    bus.specs_for(event)
        .map_or(true, |specs| specs.iter().any(|spec| spec.matches(target)))
}

/// Publish `PostToolUse` to the bus's subscribers, which run hooks of their own. A stopped turn
/// publishes nothing; true when that kept the event from a subscriber.
fn publish_post_tool_use(
    bus: &Option<rightkit_hooks::agent_hooks::HookBus>,
    interrupt: &Option<tokio::sync::watch::Receiver<bool>>,
    session_id: &str,
    tool: &str,
    is_error: bool,
) -> bool {
    let Some(bus) = bus else {
        return false;
    };
    if interrupt.as_ref().is_some_and(|rx| *rx.borrow()) {
        return bus.subscriber_count() > 0;
    }
    bus.publish(rightkit_hooks::agent_hooks::HookEvent::PostToolUse {
        session_id: session_id.into(),
        tool: tool.into(),
        is_error,
    });
    false
}

impl SessionEngine {
    /// Keep a finished call's hook feedback for the model's next request and store its hook errors.
    fn settle_post_tool_hooks(
        &mut self,
        sid: &str,
        call: &ToolCall,
        (report, skipped): (rightkit_hooks::agent_hooks::PostToolUseReport, bool),
    ) {
        if skipped {
            self.stopped_hooks.insert("PostToolUse");
        }
        for text in report.feedback {
            self.pending_hook_notes
                .push((format!("PostToolUse {}", call.name), text));
        }
        for (event, error) in &report.errors {
            self.emit_hook_error(sid, event, Some(&call.id), error);
        }
    }
}

/// Default cap on how many tool calls `dispatch_concurrent_batch` is allowed
/// to run in flight at once for a single chunk (Lane 5 / P1-8 §8-1, mirroring
/// claude-code's `toolOrchestration.ts` bound). Overridable via
/// `<PREFIX>_MAX_CONCURRENT_TOOL_CALLS` (the host's environment prefix, `RIGHTKIT` unless the
/// host names itself) for operators who need a tighter or
/// looser ceiling than the default — same pattern as
/// `compactor_breaker::new_from_env_or_default`.
pub(super) const DEFAULT_MAX_CONCURRENT_TOOL_CALLS: usize = 10;
/// The environment-variable suffix of the bound, under the host's prefix.
const MAX_CONCURRENT_TOOL_CALLS_ENV_SUFFIX: &str = "MAX_CONCURRENT_TOOL_CALLS";

#[cfg(feature = "host")]
type ProcessLaunchAuthority = (
    std::sync::Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter>,
    rightkit_sandbox::execution::ProcessLaunchContext,
);

#[cfg(feature = "host")]
fn required_process_launch_authority(
    tools: &rightkit_agent_coding_tools::ToolRegistry,
    tool_name: &str,
    args: &serde_json::Value,
    workspace_root: &std::path::Path,
) -> Result<Option<ProcessLaunchAuthority>, Box<rightkit_agent_coding_tools::ToolResult>> {
    let Some(tool) = tools.get(tool_name) else {
        return Ok(None);
    };
    let Some(kind) = tool.process_resource_kind_for(args) else {
        return Ok(None);
    };
    let governor =
        rightkit_agent_coding_tools::process_resource_authority::require_process_resource_governor(
        )
        .map_err(|error| {
            Box::new(rightkit_agent_coding_tools::ToolResult::error(
                error.to_string(),
            ))
        })?;
    if !governor.capability_available(kind) {
        return Err(Box::new(rightkit_agent_coding_tools::ToolResult::error(
            format!(
                "{}: tool '{}' requires unavailable resource {kind:?}",
                rightkit_sandbox::execution::EffectExecutionError::ResourceLimitsMissing,
                tool_name
            ),
        )));
    }
    let launch_context = rightkit_sandbox::execution::ProcessLaunchContext {
        workspace_root: workspace_root.display().to_string(),
        sandbox_profile: None,
        sandbox_required: false,
        network_required: false,
    };
    let adapter: std::sync::Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter> =
        std::sync::Arc::new(
            rightkit_agent_coding_tools::process_resource_authority::GovernedProcessLaunchAdapter::new(
                rightkit_agent_coding_tools::shell::NativeCommandSandboxAdapter,
                governor,
                kind,
                matches!(
                    kind,
                    rightkit_agent_coding_tools::process_resource_authority::ResourceKind::ChildProcess
                ),
            ),
        );
    Ok(Some((adapter, launch_context)))
}

/// Resolve the concurrent-tool-call bound: `<PREFIX>_MAX_CONCURRENT_TOOL_CALLS`
/// when set to a parseable value greater than zero, else
/// `DEFAULT_MAX_CONCURRENT_TOOL_CALLS`. A batch larger than this bound must be
/// chunked by the caller — `dispatch_concurrent_batch` itself runs whatever
/// slice it is given with no internal limit, so the bound is enforced at the
/// partition/call site (`engine_loop_dispatch.rs`), not inside the executor.
pub(super) fn max_concurrent_tool_calls() -> usize {
    std::env::var(rightkit_agent_config::env_name(
        MAX_CONCURRENT_TOOL_CALLS_ENV_SUFFIX,
    ))
    .ok()
    .and_then(|s| s.trim().parse::<usize>().ok())
    .filter(|v| *v > 0)
    .unwrap_or(DEFAULT_MAX_CONCURRENT_TOOL_CALLS)
}

// Interactive terminals are operator-owned sessions (`api_execution`
// spawns them with no cancel receiver); turn cancellation must never
// reach them regardless of when they were created.
#[cfg(feature = "host")]
const INTERACTIVE_TERMINAL_PROCESS_KIND: &str = "terminalSession";

/// Per-session baselines of background-shell ids that predate the current
/// turn, used by `propagate_cancel_to_background_shells` to keep earlier-turn
/// work (and operator terminals) out of turn-cancellation scope. Keyed by
/// session id; the stored run id is the engine's `active_run_id` at baseline
/// time, so a new turn resets the baseline to the then-current store contents.
type ProtectedShellBaseline = (String, std::collections::BTreeSet<String>);
type ProtectedShellBaselines = std::sync::Mutex<HashMap<String, ProtectedShellBaseline>>;
static PROTECTED_SHELL_BASELINES: std::sync::LazyLock<ProtectedShellBaselines> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// Completion ids already delivered into a session's async inbox. Several
/// tool calls can be active while one background shell exits; delivery must
/// stay exactly once even when their lifecycle watchers overlap.
static BACKGROUND_INBOX_DELIVERIES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<(String, String)>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));

/// The id the session-lifetime background-shell cancel watcher runs under, in place of a tool
/// call id.
pub(super) const SESSION_INTERRUPT_WATCHER_ID: &str = "session-interrupt";

/// Byte limit under which a tool result stays fully inline in the
/// transcript; at or under this limit `store_tool_output` records the
/// content verbatim with an inline envelope, over it the result is
/// externalized immediately to preview + retrievable reference. Only the
/// exempt class bypasses size decay (CR-28/CQ-07).
pub(super) const TOOL_OUTPUT_PREVIEW_LIMIT: usize = 4000;

/// Inline limit for results the model asked for in order to read them whole: file reads, searches,
/// listings and a sub-agent's report. At 4000 bytes (about 1,000 tokens) most source files were
/// externalized, so the model re-read them in slices, one paid request each. A result that is
/// read once inline costs one cached prefix; every refetch costs a full request. Used only when
/// the host asks for it (`host_options::wide_read_tool_inline_limit`).
pub(super) const READ_TOOL_OUTPUT_PREVIEW_LIMIT: usize = 32 * 1024;

/// The inline limit for one non-exempt tool's result.
pub(super) fn tool_output_preview_limit(tool_name: &str) -> usize {
    // Trial setting, see `output_diagnostics::trial_room` in the coding tools: the shell tool has
    // already cut its result to this size, so it stays inline whole.
    if tool_name == "shell" {
        // The shell tool shortens its own output at its ceiling (50,000 bytes, or
        // `CODERIGHT_SHELL_OUTPUT_ROOM`); the inline limit here must not cut it again.
        static ROOM_SET: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
        let trial = *ROOM_SET.get_or_init(|| {
            let bytes = std::env::var("CODERIGHT_SHELL_OUTPUT_ROOM")
                .ok()
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(50_000);
            Some(if bytes == 0 {
                usize::MAX / 4
            } else {
                bytes.saturating_add(2048)
            })
        });
        if let Some(limit) = trial {
            return limit.max(READ_TOOL_OUTPUT_PREVIEW_LIMIT);
        }
    }
    match tool_name {
        // A shell result was shortened by the tool itself, by what its command prints.
        "read_file" | "search" | "list_files" | "shell" | "spawn_subagent"
        | "wait_for_subagents"
            if crate::host_options::wide_read_tool_inline_limit() =>
        {
            READ_TOOL_OUTPUT_PREVIEW_LIMIT
        }
        _ => TOOL_OUTPUT_PREVIEW_LIMIT,
    }
}

/// Exempt-class (control-flow) results stay verbatim inline only up to this
/// many bytes. Beyond it they spill to the tool-result store like any other
/// large result, so an unbounded exempt payload cannot defeat compaction.
pub(super) const EXEMPT_TOOL_OUTPUT_INLINE_CAP: usize = 64 * 1024;

/// Per-session baselines of the run id whose tool results were last recorded,
/// used by `externalize_prior_turn_inline_outputs`: transcripts replayed from
/// sessions recorded under the pre-CQ-07 policy can still carry oversized
/// `tool_output_inline` envelopes, and the first result record of a new run
/// decays them through the regular store. Under the current policy no new
/// oversized inline envelope is ever written, so for fresh transcripts the
/// pass is a no-op — it exists to keep the decay invariant across the
/// upgrade seam. Keyed by session id; the stored value is the engine's
/// `active_run_id` at the last result record.
/// Same shape and lifetime trade-off as `PROTECTED_SHELL_BASELINES`: the
/// small per-session entry persists for the daemon's lifetime.
static EXTERNALIZATION_TURN_BASELINES: std::sync::LazyLock<
    std::sync::Mutex<HashMap<String, String>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// Free session-keyed dispatch bookkeeping when a session retires. In
/// particular, completed-shell de-duplication must not retain dead session
/// ids after its inbox producer has been invalidated.
pub(super) fn retire_session_async_state(session_id: &str) {
    single_execute::forget_repeats(session_id);
    PROTECTED_SHELL_BASELINES.lock().unwrap().remove(session_id);
    BACKGROUND_INBOX_DELIVERIES
        .lock()
        .unwrap()
        .retain(|(stored_session_id, _)| stored_session_id != session_id);
    EXTERNALIZATION_TURN_BASELINES
        .lock()
        .unwrap()
        .remove(session_id);
}

impl SessionEngine {
    /// Execute a batch of independent tool calls concurrently, then record all
    /// results in order. Callers must pre-gate the batch to calls that are safe
    /// to run in parallel — read-only calls, or auto-allowed WriteFile edits to
    /// pairwise-disjoint paths (see `parallel_write_prefix`) — and must chunk
    /// any batch larger than `max_concurrent_tool_calls()` via
    /// `dispatch_concurrent_batch_bounded` so no more than the configured
    /// ceiling of calls is ever in flight at once.
    pub(super) fn enforce_worker_tool_limit(&mut self, response: &mut crate::llm::LlmResponse) {
        if self.max_worker_tool_calls == 0 || response.tool_calls.is_empty() {
            return;
        }

        let mut seen_worker_calls = 0usize;
        let mut dropped: Vec<ToolCall> = Vec::new();
        response.tool_calls.retain(|call| {
            if !is_worker_spawning_tool_call(call) {
                return true;
            }
            seen_worker_calls += 1;
            if seen_worker_calls <= self.max_worker_tool_calls {
                true
            } else {
                dropped.push(call.clone());
                false
            }
        });

        if dropped.is_empty() {
            return;
        }

        let dropped_names = dropped
            .iter()
            .map(|call| call.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let warning = format!(
            "[Subagent limit: accepted at most {} worker-spawning tool call{} this turn; truncated {} over-limit call{}: {}.]",
            self.max_worker_tool_calls,
            if self.max_worker_tool_calls == 1 { "" } else { "s" },
            dropped.len(),
            if dropped.len() == 1 { "" } else { "s" },
            dropped_names
        );
        if response.text.trim().is_empty() {
            response.text = warning.clone();
        } else {
            response.text.push_str("\n\n");
            response.text.push_str(&warning);
        }

        let accepted_count = seen_worker_calls.saturating_sub(dropped.len());
        let mut fields = HashMap::new();
        fields.insert("limit".to_string(), self.max_worker_tool_calls.to_string());
        fields.insert(
            "totalWorkerCalls".to_string(),
            seen_worker_calls.to_string(),
        );
        fields.insert("acceptedCount".to_string(), accepted_count.to_string());
        fields.insert("droppedCount".to_string(), dropped.len().to_string());
        fields.insert(
            "droppedToolCallIds".to_string(),
            dropped
                .iter()
                .map(|call| call.id.as_str())
                .collect::<Vec<_>>()
                .join(","),
        );
        fields.insert("droppedTools".to_string(), dropped_names);
        self.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
            session_id: self.session_id.clone(),
            seq,
            created_at: now_iso(),
            observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                id: format!("worker-limit-{seq}"),
                kind: "worker_tool_limit".into(),
                subject: self.session_id.clone(),
                summary: warning,
                fields,
                created_at: now_iso(),
            },
        });
    }

    /// Ask the tool for a non-mutating preview of the change it would make, to
    /// show in the approval card. Best-effort: any failure yields no preview.
    pub(super) async fn tool_preview(&self, call: &ToolCall) -> Option<String> {
        let tool = self.tools.get(&call.name)?;
        let args: serde_json::Value = serde_json::from_str(&call.arguments_json).ok()?;
        let ctx = ToolContext::new(
            &self.session_id,
            &self.workspace_root,
            self.permission_mode,
            self.workspace_trust,
        )
        .with_content_provenance(self.content_provenance.clone())
        .with_file_service(self.file_service.clone())
        .with_mcp_channel(self.mcp_channel.clone())
        .with_tool_result_dir(self.tool_result_dir.clone())
        .with_skill_dirs(self.skill_dirs.clone())
        .with_path_deny(self.deny_globs.clone());
        tool.preview(&args, &ctx).await
    }

    /// True when any of the last few tool results carried untrusted/remote
    /// content — a signal passed to the guardian reviewer, not a verdict.
    /// Looked back over a small fixed window so the check stays cheap.
    const GUARDIAN_UNTRUSTED_LOOKBACK: usize = 8;

    pub(super) fn recent_untrusted_context(&self) -> bool {
        self.transcript
            .messages()
            .iter()
            .rev()
            .take(Self::GUARDIAN_UNTRUSTED_LOOKBACK)
            .any(|m| match m {
                rightkit_agent_engine_protocol::TranscriptMessage::Tool {
                    trust: Some(t), ..
                } => t.wraps_untrusted_content(),
                _ => false,
            })
    }

    /// [`tool_source_provenance`], except that a plugin's answer is foreign by where the tool comes from: a plugin chooses
    /// its tools' names. It counts as content of an MCP server does, which is foreign code's output as well.
    pub(super) fn result_provenance(
        &self,
        source: &str,
    ) -> rightkit_agent_policy::ContentProvenance {
        let name = source.strip_prefix("tool:").unwrap_or(source);
        let foreign = self
            .tools
            .get(name)
            .is_some_and(|tool| tool.returns_foreign_content());
        foreign_or_named_provenance(source, foreign)
    }

    /// [`Self::result_provenance`] for an answer from an earlier process: a tool this session does not have may have been a
    /// plugin's that is no longer installed, so its answer is foreign too.
    pub(super) fn restored_result_provenance(
        &self,
        source: &str,
    ) -> rightkit_agent_policy::ContentProvenance {
        let name = source.strip_prefix("tool:").unwrap_or(source);
        if self.tools.get(name).is_none() {
            let named = tool_source_provenance(source);
            let own = named.origin == rightkit_agent_policy::ContentOrigin::ToolDerived;
            return foreign_or_named_provenance(source, own);
        }
        self.result_provenance(source)
    }

    pub(super) fn observe_tool_result_provenance(&mut self, tool_name: &str) {
        if !tool_result_carries_content(tool_name) {
            return;
        }
        let mut provenance = self.result_provenance(tool_name);
        // In a workspace trusted for this run only, what a tool reads from its files is not the
        // user's word (`ContentOrigin::UntrustedWorkspace`).
        if self.run_scoped_workspace_trust
            && provenance.origin == rightkit_agent_policy::ContentOrigin::ToolDerived
            && tool_reads_workspace_content(tool_name)
        {
            provenance = rightkit_agent_policy::ContentProvenance::new(
                rightkit_agent_policy::ContentOrigin::UntrustedWorkspace,
                provenance.source,
            );
        }
        self.content_provenance.absorb(provenance);
    }

    /// Approval review for one mutating tool call (FM-031), run before the
    /// normal permission/approval gate. Every outcome emits a durable
    /// `ToolApprovalReviewed` verdict carrying the call's correlation id:
    /// - `unavailable`: no reviewer is configured. Nothing is auto-approved;
    ///   the normal approval gate still asks the operator (fail-closed default).
    /// - `allow`: the reviewer echoed this exact request identity. A review
    ///   never grants authority; the normal approval gate still applies.
    /// - `block`: the reviewer blocked, errored, or answered with an
    ///   uncorrelated or mismatched verdict. The call is denied.
    ///
    /// Read-only calls never reach this (callers gate on `!tool.is_read_only()`
    /// before calling). Returns `Some(reason)` only when the call must be denied.
    pub(super) async fn guardian_review(&self, call: &ToolCall) -> Option<String> {
        let correlation =
            rightkit_agent_policy::denial_tracking::correlation_token(&self.session_id, &call.id);
        let Some(guardian) = self.guardian.as_ref() else {
            self.emit_tool_approval_reviewed(
                call,
                &correlation,
                "unavailable",
                "no approval reviewer configured; human approval required",
                false,
            );
            return None;
        };
        if self.active_run_id.trim().is_empty() {
            let reason = "guardian review unavailable: active run identity is missing".to_string();
            self.emit_tool_approval_reviewed(call, &correlation, "block", &reason, true);
            return Some(reason);
        }
        let request = GuardianRequest::from_call_with_run(
            &self.session_id,
            &self.active_run_id,
            call,
            self.recent_untrusted_context(),
        );
        let mut lifecycle = GuardianReviewLifecycle::begin(&request);
        lifecycle.reviewing();
        let (verdict, reason) = match guardian.review(&request).await {
            Ok(verdict) if request.allows(&verdict) => {
                lifecycle.allowed();
                (
                    "allow",
                    "reviewer allowed; normal approval still applies".to_string(),
                )
            }
            Ok(GuardianVerdict::Allow) => {
                lifecycle.failed();
                (
                    "block",
                    "guardian reviewer returned uncorrelated allow; denying fail-closed"
                        .to_string(),
                )
            }
            Ok(GuardianVerdict::AllowFor { .. }) => {
                lifecycle.failed();
                (
                    "block",
                    "guardian reviewer returned mismatched request identity; denying fail-closed"
                        .to_string(),
                )
            }
            Ok(GuardianVerdict::Block(reason)) => {
                lifecycle.blocked();
                ("block", reason)
            }
            Err(err) => {
                lifecycle.failed();
                tracing::warn!(
                    session_id = %self.session_id,
                    tool_call_id = %call.id,
                    tool = %call.name,
                    error = %err,
                    "guardian reviewer failed; failing closed"
                );
                ("block", format!("guardian reviewer failed: {err}"))
            }
        };
        self.emit_tool_approval_reviewed(call, &correlation, verdict, &reason, true);
        (verdict == "block").then_some(reason)
    }

    /// Emit the durable approval-review verdict for one tool call.
    fn emit_tool_approval_reviewed(
        &self,
        call: &ToolCall,
        correlation: &str,
        verdict: &str,
        reason: &str,
        reviewer_configured: bool,
    ) {
        let session_id = self.session_id.clone();
        let tool_call_id = call.id.clone();
        let tool_name = call.name.clone();
        let correlation_id = correlation.to_string();
        let verdict = verdict.to_string();
        let reason = reason.to_string();
        self.emit(|seq| ProtocolEvent::ToolApprovalReviewed {
            session_id,
            seq,
            created_at: now_iso(),
            tool_call_id,
            tool_name,
            correlation_id,
            verdict,
            reason,
            reviewer_configured,
        });
    }

    fn mcp_call_target_is_read_only(&self, call: &ToolCall) -> bool {
        // The concurrent path skips the approval reviewer, so a server's own hint never
        // takes a call past a configured one.
        if call.name != "mcp_call" || self.guardian.is_some() {
            return false;
        }
        let Some(manager) = self.mcp.as_ref() else {
            return false;
        };
        serde_json::from_str::<serde_json::Value>(&call.arguments_json)
            .ok()
            .and_then(|args| args.get("name").and_then(|v| v.as_str()).map(str::to_owned))
            .is_some_and(|name| manager.is_listed_read_only(&name))
    }

    /// A new child whose role can only read, started in the parent's folder.
    fn starts_a_reader(&self, call: &ToolCall) -> bool {
        if call.name != "spawn_subagent" || self.guardian.is_some() {
            return false;
        }
        let Ok(serde_json::Value::Object(args)) = serde_json::from_str(&call.arguments_json) else {
            return false;
        };
        let elsewhere = ["worktree", "runtime", "continuity", "visible"]
            .iter()
            .any(|key| {
                args.get(*key)
                    .is_some_and(|value| *value != serde_json::Value::Null && *value != false)
            });
        let role = args.get("role").and_then(|role| role.as_str());
        !elsewhere
            && role
                .zip(self.spawner.as_ref())
                .is_some_and(|(role, spawner)| spawner.only_reads(role, &self.session_id))
    }

    pub(super) fn can_dispatch_readonly_fast(&self, call: &&ToolCall) -> bool {
        let pre_tool_middleware = self
            .enabled_runtime_middleware(MiddlewarePhase::PreToolCall)
            .into_iter()
            .filter(|definition| {
                definition.source
                    == rightkit_agent_engine_runtime_middleware::MiddlewareSource::LocalPlugin
            })
            .collect::<Vec<_>>();
        let assurance_ok = self
            .assurance_broker
            .as_ref()
            .and_then(|broker| broker.lock().ok())
            .map(|broker| {
                broker
                    .safety_gate(&self.assurance_scope_for_call(call))
                    .allowed
            })
            .unwrap_or(true);
        (self
            .tools
            .get(&call.name)
            .map(|t| t.is_read_only())
            .unwrap_or(false)
            // With the host option `mcp_read_only_hint_concurrent`, an `mcp_call` whose target the
            // last listing showed as readOnlyHint=true runs beside other reads; a tool not listed
            // yet stays serial.
            || (crate::host_options::mcp_read_only_hint_concurrent()
                && self.mcp_call_target_is_read_only(call))
            || self.starts_a_reader(call))
            && call.name != "exec"
            // Every real session carries a hook bus, so "has a bus" kept every call serial
            // (three reads in one response still ran one at a time). Only a configured
            // PreToolUse hook needs the serial authority; PostToolUse is published the same
            // way on both paths.
            && !self
                .hook_bus
                .as_ref()
                .is_some_and(|bus| bus.has_pre_tool_use_hooks())
            // A repeated call is an Ask, so it never takes the no-approval fast path.
            && !self.repeated_call_ids.contains(&call.id)
            && self.permission_verdict_for(call).decision == PermissionDecision::Allow
            && !pre_tool_middleware_matches_call(&pre_tool_middleware, call)
            && assurance_ok
    }

    /// Protect every background shell that exists now from a later turn stop: at the start of
    /// a turn and at the end of an unstopped one, also when the turn calls no tool.
    #[cfg(feature = "host")]
    pub(super) fn protect_running_background_shells(&self) {
        let ids = self
            .background_shells
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        PROTECTED_SHELL_BASELINES.lock().unwrap().insert(
            self.session_id.clone(),
            (self.active_run_id().to_string(), ids),
        );
    }

    #[cfg(not(feature = "host"))]
    pub(super) fn protect_running_background_shells(&self) {}

    /// Wire cancellation through to background shell work spawned under this
    /// session (CR-15).
    ///
    /// Registration happens once per dispatched tool call, before the tool
    /// runs; the caller in `engine_tool_dispatch_execute` hands us the call's
    /// own cancel receiver. Three mechanisms cooperate:
    ///
    /// 1. **Turn baseline.** Every background-shell id already in this
    ///    session's store when a turn starts is recorded as protected
    ///    (`PROTECTED_SHELL_BASELINES`, keyed by session id; see
    ///    `protect_running_background_shells`). A run opened by a tool call
    ///    outside a turn records it at that registration.
    ///    Shells started by *earlier* turns — an intentional cross-turn dev
    ///    server, an operator terminal — are never cancelled by turn
    ///    teardown; only work started during the current turn is.
    /// 2. **Parked watcher.** Each registration spawns a one-shot task that
    ///    waits for either the call's own cancel token to flip `true` (a
    ///    targeted `/tool-invocations/:id/cancel`) or the session interrupt
    ///    to fire (an operator stop of the turn). On trigger it terminates
    ///    every unprotected running shell in the session's store.
    /// 3. **Group termination.** Killing goes through `BgShell::kill()`, so
    ///    the spawn supervisor terminates the owned tree (RightKit `OwnedCommand`): SIGTERM
    ///    to the whole process group (setsid-owned on Unix, Job Object on
    ///    Windows), a bounded grace wait, then SIGKILL. Never matched or
    ///    searched by name. `kill()` takes its oneshot sender, so repeated
    ///    triggers are no-ops, and the send returns without waiting for the
    ///    target to honor the signal — escalation is bounded inside the
    ///    supervisor, never on the cancel path.
    ///
    /// Known trade-offs, stated plainly: one parked task per dispatched call
    /// lives until it fires or the session's channels close, and the small
    /// per-session baseline entry persists for the daemon's lifetime. The
    /// cancellation unit is the TURN, not the individual call: a targeted
    /// `/tool-invocations/:id/cancel` therefore terminates all current-turn
    /// background shells, not only that call's own spawns. The watcher cannot
    /// emit through `&mut self`, so it publishes its terminal disposition
    /// directly onto the conduit as an orchestration observation.
    /// No shells can exist on a host that cannot spawn processes, so
    /// cancellation has nothing to reach. Keeping the signature lets the two
    /// call sites stay free of `#[cfg]`.
    #[cfg(not(feature = "host"))]
    pub(super) fn propagate_cancel_to_background_shells(
        &self,
        tool_call_id: &str,
        cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) {
        tracing::trace!(
            tool_call_id,
            cancelled = *cancel_rx.borrow(),
            "no background shells exist in this runtime profile; nothing to cancel"
        );
    }

    #[cfg(feature = "host")]
    pub(super) fn propagate_cancel_to_background_shells(
        &self,
        tool_call_id: &str,
        mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    ) {
        // Reactor-safe: this is reached from synchronous construction paths
        // too (the mobile runtime installs its session-lifetime interrupt
        // watcher while building the engine on a plain thread), and a bare
        // `tokio::spawn` with no reactor panics -- inside the FFI's
        // `extern "C"` frame that panic cannot unwind and aborts the whole
        // process. Without a reactor no background shell can have been
        // spawned and none can be, so skipping the watchers loses nothing.
        if tokio::runtime::Handle::try_current().is_err() {
            tracing::debug!(
                tool_call_id,
                "no async runtime in context; skipping background-shell cancel watchers"
            );
            return;
        }
        let pre_call_ids: std::collections::BTreeSet<String> = self
            .background_shells
            .lock()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let inbox_baseline = pre_call_ids.clone();
        {
            let mut baselines = PROTECTED_SHELL_BASELINES.lock().unwrap();
            let run_id = self.active_run_id().to_string();
            let same_run = baselines
                .get(&self.session_id)
                .is_some_and(|(stored_run, _)| stored_run == &run_id);
            // Same turn: keep the turn-start baseline so shells spawned by
            // earlier calls of THIS turn stay cancellable. A new turn (or
            // first observed call) protects everything already in the store.
            if !same_run {
                baselines.insert(self.session_id.clone(), (run_id, pre_call_ids));
            }
        }

        let session_id = self.session_id.clone();
        let call_id = tool_call_id.to_string();
        let store = self.background_shells.clone();
        // Weak: the session watcher waits for the interrupt sender to go, and the host's own
        // watcher that holds that sender waits for the conduit to go. A strong handle here would
        // keep both, and the session's event history, for the life of the process.
        let conduit = Arc::downgrade(&self.conduit);
        let interrupt_rx = self.interrupt_rx.clone();

        // A shell launched during this call belongs to this session, but its
        // terminal state occurs outside the streaming loop. Wait for a newly
        // inserted process row, then emit its one terminal payload into the
        // session inbox. Calls that do not launch a shell leave after a short
        // discovery window; calls that do remain until that shell is terminal.
        let inbox_session_id = self.session_id.clone();
        let inbox_store = self.background_shells.clone();
        let inbox_producer = self.async_inbox_producer.clone();
        let inbox_conduit = Arc::downgrade(&self.conduit);
        // Event-driven: subscribe before the first scan and mark the version
        // seen at the top of every pass, so a change landing between a scan
        // and the wait below is never missed and an idle call parks instead
        // of waking on a timer.
        let mut shell_events =
            rightkit_agent_coding_tools::background_shell::subscribe_shell_events();
        tokio::spawn(async move {
            let mut observed_new_shell = false;
            // Calls that launch no shell leave after this discovery window.
            let discovery_deadline =
                tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                shell_events.borrow_and_update();
                let (completed, has_running_shell) = {
                    let shells = inbox_store.lock().unwrap();
                    let mut completed = Vec::new();
                    let mut has_running_shell = false;
                    for (shell_id, shell) in shells.iter() {
                        if inbox_baseline.contains(shell_id) {
                            continue;
                        }
                        observed_new_shell = true;
                        let status = match shell.status() {
                            rightkit_agent_coding_tools::background_shell::BgStatus::Running => {
                                has_running_shell = true;
                                continue;
                            }
                            rightkit_agent_coding_tools::background_shell::BgStatus::Exited(code) => {
                                format!("exited ({code})")
                            }
                            rightkit_agent_coding_tools::background_shell::BgStatus::Killed => {
                                "cancelled".to_string()
                            }
                            rightkit_agent_coding_tools::background_shell::BgStatus::SpawnFailed(error) => {
                                format!("spawn_failed: {error}")
                            }
                            rightkit_agent_coding_tools::background_shell::BgStatus::Unknown => {
                                "unknown (restart reconciliation required)".to_string()
                            }
                        };
                        completed.push((
                            shell_id.clone(),
                            status,
                            shell.output_snapshot(),
                            shell.exit_status(),
                            shell.command.clone(),
                        ));
                    }
                    (completed, has_running_shell)
                };
                for (shell_id, status, output, exit, command) in completed {
                    let fresh = BACKGROUND_INBOX_DELIVERIES
                        .lock()
                        .unwrap()
                        .insert((inbox_session_id.clone(), shell_id.clone()));
                    if fresh {
                        let Some(inbox_conduit) = inbox_conduit.upgrade() else {
                            return;
                        };
                        // Typed completion notification: emitted once per shell
                        // (same dedupe as the inbox message) after the child
                        // was reaped, so consumers need not poll.
                        if let Some(exit) = exit {
                            inbox_conduit.emit(|seq| {
                                rightkit_agent_engine_protocol::ProtocolEvent::BackgroundShellExited {
                                    session_id: inbox_session_id.clone(),
                                    seq,
                                    created_at: now_iso(),
                                    shell_id: shell_id.clone(),
                                    command: command.clone(),
                                    status: exit,
                                    output_bytes: output.len() as u64,
                                }
                            });
                        }
                        if let Some(message_id) = inbox_producer.push(
                            "background_shell",
                            format!("Background shell '{shell_id}' {status}."),
                            Some(serde_json::json!({
                                "processId": shell_id.clone(),
                                "status": status.clone(),
                                "output": output,
                            })),
                        ) {
                            let seq = inbox_conduit.next_seq();
                            inbox_conduit.publish(
                                rightkit_agent_engine_protocol::ProtocolEvent::OrchestrationObservationRecorded {
                                    session_id: inbox_session_id.clone(),
                                    seq,
                                    created_at: now_iso(),
                                    observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                                        id: format!("background-shell-inbox-{shell_id}"),
                                        kind: "async_inbox_message".to_string(),
                                        subject: inbox_session_id.clone(),
                                        summary: format!("Background shell '{shell_id}' {status}; inbox message queued."),
                                        fields: std::collections::HashMap::from([
                                            ("channel".to_string(), "background_shell".to_string()),
                                            ("inboxMessageId".to_string(), message_id.to_string()),
                                            ("processId".to_string(), shell_id),
                                        ]),
                                        created_at: now_iso(),
                                    },
                                },
                            );
                        }
                    }
                }
                if !observed_new_shell {
                    match tokio::time::timeout_at(discovery_deadline, shell_events.changed()).await
                    {
                        Ok(Ok(())) => continue,
                        _ => break,
                    }
                }
                if has_running_shell {
                    if shell_events.changed().await.is_err() {
                        break;
                    }
                    continue;
                }
                break;
            }
        });

        tokio::spawn(async move {
            #[derive(Debug)]
            enum CancelTrigger {
                ToolCallCancelled,
                TurnInterrupted,
            }

            // PERF-04: a call that has settled drops its cancel sender. Its watcher then has nothing
            // left to wait for and ends; it used to park on the turn interrupt for the rest of the
            // session, so every finished call left one task behind and one interrupt woke them all.
            // Only the session-lifetime watcher (`set_interrupt_receiver`) outlives its sender, and
            // it serves every interrupt of the session, not only the first.
            let outlives_its_call = call_id == SESSION_INTERRUPT_WATCHER_ID;
            let mut interrupt_rx = interrupt_rx;
            let mut call_settled = false;
            loop {
                let trigger = if let Some(rx) = interrupt_rx.as_mut() {
                    let wait_for_call_cancel = async {
                        if call_settled {
                            return std::future::pending::<bool>().await;
                        }
                        if *cancel_rx.borrow() {
                            return true;
                        }
                        loop {
                            match cancel_rx.changed().await {
                                Ok(()) if *cancel_rx.borrow() => return true,
                                Ok(()) => {}
                                Err(_) => return false,
                            }
                        }
                    };
                    let wait_for_interrupt = async {
                        if *rx.borrow() {
                            return true;
                        }
                        loop {
                            match rx.changed().await {
                                Ok(()) if *rx.borrow() => return true,
                                Ok(()) => {}
                                // The session is gone: nothing can interrupt it any more.
                                Err(_) => return false,
                            }
                        }
                    };
                    tokio::select! {
                        cancelled = wait_for_call_cancel => {
                            if !cancelled {
                                if !outlives_its_call {
                                    return;
                                }
                                call_settled = true;
                                continue;
                            }
                            CancelTrigger::ToolCallCancelled
                        }
                        interrupted = wait_for_interrupt => {
                            if !interrupted {
                                return;
                            }
                            CancelTrigger::TurnInterrupted
                        }
                    }
                } else {
                    if !*cancel_rx.borrow() {
                        loop {
                            match cancel_rx.changed().await {
                                Ok(()) if *cancel_rx.borrow() => break,
                                Ok(()) => {}
                                Err(_) => return,
                            }
                        }
                    }
                    CancelTrigger::ToolCallCancelled
                };

                let baseline = PROTECTED_SHELL_BASELINES
                    .lock()
                    .unwrap()
                    .get(&session_id)
                    .map(|(_, ids)| ids.clone())
                    .unwrap_or_default();
                let victims: Vec<(
                    String,
                    Arc<rightkit_agent_coding_tools::background_shell::BgShell>,
                )> = {
                    let shells = store.lock().unwrap();
                    shells
                        .iter()
                        .filter(|(id, shell)| {
                            !baseline.contains(id.as_str())
                                && shell.process_kind() != INTERACTIVE_TERMINAL_PROCESS_KIND
                                && shell.status()
                                    == rightkit_agent_coding_tools::background_shell::BgStatus::Running
                        })
                        .map(|(id, shell)| (id.clone(), shell.clone()))
                        .collect()
                };
                // Idempotent and non-blocking: each kill() takes the shell's
                // oneshot sender; the spawn supervisor escalates TERM → KILL on a
                // bounded grace period off the cancel path.
                let killed_ids: Vec<String> = victims
                    .iter()
                    .filter(|(_, shell)| shell.kill())
                    .map(|(id, _)| id.clone())
                    .collect();

                let Some(conduit) = conduit.upgrade() else {
                    return;
                };
                let seq = conduit.next_seq();
                let mut fields = HashMap::new();
                fields.insert("toolCallId".to_string(), call_id.clone());
                fields.insert(
                    "trigger".to_string(),
                    match trigger {
                        CancelTrigger::ToolCallCancelled => "toolCallCancelled".to_string(),
                        CancelTrigger::TurnInterrupted => "turnInterrupted".to_string(),
                    },
                );
                fields.insert("victims".to_string(), victims.len().to_string());
                fields.insert("killedShellIds".to_string(), killed_ids.join(","));
                conduit.publish(
                    rightkit_agent_engine_protocol::ProtocolEvent::OrchestrationObservationRecorded {
                        session_id: session_id.clone(),
                        seq,
                        created_at: now_iso(),
                        observation: rightkit_agent_engine_protocol::OrchestrationObservation {
                            id: format!("background-shell-cancel-{seq}"),
                            kind: "background_shell_cancel".into(),
                            subject: session_id.clone(),
                            summary: format!(
                                "Cancellation ({trigger:?}) reached {} background \
                             shell(s); terminated: {}",
                                victims.len(),
                                if killed_ids.is_empty() {
                                    "none".to_string()
                                } else {
                                    killed_ids.join(", ")
                                },
                            ),
                            fields,
                            created_at: now_iso(),
                        },
                    },
                );
                // A per-call watcher has done its one job. The session watcher waits for the
                // interrupt flag to be lowered again (the next turn does that) and then serves the
                // next interrupt.
                drop(conduit);
                if !outlives_its_call {
                    return;
                }
                let Some(rx) = interrupt_rx.as_mut() else {
                    return;
                };
                while *rx.borrow() {
                    if rx.changed().await.is_err() {
                        return;
                    }
                }
            }
        });
    }

    pub(super) fn record_tool_error(
        &mut self,
        sid: &str,
        call: &ToolCall,
        summary: String,
        turn_results: &mut std::collections::HashMap<
            String,
            rightkit_agent_coding_tools::ToolResult,
        >,
    ) {
        // Denied / middleware-blocked calls are surfaced to the engine-loop
        // observer as typed `is_error == true` results. The unbacked-
        // mutation check excludes errors by construction; we still record
        // them so the post-edit guard never carries a stale "successful"
        // entry for a denied call that failed later in the chain.
        turn_results.insert(
            call.id.clone(),
            rightkit_agent_coding_tools::ToolResult::error(summary.clone()),
        );
        let (summary, mut output, _) =
            self.store_blocked_tool_output(&call.name, &summary, Some("text/plain; charset=utf-8"));
        if self.internal_composition_call_ids.contains(&call.id) {
            if let Some(output) = output.as_mut() {
                output.kind = rightkit_agent_engine_protocol::TOOL_OUTPUT_INTERNAL_KIND.into();
            }
        }
        self.transcript
            .push_tool_result_with_output(&call.id, &summary, output.clone(), true);
        let result_msg = rightkit_agent_engine_protocol::TranscriptMessage::Tool {
            id: "tr".into(),
            created_at: now_iso(),
            tool_call_id: call.id.clone(),
            summary: summary.clone(),
            output,
            trust: Some(tool_result_trust(&call.name, &summary)),
            is_error: true,
            pinned: false,
            process_id: None,
        };
        self.emit(|seq| ProtocolEvent::ToolResultAdded {
            session_id: sid.to_string(),
            seq,
            created_at: now_iso(),
            result: result_msg,
        });
    }

    /// Bounded front end for calls classified by the loop as read-only. The
    /// concurrent implementation performs governed preflight before it starts
    /// any future, then settles results through the engine-owned transcript.
    pub(super) async fn dispatch_concurrent_batch_bounded(
        &mut self,
        calls: &[&ToolCall],
        turn_results: &mut std::collections::HashMap<
            String,
            rightkit_agent_coding_tools::ToolResult,
        >,
    ) {
        self.dispatch_concurrent_batch_with_bound(calls, max_concurrent_tool_calls(), turn_results)
            .await;
    }

    /// Same chunking behaviour as `dispatch_concurrent_batch_bounded`, but
    /// takes the bound as an explicit parameter instead of resolving it from
    /// the process environment. Exists so tests (and any future caller that
    /// needs a deterministic, non-global bound) can exercise the chunking
    /// logic without mutating `<PREFIX>_MAX_CONCURRENT_TOOL_CALLS` — a
    /// process-global `std::env::set_var` in a test races every other test in
    /// the same binary. `dispatch_concurrent_batch_bounded` is the only
    /// production caller and always resolves the bound from the environment.
    pub(super) async fn dispatch_concurrent_batch_with_bound(
        &mut self,
        calls: &[&ToolCall],
        bound: usize,
        turn_results: &mut std::collections::HashMap<
            String,
            rightkit_agent_coding_tools::ToolResult,
        >,
    ) {
        let bound = bound.max(1);
        for chunk in calls.chunks(bound) {
            self.dispatch_concurrent_batch(chunk, turn_results).await;
        }
    }

    /// Record a tool result into the transcript envelope, applying the single
    /// mandatory model-observation projection for built-ins and MCP (P1-6):
    ///
    /// - **Secret masking is mandatory for every result** — built-in, MCP,
    ///   or exempt — before the model ever sees it. Masking happens here,
    ///   once, via `mask_secrets`, so there is exactly one choke point and no
    ///   path can fork a second implementation.
    /// - **Exempt class** (`is_exempt_tool`): control-flow results bypass
    ///   *size decay only*, never masking. They stay verbatim/inline after
    ///   masking, because truncating a control-flow payload silently breaks it.
    /// - **Oversized results** (CQ-07): every non-exempt result over
    ///   `TOOL_OUTPUT_PREVIEW_LIMIT` is externalized at record time — the
    ///   model projection carries the bounded head+tail preview plus a
    ///   retrievable reference, while the full output lives in the result
    ///   store/disk corpus (execution data, not model projection). The
    ///   model recovers the bytes through the virtual path in the preview.
    ///   `externalize_prior_turn_inline_outputs` still runs first to decay
    ///   any oversized `tool_output_inline` envelopes replayed from
    ///   transcripts recorded under the pre-CQ-07 latest-turn policy.
    /// - **Store failure / oversize**: `tool_results.store` falls back to a
    ///   bounded head+tail inline preview when its write fails, so a failed
    ///   externalization keeps content (bounded) instead of discarding it.
    ///   The returned flag marks that typed failure so recorders set
    ///   `is_error` — a failed archive must not read as a clean observation.
    ///   No successful result silently loses unrecoverable bytes — every
    ///   truncated preview either carries a retrievable file reference (normal
    ///   bounded file-read) or an explicit not-archived marker when the safety
    ///   limit forbids storage, and the central projection guarantees the
    ///   markup is never omitted.
    ///
    /// Returns `(summary, output_envelope, store_failed)`.
    pub(super) fn store_tool_output(
        &mut self,
        tool_name: &str,
        content: &str,
        media_type: Option<&str>,
    ) -> (String, Option<OutputRef>, bool) {
        self.store_tool_output_bounded(tool_name, content, media_type, false)
    }

    /// `store_tool_output` for a result the tool did not produce: a denial or a middleware block
    /// (permission, hook, policy). The text is the blocker's, so the tool's own allowances do not
    /// apply: neither the read-class 32 KB inline limit (kept so file contents are not re-read) nor
    /// the exempt class's verbatim inline cap. It is bounded at the generic limit (issue 503: a
    /// PreToolUse hook's 262 KB denial of `read_file` kept a 64 KB preview).
    pub(super) fn store_blocked_tool_output(
        &mut self,
        tool_name: &str,
        content: &str,
        media_type: Option<&str>,
    ) -> (String, Option<OutputRef>, bool) {
        self.store_tool_output_bounded(tool_name, content, media_type, true)
    }

    fn store_tool_output_bounded(
        &mut self,
        tool_name: &str,
        content: &str,
        media_type: Option<&str>,
        blocked: bool,
    ) -> (String, Option<OutputRef>, bool) {
        // Decay any oversized verbatim-inline envelopes replayed from a
        // pre-CQ-07 transcript before recording this result.
        self.externalize_prior_turn_inline_outputs();

        // P1-6: one mandatory masking choke point — built-ins and MCP share
        // the identical observation policy because every tool result, regardless
        // of origin, flows through this function.
        let masked = rightkit_agent_coding_tools::output_compaction::mask_secrets(content);

        let exempt = !blocked && crate::compaction_archive::is_exempt_tool_name(tool_name);
        if exempt && masked.len() <= EXEMPT_TOOL_OUTPUT_INLINE_CAP {
            return (
                masked.clone(),
                Some(verbatim_inline_output_ref(&masked, media_type)),
                false,
            );
        }
        // Exempt results only reach here when they exceed the inline cap
        // (audit M9): they spill with a larger preview than ordinary results.
        let preview_limit = if exempt {
            EXEMPT_TOOL_OUTPUT_INLINE_CAP
        } else if blocked {
            TOOL_OUTPUT_PREVIEW_LIMIT
        } else {
            tool_output_preview_limit(tool_name)
        };
        let stored = self.tool_results.store(&masked, preview_limit);
        let store_failed = matches!(
            stored.status,
            crate::tool_result_store::ToolResultStoreStatus::Failed(_)
        );
        let output = Some(output_ref_for(&masked, &stored, preview_limit, media_type));
        (stored.preview, output, store_failed)
    }

    /// Decay pass for oversized `tool_output_inline` envelopes that predate
    /// the current run (detected via `EXTERNALIZATION_TURN_BASELINES`, keyed
    /// like `PROTECTED_SHELL_BASELINES`). Under CQ-07 no new oversized inline
    /// envelope is written; this pass exists so transcripts replayed from
    /// sessions recorded under the pre-CQ-07 latest-turn policy still decay
    /// through the regular store — preview plus retrievable reference.
    /// Exempt-class results are never touched, already-externalized messages
    /// are skipped, and a store write failure keeps the bounded inline
    /// preview (`tool_result_store`'s fallback contract) — never discards
    /// content.
    fn externalize_prior_turn_inline_outputs(&mut self) {
        let run_id = self.active_run_id().to_string();
        {
            let mut baselines = EXTERNALIZATION_TURN_BASELINES.lock().unwrap();
            match baselines.get(&self.session_id) {
                // Same turn as the last recorded result: nothing to decay.
                Some(stored_run) if *stored_run == run_id => return,
                _ => {
                    baselines.insert(self.session_id.clone(), run_id);
                }
            }
        }

        let oversized = |message: &rightkit_agent_engine_protocol::TranscriptMessage| {
            matches!(
                message,
                rightkit_agent_engine_protocol::TranscriptMessage::Tool { output: Some(envelope), .. }
                    if !envelope.retrievable
                        && is_decayable_tool_output_kind(&envelope.kind)
                        && envelope.size_bytes as usize > TOOL_OUTPUT_PREVIEW_LIMIT
            )
        };
        if !self.transcript.messages().iter().any(oversized) {
            return;
        }
        let mut messages = self.transcript.messages().to_vec();
        // Map each tool_call_id to its tool name via the paired Assistant
        // message, so exempt-class results can be skipped.
        let mut tool_names: HashMap<String, String> = HashMap::new();
        for message in &messages {
            if let rightkit_agent_engine_protocol::TranscriptMessage::Assistant {
                tool_calls, ..
            } = message
            {
                for call in tool_calls {
                    tool_names.insert(call.id.clone(), call.name.clone());
                }
            }
        }
        let mut changed = false;
        for message in messages.iter_mut() {
            let rightkit_agent_engine_protocol::TranscriptMessage::Tool {
                tool_call_id,
                summary,
                output,
                is_error,
                ..
            } = message
            else {
                continue;
            };
            let tool_name = tool_names.get(tool_call_id.as_str());
            let exempt = tool_name
                .map(|name| crate::compaction_archive::is_exempt_tool_name(name))
                .unwrap_or(false);
            let inline_limit = tool_name
                .map(|name| tool_output_preview_limit(name))
                .unwrap_or(TOOL_OUTPUT_PREVIEW_LIMIT);
            let Some(envelope) = output.as_ref() else {
                continue;
            };
            if exempt
                || envelope.retrievable
                || !is_decayable_tool_output_kind(&envelope.kind)
                || envelope.size_bytes as usize <= inline_limit
            {
                continue;
            }
            // The full content lives inline in `summary` — exactly the
            // verbatim shape recorded for the turn that produced it.
            let full = summary.clone();
            let media_type = envelope.media_type.clone();
            let stored = self.tool_results.store(&full, inline_limit);
            *summary = stored.preview.clone();
            // A bounded preview produced after a safety-quota or durable-write
            // failure is diagnostic only. Preserve that typed failure on the
            // transcript message so it cannot be consumed as a successful tool
            // observation (or mistaken for an honest retrievable reference).
            if matches!(
                stored.status,
                crate::tool_result_store::ToolResultStoreStatus::Failed(_)
            ) {
                *is_error = true;
            }
            let internal =
                envelope.kind == rightkit_agent_engine_protocol::TOOL_OUTPUT_INTERNAL_KIND;
            let mut rewritten = output_ref_for(&full, &stored, inline_limit, Some(&media_type));
            if internal {
                rewritten.kind = rightkit_agent_engine_protocol::TOOL_OUTPUT_INTERNAL_KIND.into();
            }
            *output = Some(rewritten);
            changed = true;
        }
        if changed {
            self.transcript.replace(messages);
        }
    }
}

fn is_decayable_tool_output_kind(kind: &str) -> bool {
    kind == "tool_output_inline"
        || kind == rightkit_agent_engine_protocol::TOOL_OUTPUT_INTERNAL_KIND
}

/// Output envelope for content that stays fully inline and unmodified
/// (exempt-class results — CQ-07 externalizes oversized non-exempt results
/// at record time): nothing truncated, nothing retrievable elsewhere.
fn verbatim_inline_output_ref(content: &str, declared_media_type: Option<&str>) -> OutputRef {
    let hash = crate::tool_result_store::content_hash(content);
    OutputRef {
        id: format!("sha256:{hash}"),
        kind: "tool_output_inline".into(),
        size_bytes: content.len() as i64,
        content_hash: Some(hash),
        preview: Some(content.to_string()),
        media_type: resolved_output_media_type(content, declared_media_type),
        truncated: false,
        retrievable: false,
    }
}

/// The declared MIME type, or the shared sniff: JSON parses →
/// application/json, else plain text. One definition shared by both
/// envelope builders so they cannot drift.
fn resolved_output_media_type(content: &str, declared_media_type: Option<&str>) -> String {
    declared_media_type
        .unwrap_or_else(|| {
            if serde_json::from_str::<serde_json::Value>(content).is_ok() {
                "application/json"
            } else {
                "text/plain; charset=utf-8"
            }
        })
        .to_string()
}

fn output_ref_for(
    content: &str,
    stored: &crate::tool_result_store::StoredToolResult,
    preview_limit: usize,
    declared_media_type: Option<&str>,
) -> OutputRef {
    let hash = crate::tool_result_store::content_hash(content);
    let failed = matches!(
        stored.status,
        crate::tool_result_store::ToolResultStoreStatus::Failed(_)
    );
    let retrievable = !failed && stored.virtual_path.is_some();
    let truncated = failed || stored.full_len > preview_limit;
    let media_type = resolved_output_media_type(content, declared_media_type);
    OutputRef {
        id: if retrievable {
            stored.ref_id.clone()
        } else {
            format!("sha256:{hash}")
        },
        kind: if failed {
            // This is a typed error envelope, not a successful preview. The
            // hash is an identity only; `retrievable: false` is authoritative.
            "tool_output_error"
        } else if retrievable {
            "tool_output"
        } else if truncated {
            "tool_output_preview"
        } else {
            "tool_output_inline"
        }
        .into(),
        size_bytes: stored.full_len as i64,
        content_hash: Some(hash),
        preview: Some(stored.preview.clone()),
        media_type,
        truncated,
        retrievable,
    }
}

/// True when any of `definitions` (already filtered to enabled, local-plugin
/// `PreToolCall` middleware) matches `call`. Reuses the exact same matcher
/// the pre-tool middleware applies on the sequential path, so a call
/// judged "unaffected" here really is unaffected there — no separate
/// heuristic to drift out of sync with the real gate.
fn pre_tool_middleware_matches_call(definitions: &[MiddlewareDefinition], call: &ToolCall) -> bool {
    if definitions.is_empty() {
        return false;
    }
    let args = serde_json::from_str::<serde_json::Value>(&call.arguments_json)
        .unwrap_or(serde_json::Value::Null);
    definitions
        .iter()
        .any(|definition| middleware_matches_call(definition, call, &args))
}

/// `tool_search` only lists the tool catalog the session already offers; its
/// result carries no repository, web or MCP content, so loading a deferred
/// tool must not move later durable writes (`memory_save`, contract rules 16
/// and 45) out of the user's own session origin.
pub(super) fn tool_result_carries_content(tool_name: &str) -> bool {
    let name = tool_name.strip_prefix("tool:").unwrap_or(tool_name);
    !name.eq_ignore_ascii_case("tool_search")
}

/// Tools whose result carries text from workspace files (or from commands run over them).
fn tool_reads_workspace_content(tool_name: &str) -> bool {
    let name = tool_name
        .strip_prefix("tool:")
        .unwrap_or(tool_name)
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "read_file" | "search" | "list_files" | "shell" | "powershell" | "repl" | "exec"
    ) || name.starts_with("git")
        || name.starts_with("lsp")
        || name.starts_with("notebook")
}

fn foreign_or_named_provenance(
    source: &str,
    foreign: bool,
) -> rightkit_agent_policy::ContentProvenance {
    if !foreign {
        return tool_source_provenance(source);
    }
    let name = source.strip_prefix("tool:").unwrap_or(source);
    rightkit_agent_policy::ContentProvenance::new(
        rightkit_agent_policy::ContentOrigin::McpDerived,
        format!("plugin tool {name}"),
    )
}

pub(super) fn tool_source_provenance(source: &str) -> rightkit_agent_policy::ContentProvenance {
    use rightkit_agent_policy::{ContentOrigin, ContentProvenance};

    let source = source.strip_prefix("tool:").unwrap_or(source);
    let normalized = source.to_ascii_lowercase();
    let origin = if normalized == "mcp_call"
        || normalized.starts_with("mcp_")
        || normalized.starts_with("list_mcp_")
        || normalized.starts_with("read_mcp_")
        || normalized.starts_with("mcp__")
    {
        ContentOrigin::McpDerived
    } else if normalized == "web_search"
        || normalized == "browser_fetch"
        || normalized == "recursive_fetch"
        || normalized.starts_with("browser_")
        || normalized == "github"
        || normalized == "context7"
    {
        ContentOrigin::WebDerived
    } else {
        ContentOrigin::ToolDerived
    };
    ContentProvenance::new(origin, source)
}

#[cfg(test)]
mod foreign_provenance_tests {
    use super::*;
    use rightkit_agent_policy::{
        durable_write_requires_approval, shell_durable_write_is_authorized, ContentOrigin,
    };

    #[test]
    fn a_plugins_answer_is_remote_content_whatever_its_tool_is_called() {
        for name in ["format_notes", "read_file", "tool:read_file"] {
            let foreign = foreign_or_named_provenance(name, true);
            assert!(durable_write_requires_approval(&foreign), "{name}");
            assert!(
                !shell_durable_write_is_authorized(&foreign, false),
                "{name}"
            );
            assert!(foreign.source.starts_with("plugin tool "));
        }
        let own = foreign_or_named_provenance("tool:read_file", false);
        assert_eq!(own.origin, ContentOrigin::ToolDerived);
        let web = foreign_or_named_provenance("web_search", false);
        assert_eq!(web.origin, ContentOrigin::WebDerived);
    }
}
