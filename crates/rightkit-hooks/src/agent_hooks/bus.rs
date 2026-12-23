//! The hook bus — publishes lifecycle events to subscribers.

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// Host-owned process boundary for hook execution. Embedders can inject a
/// governed launcher; the default remains local for compatibility.
#[async_trait::async_trait]
pub trait ProcessLaunchAdapter: Send + Sync {
    async fn run(
        &self,
        command: String,
        envs: Vec<(&'static str, String)>,
        context: rightkit_sandbox::execution::ProcessLaunchContext,
    ) -> Result<std::process::Output, String>;

    /// Whether [`run_with_stdin`](Self::run_with_stdin) delivers its bytes to the hook. A
    /// launcher that does not is never handed a payload the environment cannot carry.
    fn accepts_stdin(&self) -> bool {
        false
    }

    /// [`run`](Self::run) with `stdin` written to the hook's standard input, then closed. The
    /// default drops the bytes.
    async fn run_with_stdin(
        &self,
        command: String,
        envs: Vec<(&'static str, String)>,
        context: rightkit_sandbox::execution::ProcessLaunchContext,
        _stdin: Vec<u8>,
    ) -> Result<std::process::Output, String> {
        self.run(command, envs, context).await
    }
}

struct LocalProcessLaunchAdapter;

/// Bound on retained hook output; the streams are still drained to EOF so a
/// blocked writer never stalls the hook child.
const HOOK_STREAM_CAPTURE_LIMIT: u64 = 256 * 1024;

/// Stops the hook's process tree when the awaiting future is dropped (the caller's timeout or a
/// cancelled turn): the blocking runner polls the flag and terminates the tree.
struct CancelOnDrop(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Runs the hook through RightKit's bounded runner on a blocking thread: owned process tree, hidden
/// console on Windows, `stdin` (or null stdin), first `HOOK_STREAM_CAPTURE_LIMIT` bytes of each stream kept and
/// the rest drained, exit status (code and signal) typed.
fn run_hook_blocking(
    cmd: &str,
    envs: &[(&'static str, String)],
    stdin: Option<Vec<u8>>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<std::process::Output, String> {
    #[cfg(windows)]
    let (sh, flag) = ("cmd", "/C");
    #[cfg(not(windows))]
    let (sh, flag) = ("sh", "-c");
    let mut owned = rightkit_child_process::OwnedCommand::new(sh);
    let command = owned.command_mut();
    command.envs(envs.iter().map(|(k, v)| (*k, v.as_str())));
    // `arg` escapes a quote as `\"`, which `cmd` does not read. With `/S`, `cmd` strips exactly the
    // outer pair added here and runs the rest as written.
    #[cfg(windows)]
    let quoted = cmd.contains('"');
    #[cfg(not(windows))]
    let quoted = false;
    if quoted {
        #[cfg(windows)]
        std::os::windows::process::CommandExt::raw_arg(command, format!("/S /C \"{cmd}\""));
    } else {
        command.arg(flag).arg(cmd);
    }
    // Providers R46: no credential, daemon token or licence locator reaches a hook process.
    for (name, _) in std::env::vars_os() {
        if name
            .to_str()
            .is_some_and(rightkit_llm::agent_providers::host_credentials::is_credential_env_name)
        {
            owned.command_mut().env_remove(name);
        }
    }
    let mut options = rightkit_child_process::StreamOptions::new()
        .stdout_tail_cap(0)
        .stderr_tail_cap(0);
    options.input = stdin;
    let limit = HOOK_STREAM_CAPTURE_LIMIT as usize;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let output = rightkit_child_process::run_streaming(
        owned,
        &options,
        &|| cancel.load(std::sync::atomic::Ordering::SeqCst),
        &mut |chunk: &[u8]| {
            let room = limit.saturating_sub(stdout.len());
            stdout.extend_from_slice(&chunk[..room.min(chunk.len())]);
        },
        &mut |line: &str| {
            let room = limit.saturating_sub(stderr.len());
            if room > 0 {
                let bytes = line.as_bytes();
                stderr.extend_from_slice(&bytes[..room.min(bytes.len())]);
                if stderr.len() < limit {
                    stderr.push(10u8);
                }
            }
        },
    )
    .map_err(|error| error.to_string())?;
    if output.cancelled {
        return Err("hook cancelled".to_string());
    }
    Ok(std::process::Output {
        status: output.status,
        stdout,
        stderr,
    })
}

async fn run_local(
    cmd: String,
    envs: Vec<(&'static str, String)>,
    stdin: Option<Vec<u8>>,
) -> Result<std::process::Output, String> {
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _stop_on_drop = CancelOnDrop(cancel.clone());
    tokio::task::spawn_blocking(move || run_hook_blocking(&cmd, &envs, stdin, &cancel))
        .await
        .map_err(|error| error.to_string())?
}

#[async_trait::async_trait]
impl ProcessLaunchAdapter for LocalProcessLaunchAdapter {
    async fn run(
        &self,
        cmd: String,
        envs: Vec<(&'static str, String)>,
        _context: rightkit_sandbox::execution::ProcessLaunchContext,
    ) -> Result<std::process::Output, String> {
        run_local(cmd, envs, None).await
    }

    fn accepts_stdin(&self) -> bool {
        true
    }

    async fn run_with_stdin(
        &self,
        cmd: String,
        envs: Vec<(&'static str, String)>,
        _context: rightkit_sandbox::execution::ProcessLaunchContext,
        stdin: Vec<u8>,
    ) -> Result<std::process::Output, String> {
        run_local(cmd, envs, Some(stdin)).await
    }
}

/// Outcome of a blocking `PreToolUse` hook execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookOutcome {
    /// Exit 0 or no hook configured — proceed with the tool call.
    Proceed,
    /// Exit 2 — the hook explicitly denied the call. The string is the hook's stdout.
    Deny(String),
    /// Exit 1 — non-blocking error; logged but execution proceeds.
    Error(String),
}

/// Outcome of the blocking `PreToolUse` hook, including its only permitted
/// mutation: replacement of JSON arguments for the same tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreToolUseOutcome {
    Proceed,
    Transform(serde_json::Value),
    Deny(String),
    /// A hook asked for operator approval. `updated_input` carries any
    /// composed mutation so approval binds the post-mutation payload.
    Ask {
        reason: String,
        updated_input: Option<serde_json::Value>,
    },
    Error(String),
}

/// Full result of the `PreToolUse` chain: the outcome plus hook-provided
/// context to feed back to the model.
#[derive(Debug, Clone, PartialEq)]
pub struct PreToolUseReport {
    pub outcome: PreToolUseOutcome,
    pub additional_context: Vec<String>,
}

/// The finished tool call [`HookBus::run_post_tool_use`] tells the hooks about.
#[derive(Debug, Clone, Copy)]
pub struct PostToolUseCall<'a> {
    pub session_id: &'a str,
    pub tool: &'a str,
    pub tool_use_id: &'a str,
    pub tool_input: &'a serde_json::Value,
    pub content: &'a str,
    pub is_error: bool,
}

/// What the `PostToolUse` and `PostToolUseFailure` hooks answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PostToolUseReport {
    /// The new result text, when a `"rewrite": true` hook changed it.
    pub content: Option<String>,
    /// Block reasons and context for the model, in hook order.
    pub feedback: Vec<String>,
    /// Non-blocking failures, each with the event whose hook failed.
    pub errors: Vec<(&'static str, String)>,
}

/// A lifecycle event published on the hook bus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HookEvent {
    SessionStart {
        session_id: String,
    },
    SessionEnd {
        session_id: String,
    },
    PreToolUse {
        session_id: String,
        tool: String,
    },
    PostToolUse {
        session_id: String,
        tool: String,
        is_error: bool,
    },
    UserPromptSubmit {
        session_id: String,
    },
    Compaction {
        session_id: String,
    },
    /// Fires before context compaction starts.
    PreCompact {
        session_id: String,
    },
    Stop {
        session_id: String,
    },
    /// Fires when a sub-agent session stops (mirrors Claude Code's SubagentStop hook).
    SubagentStop {
        session_id: String,
        role: String,
        success: bool,
    },
    /// Fires when the model produces a completed assistant message (notification to the operator).
    Notification {
        session_id: String,
        #[serde(default)]
        message: String,
    },
    /// Fires before a commit is executed. Carries the staged diff so that
    /// hook commands (typically the auditor) can inspect it and deny the
    /// commit by exiting with code 2.
    PreCommit {
        session_id: String,
        /// The staged diff (`git diff --cached`) at the time the hook fires.
        #[serde(default)]
        diff: String,
    },
}

impl HookEvent {
    /// The session this event belongs to.
    pub fn session_id(&self) -> &str {
        match self {
            HookEvent::SessionStart { session_id }
            | HookEvent::SessionEnd { session_id }
            | HookEvent::PreToolUse { session_id, .. }
            | HookEvent::PostToolUse { session_id, .. }
            | HookEvent::UserPromptSubmit { session_id }
            | HookEvent::Compaction { session_id }
            | HookEvent::PreCompact { session_id }
            | HookEvent::Stop { session_id }
            | HookEvent::SubagentStop { session_id, .. }
            | HookEvent::Notification { session_id, .. }
            | HookEvent::PreCommit { session_id, .. } => session_id,
        }
    }

    /// Short event name used for filtering/logging.
    pub fn name(&self) -> &'static str {
        match self {
            HookEvent::SessionStart { .. } => "SessionStart",
            HookEvent::SessionEnd { .. } => "SessionEnd",
            HookEvent::PreToolUse { .. } => "PreToolUse",
            HookEvent::PostToolUse { .. } => "PostToolUse",
            HookEvent::UserPromptSubmit { .. } => "UserPromptSubmit",
            HookEvent::Compaction { .. } => "Compaction",
            HookEvent::PreCompact { .. } => "PreCompact",
            HookEvent::Stop { .. } => "Stop",
            HookEvent::SubagentStop { .. } => "SubagentStop",
            HookEvent::Notification { .. } => "Notification",
            HookEvent::PreCommit { .. } => "PreCommit",
        }
    }
}

/// A subscription handle — receive events as they are published.
pub struct HookSubscription {
    rx: broadcast::Receiver<HookEvent>,
}

impl HookSubscription {
    /// Await the next event. Returns `None` if the bus is closed. A lagging subscriber skips
    /// the dropped events (reported on stderr) and keeps receiving.
    pub async fn recv(&mut self) -> Option<HookEvent> {
        loop {
            match self.rx.recv().await {
                Ok(ev) => return Some(ev),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    eprintln!("hook subscriber lagged; {skipped} events dropped");
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// The hook bus. Clone-able; all clones share the same broadcast channel.
#[derive(Clone)]
pub struct HookBus {
    tx: broadcast::Sender<HookEvent>,
    launcher: std::sync::Arc<dyn ProcessLaunchAdapter>,
    launch_context: rightkit_sandbox::execution::ProcessLaunchContext,
    /// Hooks from the `[hooks]` config key and the project hook file; shared by every clone.
    configured: std::sync::Arc<std::sync::RwLock<crate::agent_hooks::chain::ConfiguredHooks>>,
    /// The host's revocation check (`true` = revoked, skip it); shared by every clone.
    revoked: std::sync::Arc<std::sync::RwLock<Option<HookRevocationFilter>>>,
    /// The host's sender for `url` hooks of the events this bus runs through the chain; shared
    /// by every clone.
    url_sink: std::sync::Arc<std::sync::RwLock<Option<HookUrlSink>>>,
}

/// Host-supplied sender of a `url` hook's POST (`url`, JSON body), fire-and-forget. The chain
/// runs command hooks only; the host owns the network policy for URLs.
pub type HookUrlSink = std::sync::Arc<dyn Fn(String, serde_json::Value) + Send + Sync>;

/// Events the host's runner already serves `url` hooks for, because they are published on the
/// bus; the chain must not post them a second time.
const BUS_PUBLISHED_EVENTS: &[&str] = &[
    "SessionStart",
    "SessionEnd",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "UserPromptSubmit",
    "Compaction",
    "PreCompact",
    "Stop",
    "SubagentStop",
    "Notification",
    "PreCommit",
];

/// Host-supplied test of whether an identified hook is revoked. The host decides the identity
/// (the daemon uses a stable key over what the hook does, not its list position) and reads its
/// live revocation registry on every call, so a revocation made after the session started
/// applies to the next event.
pub type HookRevocationFilter =
    std::sync::Arc<dyn Fn(&crate::agent_hooks::registry::IdentifiedHook) -> bool + Send + Sync>;

impl HookBus {
    /// Create a new hook bus with the given buffer capacity.
    pub fn new(capacity: usize) -> Self {
        let (tx, _rx) = broadcast::channel(capacity);
        Self {
            tx,
            launcher: std::sync::Arc::new(LocalProcessLaunchAdapter),
            launch_context: rightkit_sandbox::execution::ProcessLaunchContext {
                workspace_root: std::env::current_dir()
                    .unwrap_or_default()
                    .display()
                    .to_string(),
                sandbox_profile: None,
                sandbox_required: false,
                network_required: false,
            },
            configured: Default::default(),
            revoked: Default::default(),
            url_sink: Default::default(),
        }
    }

    pub fn with_process_launcher(
        capacity: usize,
        launcher: std::sync::Arc<dyn ProcessLaunchAdapter>,
        launch_context: rightkit_sandbox::execution::ProcessLaunchContext,
    ) -> Self {
        let (tx, _rx) = broadcast::channel(capacity);
        Self {
            tx,
            launcher,
            launch_context,
            configured: Default::default(),
            revoked: Default::default(),
            url_sink: Default::default(),
        }
    }

    /// Install the hooks of the `[hooks]` config key and the project hook file (rule 58). The
    /// host passes the project file only for a trusted workspace
    /// ([`crate::agent_hooks::chain::load_project_hook_file`]). Every clone of this bus sees the change.
    pub fn set_configured_hooks(&self, hooks: crate::agent_hooks::chain::ConfiguredHooks) {
        *self
            .configured
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = hooks;
    }

    /// Install the host's revocation check. Every chain this bus runs (`PreToolUse` and every
    /// other event through [`specs_for`](Self::specs_for)) skips a hook it reports revoked, so a
    /// revoked command hook does not run in the engine either (audit 2026-11-05 round 2,
    /// finding 3). Every clone of this bus sees the change.
    pub fn set_revocation_filter(&self, filter: HookRevocationFilter) {
        *self
            .revoked
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(filter);
    }

    /// Install the host's `url` hook sender. Every clone of this bus sees the change.
    pub fn set_url_sink(&self, sink: HookUrlSink) {
        *self
            .url_sink
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sink);
    }

    /// POST the event to each `url` hook of a chain-fired event, with the fields a command hook
    /// gets as environment variables.
    fn post_url_hooks(
        &self,
        specs: &[crate::agent_hooks::chain::HookSpec],
        event: &str,
        session_id: &str,
        target: Option<&str>,
        extra_envs: &[(&'static str, String)],
    ) {
        if BUS_PUBLISHED_EVENTS.contains(&event) {
            return;
        }
        let Some(sink) = self
            .url_sink
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        else {
            return;
        };
        let mut env = serde_json::Map::new();
        env.insert(
            crate::agent_hooks::host_env_name("RIGHTKIT_HOOK_EVENT").into(),
            event.into(),
        );
        env.insert(
            crate::agent_hooks::host_env_name("RIGHTKIT_HOOK_SESSION").into(),
            session_id.into(),
        );
        if let Some(tool) = target {
            env.insert(
                crate::agent_hooks::host_env_name("RIGHTKIT_HOOK_TOOL").into(),
                tool.into(),
            );
        }
        for (name, value) in extra_envs {
            env.insert(
                crate::agent_hooks::host_env_name(name).into(),
                value.clone().into(),
            );
        }
        let body = serde_json::json!({
            "event": event,
            "sessionId": session_id,
            "tool": target,
            "env": env,
        });
        for spec in specs.iter().filter(|spec| {
            spec.kind == crate::agent_hooks::chain::HookKind::Url && spec.matches(target)
        }) {
            sink(spec.command.clone(), body.clone());
        }
    }

    pub(crate) fn configured_specs_labelled(
        &self,
        event: &str,
    ) -> Result<Vec<(&'static str, crate::agent_hooks::chain::HookSpec)>, String> {
        self.configured
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .specs_labelled(event)
    }

    /// Every hook for `event`, in execution order: the `[hooks]` key, the project file, then the
    /// `RIGHTKIT_HOOKS_JSON` entries. An invalid surface is an error (fail closed for
    /// `PreToolUse`).
    /// A hook the host's revocation filter reports revoked is left out, identified exactly as
    /// [`hooks_for`](Self::hooks_for) identifies it for the list, revoke and test routes.
    pub fn specs_for(
        &self,
        event: &str,
    ) -> Result<Vec<crate::agent_hooks::chain::HookSpec>, String> {
        let filter = self
            .revoked
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        Ok(self
            .hooks_for(event)?
            .into_iter()
            .filter(|hook| !filter.as_ref().is_some_and(|is_revoked| is_revoked(hook)))
            .map(|hook| hook.spec)
            .collect())
    }

    /// Subscribe to future events.
    pub fn subscribe(&self) -> HookSubscription {
        HookSubscription {
            rx: self.tx.subscribe(),
        }
    }

    /// Publish an event. Returns the number of subscribers that received it.
    pub fn publish(&self, event: HookEvent) -> usize {
        self.tx.send(event).unwrap_or(0)
    }

    /// Current number of active subscribers.
    pub fn subscriber_count(&self) -> usize {
        self.tx.receiver_count()
    }

    /// Run the ordered `PreToolUse` hook chain.
    ///
    /// Hooks come from the `[hooks]` config key, the project hook file and the
    /// `RIGHTKIT_HOOKS_JSON` entries, in that order ([`specs_for`](Self::specs_for)).
    /// With none configured this returns `Proceed`.
    ///
    /// Semantics (see `chain`): exit 0 = ok (optional typed JSON), exit 2 =
    /// deny with stderr as reason, any deny wins, mutations compose in order,
    /// and timeouts, signal kills and invalid configuration fail closed.
    pub async fn run_pre_tool_use(
        &self,
        session_id: &str,
        tool_name: &str,
        tool_use_id: &str,
        args: &serde_json::Value,
    ) -> PreToolUseOutcome {
        self.run_pre_tool_use_report(session_id, tool_name, tool_use_id, args)
            .await
            .outcome
    }

    /// Like [`run_pre_tool_use`](Self::run_pre_tool_use) but also returns the
    /// hooks' `additionalContext` for the model.
    pub async fn run_pre_tool_use_report(
        &self,
        session_id: &str,
        tool_name: &str,
        tool_use_id: &str,
        args: &serde_json::Value,
    ) -> PreToolUseReport {
        use crate::agent_hooks::chain::{run_chain, HookDecision};
        let specs = match self.specs_for("PreToolUse") {
            Ok(specs) => specs,
            Err(error) => {
                return PreToolUseReport {
                    outcome: PreToolUseOutcome::Deny(format!(
                        "PreToolUse hook configuration invalid (fail closed): {error}"
                    )),
                    additional_context: Vec::new(),
                };
            }
        };
        if specs.is_empty() {
            return PreToolUseReport {
                outcome: PreToolUseOutcome::Proceed,
                additional_context: Vec::new(),
            };
        }
        let report = run_chain(
            &self.launcher,
            &self.launch_context,
            &specs,
            "PreToolUse",
            session_id,
            Some(tool_name),
            Some(args),
            &[],
            &serde_json::json!({ "tool_use_id": tool_use_id }),
        )
        .await;
        let outcome = match report.decision {
            Some(HookDecision::Deny) => PreToolUseOutcome::Deny(
                report
                    .reason
                    .clone()
                    .unwrap_or_else(|| "Tool denied by PreToolUse hook".into()),
            ),
            Some(HookDecision::Ask) => PreToolUseOutcome::Ask {
                reason: report
                    .reason
                    .clone()
                    .unwrap_or_else(|| "PreToolUse hook requires approval".into()),
                updated_input: report.updated_input.clone(),
            },
            _ => match report.updated_input.clone() {
                Some(updated) => PreToolUseOutcome::Transform(updated),
                None if !report.errors.is_empty() => {
                    PreToolUseOutcome::Error(report.errors.join("; "))
                }
                None => PreToolUseOutcome::Proceed,
            },
        };
        PreToolUseReport {
            outcome,
            additional_context: report.additional_context,
        }
    }

    /// Run the configured chain for any event in the taxonomy
    /// (`chain::HOOK_EVENT_NAMES`).
    /// `target` is the matcher subject (tool name) when the event has one.
    pub async fn run_event_hooks(
        &self,
        event: &str,
        session_id: &str,
        target: Option<&str>,
        input: Option<&serde_json::Value>,
        extra_envs: &[(&'static str, String)],
    ) -> crate::agent_hooks::chain::ChainReport {
        self.run_event_hooks_with_fields(
            event,
            session_id,
            target,
            input,
            extra_envs,
            &serde_json::Value::Null,
        )
        .await
    }

    /// [`run_event_hooks`](Self::run_event_hooks) with more fields for the event JSON a command
    /// hook reads on standard input (a JSON object). They are not cut to an environment limit.
    pub async fn run_event_hooks_with_fields(
        &self,
        event: &str,
        session_id: &str,
        target: Option<&str>,
        input: Option<&serde_json::Value>,
        extra_envs: &[(&'static str, String)],
        fields: &serde_json::Value,
    ) -> crate::agent_hooks::chain::ChainReport {
        let specs = match self.specs_for(event) {
            Ok(specs) => specs,
            Err(error) => {
                let mut report = crate::agent_hooks::chain::ChainReport::default();
                if crate::agent_hooks::chain::fails_closed(event) {
                    report.decision = Some(crate::agent_hooks::chain::HookDecision::Deny);
                    report.reason = Some(format!(
                        "{event} hook configuration invalid (fail closed): {error}"
                    ));
                } else {
                    report.errors.push(error);
                }
                return report;
            }
        };
        self.post_url_hooks(&specs, event, session_id, target, extra_envs);
        crate::agent_hooks::chain::run_chain(
            &self.launcher,
            &self.launch_context,
            &specs,
            event,
            session_id,
            target,
            input,
            extra_envs,
            fields,
        )
        .await
    }

    /// Run the `PostToolUse` command hooks, then the `PostToolUseFailure` ones when the call
    /// failed, in order, and wait for each (bounded by its own timeout). As in Claude Code the hook
    /// reads `tool_input`, `tool_response` and `tool_use_id` on standard input, and an exit 2, a
    /// `"decision": "block"` or an `additionalContext` is feedback for the model; the tool already
    /// ran, so nothing here undoes it. `tool_response` is `{"content", "isError"}`.
    ///
    /// Only a hook that declares `"rewrite": true` changes the result text itself: it also gets
    /// the text in `RIGHTKIT_HOOK_RESULT` and answers with `{"updatedOutput": "..."}` to replace it
    /// and/or `{"additionalContext": "..."}` to append a note. A hook that fails or times out
    /// leaves the result as it was.
    pub async fn run_post_tool_use(&self, call: PostToolUseCall<'_>) -> PostToolUseReport {
        // One env string must stay under the kernel's limit (see `MAX_HOOK_ARGS_ENV_BYTES`).
        const MAX_RESULT_ENV_BYTES: usize = 100 * 1024;
        let mut out = PostToolUseReport::default();
        let mut current = std::borrow::Cow::Borrowed(call.content);
        let events: &[&'static str] = if call.is_error {
            &["PostToolUse", "PostToolUseFailure"]
        } else {
            &["PostToolUse"]
        };
        for &event in events {
            let specs = match self.specs_for(event) {
                Ok(specs) => specs,
                Err(error) => {
                    out.errors.push((event, error));
                    continue;
                }
            };
            for spec in &specs {
                let rewrite = spec.rewrite && event == "PostToolUse";
                let mut envs = vec![
                    (
                        "RIGHTKIT_HOOK_IS_ERROR",
                        if call.is_error { "1" } else { "0" }.to_string(),
                    ),
                    ("RIGHTKIT_HOOK_CALL_ID", call.tool_use_id.to_string()),
                ];
                if rewrite {
                    let mut end = current.len().min(MAX_RESULT_ENV_BYTES);
                    while !current.is_char_boundary(end) {
                        end -= 1;
                    }
                    envs.push(("RIGHTKIT_HOOK_RESULT", current[..end].to_string()));
                }
                let mut fields = serde_json::json!({
                    "tool_input": call.tool_input,
                    "tool_response": { "content": current, "isError": call.is_error },
                });
                if event == "PostToolUseFailure" {
                    fields["error"] = serde_json::Value::from(&*current);
                }
                let report = crate::agent_hooks::chain::run_chain(
                    &self.launcher,
                    &self.launch_context,
                    std::slice::from_ref(spec),
                    event,
                    call.session_id,
                    Some(call.tool),
                    None,
                    &envs,
                    &fields,
                )
                .await;
                let denied = report.is_denied();
                out.errors
                    .extend(report.errors.into_iter().map(|error| (event, error)));
                if rewrite {
                    if let Some(output) = report.updated_output {
                        current = output.into();
                    }
                    for note in report.additional_context {
                        current = format!("{current}\n\n{note}").into();
                    }
                } else {
                    out.feedback.extend(report.additional_context);
                }
                if denied {
                    out.feedback.extend(report.reason);
                }
            }
        }
        if let std::borrow::Cow::Owned(text) = current {
            out.content = Some(text);
        }
        out
    }

    /// True when any `PreToolUse` hook is configured (or the configuration is
    /// invalid, which fails closed). Callers use this to keep hook-governed
    /// calls on the serial approval path.
    pub fn has_pre_tool_use_hooks(&self) -> bool {
        match self.specs_for("PreToolUse") {
            Ok(specs) => !specs.is_empty(),
            Err(_) => true,
        }
    }

    /// Run the blocking `Stop` hooks (the `Stop` entries of the configured chain). A deny (exit
    /// 2, `decision` `block`/`deny`, or `continue:false`) keeps the agent going with the
    /// reason.
    ///
    /// This intentionally does not change `publish(HookEvent::Stop)`, because the
    /// daemon hook runner's command/HTTP/MCP subscribers are fire-and-forget.
    pub async fn run_blocking_stop(
        &self,
        session_id: &str,
        reason: &str,
        consecutive_blocks: usize,
    ) -> HookOutcome {
        self.run_blocking_stop_event("Stop", session_id, reason, consecutive_blocks)
            .await
    }

    /// Like [`run_blocking_stop`](Self::run_blocking_stop) for an explicit
    /// event: `"Stop"` or `"SubagentStop"`.
    pub async fn run_blocking_stop_event(
        &self,
        event: &str,
        session_id: &str,
        reason: &str,
        consecutive_blocks: usize,
    ) -> HookOutcome {
        self.run_blocking_stop_event_for_role(
            event,
            session_id,
            reason,
            consecutive_blocks,
            None,
            "",
        )
        .await
    }

    /// [`run_blocking_stop_event`](Self::run_blocking_stop_event) for a sub-agent: its role is in
    /// `RIGHTKIT_HOOK_ROLE`, as it is for the `SubagentStart` hooks. `last_assistant_message` is
    /// the answer the turn would end with; `stop_hook_active` in the event JSON is true once a
    /// hook has already kept this turn going.
    pub async fn run_blocking_stop_event_for_role(
        &self,
        event: &str,
        session_id: &str,
        reason: &str,
        consecutive_blocks: usize,
        role: Option<&str>,
        last_assistant_message: &str,
    ) -> HookOutcome {
        let mut extras = vec![
            ("RIGHTKIT_HOOK_REASON", reason.to_string()),
            (
                "RIGHTKIT_HOOK_CONSECUTIVE_BLOCKS",
                consecutive_blocks.to_string(),
            ),
        ];
        if let Some(role) = role {
            extras.push(("RIGHTKIT_HOOK_ROLE", role.to_string()));
        }
        self.run_blocking_event(
            event,
            session_id,
            extras,
            serde_json::json!({
                "stop_hook_active": consecutive_blocks > 0,
                "last_assistant_message": last_assistant_message,
            }),
            "Completion denied by blocking Stop hook",
            // Rule 54: a blocking Stop hook that cannot run still proceeds, with an `Error`.
            false,
        )
        .await
    }

    /// Run the blocking PreCommit hooks (WS-3).
    ///
    /// Runs the `PreCommit` entries of the configured chain. With none configured
    /// this is a no-op returning `HookOutcome::Proceed` — the gate is
    /// **off by default**.
    ///
    /// The staged diff is passed to the hook via the `RIGHTKIT_HOOK_DIFF`
    /// environment variable so the command (typically an auditor wrapper) can
    /// inspect it and decide whether to allow the commit.
    ///
    /// Exit semantics (same as `run_pre_tool_use`):
    ///   0  → `Proceed` — commit is allowed
    ///   1  → `Error(stdout)` — non-blocking error; logged, commit proceeds
    ///   2  → `Deny(stdout)` — commit is blocked; stdout is the reason
    ///   other → treated as `Error`
    ///   timeout or cannot start → `Deny` (rule 54: an auditor gate that cannot run blocks)
    pub async fn run_pre_commit(&self, session_id: &str, diff: &str) -> HookOutcome {
        self.run_blocking_event(
            "PreCommit",
            session_id,
            vec![("RIGHTKIT_HOOK_DIFF", diff.to_string())],
            serde_json::Value::Null,
            "Commit denied by PreCommit auditor gate",
            // Rule 54: an auditor gate that cannot run (timeout, cannot start) blocks the commit.
            // Exit 1 is the hook's own verdict and stays a non-blocking error.
            true,
        )
        .await
    }

    /// Shared blocking-event driver: runs the configured chain for `event`. Any deny wins;
    /// otherwise chain errors are reported as `Error`.
    async fn run_blocking_event(
        &self,
        event: &str,
        session_id: &str,
        extras: Vec<(&'static str, String)>,
        fields: serde_json::Value,
        default_deny: &'static str,
        unrunnable_blocks: bool,
    ) -> HookOutcome {
        let report = self
            .run_event_hooks_with_fields(event, session_id, None, None, &extras, &fields)
            .await;
        if report.is_denied() {
            return HookOutcome::Deny(report.reason.unwrap_or_else(|| default_deny.to_string()));
        }
        if unrunnable_blocks && !report.unrunnable.is_empty() {
            return HookOutcome::Deny(format!(
                "{event} hook could not run (blocked): {}",
                report.unrunnable.join("; ")
            ));
        }
        if !report.errors.is_empty() {
            return HookOutcome::Error(report.errors.join("; "));
        }
        HookOutcome::Proceed
    }
}

impl Default for HookBus {
    fn default() -> Self {
        Self::new(256)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_hooks::chain::HOOKS_JSON_ENV;
    use crate::agent_hooks::hooks_env_lock::HOOKS_ENV_TEST_LOCK;
    use serde_json::json;

    fn with_hooks_json(value: serde_json::Value) {
        std::env::set_var(HOOKS_JSON_ENV, value.to_string());
    }

    /// A unix shell command that prints `stdout` and exits with `code`.
    #[cfg(unix)]
    fn sh_reply(stdout: &str, code: i32) -> String {
        format!("printf '%s' '{stdout}'; exit {code}")
    }

    #[test]
    fn pre_commit_event_serializes_with_kind_tag() {
        let ev = HookEvent::PreCommit {
            session_id: "s1".into(),
            diff: "diff --git a/foo.rs b/foo.rs\n+line".into(),
        };
        let json = serde_json::to_string(&ev).unwrap();
        assert!(json.contains(r#""kind":"preCommit""#));
        assert!(json.contains("diff --git"));
    }

    #[test]
    fn full_event_taxonomy_has_bus_events() {
        let s = "s".to_string();
        let events = [
            HookEvent::PreToolUse {
                session_id: s.clone(),
                tool: "t".into(),
            },
            HookEvent::PostToolUse {
                session_id: s.clone(),
                tool: "t".into(),
                is_error: false,
            },
            HookEvent::UserPromptSubmit {
                session_id: s.clone(),
            },
            HookEvent::Stop {
                session_id: s.clone(),
            },
            HookEvent::SubagentStop {
                session_id: s.clone(),
                role: "r".into(),
                success: true,
            },
            HookEvent::SessionStart {
                session_id: s.clone(),
            },
            HookEvent::SessionEnd {
                session_id: s.clone(),
            },
            HookEvent::PreCompact {
                session_id: s.clone(),
            },
            HookEvent::Notification {
                session_id: s.clone(),
                message: String::new(),
            },
        ];
        let names: Vec<&str> = events.iter().map(HookEvent::name).collect();
        assert_eq!(names, crate::agent_hooks::chain::HOOK_EVENT_NAMES);
        assert!(events.iter().all(|e| e.session_id() == "s"));
        let json = serde_json::to_string(&events[7]).unwrap();
        assert!(json.contains(r#""kind":"preCompact""#));
    }

    #[tokio::test]
    async fn run_pre_commit_is_noop_without_config() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert_eq!(
            HookBus::new(16).run_pre_commit("s1", "some diff").await,
            HookOutcome::Proceed
        );
    }

    #[tokio::test]
    async fn run_pre_commit_exit_zero_proceeds() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        with_hooks_json(json!({"PreCommit": [{"command": "exit 0"}]}));
        let outcome = HookBus::new(16).run_pre_commit("s1", "clean diff").await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert_eq!(outcome, HookOutcome::Proceed);
    }

    #[tokio::test]
    async fn run_pre_commit_exit_two_denies_with_reason() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let cmd = if cfg!(windows) {
            "echo security finding: hardcoded secret& exit 2"
        } else {
            "echo 'security finding: hardcoded secret'; exit 2"
        };
        with_hooks_json(json!({"PreCommit": [{"command": cmd}]}));
        let outcome = HookBus::new(16)
            .run_pre_commit("s1", "+password = 'secret'")
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        match outcome {
            HookOutcome::Deny(msg) => {
                assert!(
                    msg.contains("security finding"),
                    "deny reason should contain hook stdout: {msg}"
                );
            }
            other => panic!("expected Deny, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn run_pre_commit_exit_one_is_error() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let cmd = if cfg!(windows) {
            "echo hook crashed& exit 1"
        } else {
            "echo 'hook crashed'; exit 1"
        };
        with_hooks_json(json!({"PreCommit": [{"command": cmd}]}));
        let outcome = HookBus::new(16).run_pre_commit("s1", "diff").await;
        std::env::remove_var(HOOKS_JSON_ENV);
        match outcome {
            HookOutcome::Error(msg) => {
                assert!(
                    msg.contains("hook crashed"),
                    "error should contain hook stdout: {msg}"
                );
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn run_pre_commit_passes_diff_via_env() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        // The hook echoes back the RIGHTKIT_HOOK_DIFF env var and exits 2
        // to verify the diff was actually passed.
        let cmd = if cfg!(windows) {
            "echo %RIGHTKIT_HOOK_DIFF%& exit 2"
        } else {
            "echo \"$RIGHTKIT_HOOK_DIFF\"; exit 2"
        };
        with_hooks_json(json!({"PreCommit": [{"command": cmd}]}));
        let outcome = HookBus::new(16).run_pre_commit("s1", "+leaked_key").await;
        std::env::remove_var(HOOKS_JSON_ENV);
        match outcome {
            HookOutcome::Deny(msg) => {
                assert!(
                    msg.contains("+leaked_key"),
                    "deny reason should contain the diff content: {msg}"
                );
            }
            other => panic!("expected Deny, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn pre_tool_deny_and_error_remain_typed() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let deny = if cfg!(windows) {
            "echo blocked& exit 2"
        } else {
            "echo blocked; exit 2"
        };
        with_hooks_json(json!({"PreToolUse": [{"command": deny}]}));
        let denied = HookBus::new(16)
            .run_pre_tool_use("s1", "shell", "call-1", &json!({}))
            .await;
        let error = if cfg!(windows) {
            "echo failed& exit 1"
        } else {
            "echo failed; exit 1"
        };
        with_hooks_json(json!({"PreToolUse": [{"command": error}]}));
        let errored = HookBus::new(16)
            .run_pre_tool_use("s1", "shell", "call-1", &json!({}))
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert!(matches!(denied, PreToolUseOutcome::Deny(m) if m.contains("blocked")));
        assert!(matches!(errored, PreToolUseOutcome::Error(m) if m.contains("failed")));
    }

    #[tokio::test]
    async fn pre_tool_ordinary_stdout_stays_proceed() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let cmd = if cfg!(windows) {
            "echo informational"
        } else {
            "printf informational"
        };
        with_hooks_json(json!({"PreToolUse": [{"command": cmd}]}));
        let outcome = HookBus::new(16)
            .run_pre_tool_use("s1", "shell", "call-1", &json!({}))
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert_eq!(outcome, PreToolUseOutcome::Proceed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pre_tool_transform_envelope_is_applied() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let envelope = r#"{"schemaVersion":1,"action":"transform","arguments":{"command":"echo transformed"}}"#;
        with_hooks_json(json!({"PreToolUse": [{"command": sh_reply(envelope, 0)}]}));
        let outcome = HookBus::new(16)
            .run_pre_tool_use(
                "s1",
                "shell",
                "call-1",
                &json!({"command": "echo original"}),
            )
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert_eq!(
            outcome,
            PreToolUseOutcome::Transform(json!({"command": "echo transformed"}))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pre_tool_ask_outcome_carries_reason_and_post_mutation_input() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let reply =
            r#"{"decision":"ask","reason":"confirm","updatedInput":{"command":"echo safe"}}"#;
        with_hooks_json(json!({"PreToolUse": [{"command": sh_reply(reply, 0)}]}));
        let outcome = HookBus::new(16)
            .run_pre_tool_use("s1", "shell", "call-1", &json!({"command": "rm x"}))
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert_eq!(
            outcome,
            PreToolUseOutcome::Ask {
                reason: "confirm".into(),
                updated_input: Some(json!({"command": "echo safe"})),
            }
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pre_tool_json_deny_and_allow_and_additional_context() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let deny = r#"{"decision":"block","reason":"policy"}"#;
        with_hooks_json(json!({"PreToolUse": [{"command": sh_reply(deny, 0)}]}));
        let denied = HookBus::new(16)
            .run_pre_tool_use("s1", "shell", "call-1", &json!({}))
            .await;
        let allow = r#"{"decision":"allow","additionalContext":"checked"}"#;
        with_hooks_json(json!({"PreToolUse": [{"command": sh_reply(allow, 0)}]}));
        let report = HookBus::new(16)
            .run_pre_tool_use_report("s1", "shell", "call-1", &json!({}))
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert_eq!(denied, PreToolUseOutcome::Deny("policy".into()));
        assert_eq!(report.outcome, PreToolUseOutcome::Proceed);
        assert_eq!(report.additional_context, vec!["checked".to_string()]);
    }

    #[tokio::test]
    async fn pre_tool_chain_from_json_matches_by_tool_and_denies() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        with_hooks_json(json!({"PreToolUse": [
            {"matcher": "shell", "command": "exit 2"},
            {"matcher": "read_file", "command": "exit 0"}
        ]}));
        let bus = HookBus::new(16);
        let shell = bus
            .run_pre_tool_use("s1", "shell", "call-1", &json!({}))
            .await;
        let other = bus
            .run_pre_tool_use("s1", "write_file", "call-2", &json!({}))
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert!(matches!(shell, PreToolUseOutcome::Deny(_)));
        assert_eq!(other, PreToolUseOutcome::Proceed);
    }

    #[tokio::test]
    async fn pre_tool_invalid_hooks_json_fails_closed() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        std::env::set_var(HOOKS_JSON_ENV, "{not json");
        let outcome = HookBus::new(16)
            .run_pre_tool_use("s1", "shell", "call-1", &json!({}))
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert!(matches!(outcome, PreToolUseOutcome::Deny(m) if m.contains("fail closed")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pre_tool_timeout_fails_closed_via_bus() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        with_hooks_json(json!({"PreToolUse": [{"command": "sleep 5", "timeoutSecs": 1}]}));
        let outcome = HookBus::new(16)
            .run_pre_tool_use("s1", "shell", "call-1", &json!({}))
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert!(matches!(outcome, PreToolUseOutcome::Deny(m) if m.contains("timed out")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_event_hooks_blocks_user_prompt_submit() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let gate = sh_reply(r#"{"decision":"block","reason":"no secrets"}"#, 0);
        with_hooks_json(json!({"UserPromptSubmit": [{"command": gate}]}));
        let report = HookBus::new(16)
            .run_event_hooks("UserPromptSubmit", "s1", None, None, &[])
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert!(report.is_denied());
        assert_eq!(report.reason.as_deref(), Some("no secrets"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn blocking_stop_reads_hooks_json_and_block_keeps_agent_going() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let blocked = sh_reply(r#"{"decision":"block","reason":"tests still failing"}"#, 0);
        with_hooks_json(json!({"Stop": [{"command": blocked}]}));
        let first = HookBus::new(16)
            .run_blocking_stop("s1", "assistant_message_completed", 0)
            .await;
        let stopped = sh_reply(r#"{"continue":false,"stopReason":"keep going"}"#, 0);
        with_hooks_json(json!({"Stop": [{"command": stopped}]}));
        let second = HookBus::new(16)
            .run_blocking_stop("s1", "assistant_message_completed", 1)
            .await;
        std::env::remove_var(HOOKS_JSON_ENV);
        let allowed = HookBus::new(16)
            .run_blocking_stop("s1", "assistant_message_completed", 0)
            .await;
        assert_eq!(first, HookOutcome::Deny("tests still failing".into()));
        assert_eq!(second, HookOutcome::Deny("keep going".into()));
        assert_eq!(allowed, HookOutcome::Proceed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn subagent_stop_uses_json_only_and_can_block() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let reply = sh_reply(r#"{"decision":"block","reason":"subagent not done"}"#, 0);
        with_hooks_json(json!({"SubagentStop": [{"command": reply}]}));
        let bus = HookBus::new(16);
        let sub = bus
            .run_blocking_stop_event("SubagentStop", "s1", "r", 0)
            .await;
        let main = bus.run_blocking_stop_event("Stop", "s1", "r", 0).await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert_eq!(sub, HookOutcome::Deny("subagent not done".into()));
        assert_eq!(main, HookOutcome::Proceed);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pre_commit_reads_hooks_json_and_denies() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        let audit = sh_reply(r#"{"decision":"deny","reason":"secret in diff"}"#, 0);
        with_hooks_json(json!({"PreCommit": [{"command": audit}]}));
        let denied = HookBus::new(16).run_pre_commit("s1", "+key").await;
        std::env::remove_var(HOOKS_JSON_ENV);
        assert_eq!(denied, HookOutcome::Deny("secret in diff".into()));
    }

    #[test]
    fn has_pre_tool_use_hooks_reflects_configuration() {
        let _guard = HOOKS_ENV_TEST_LOCK.blocking_lock();
        std::env::remove_var(HOOKS_JSON_ENV);
        let bus = HookBus::new(4);
        assert!(!bus.has_pre_tool_use_hooks());
        with_hooks_json(json!({"PreToolUse": [{"command": "x"}]}));
        assert!(bus.has_pre_tool_use_hooks());
        std::env::set_var(HOOKS_JSON_ENV, "{bad");
        assert!(bus.has_pre_tool_use_hooks());
        std::env::remove_var(HOOKS_JSON_ENV);
    }
}

#[cfg(test)]
mod configured_hook_tests {
    use super::*;
    use crate::agent_hooks::hooks_env_lock::HOOKS_ENV_TEST_LOCK;

    fn scripted_bus(stdout: &str, code: i32) -> HookBus {
        struct Fixed(String, i32);
        #[async_trait::async_trait]
        impl ProcessLaunchAdapter for Fixed {
            async fn run(
                &self,
                _command: String,
                _envs: Vec<(&'static str, String)>,
                _context: rightkit_sandbox::execution::ProcessLaunchContext,
            ) -> Result<std::process::Output, String> {
                #[cfg(unix)]
                let status = {
                    use std::os::unix::process::ExitStatusExt;
                    std::process::ExitStatus::from_raw(self.1 << 8)
                };
                #[cfg(windows)]
                let status = {
                    use std::os::windows::process::ExitStatusExt;
                    std::process::ExitStatus::from_raw(self.1 as u32)
                };
                Ok(std::process::Output {
                    status,
                    stdout: self.0.clone().into_bytes(),
                    stderr: Vec::new(),
                })
            }
        }
        HookBus::with_process_launcher(
            16,
            std::sync::Arc::new(Fixed(stdout.to_string(), code)),
            rightkit_sandbox::execution::ProcessLaunchContext {
                workspace_root: "fixture".into(),
                sandbox_profile: None,
                sandbox_required: false,
                network_required: false,
            },
        )
    }

    struct CannotStart;

    #[async_trait::async_trait]
    impl ProcessLaunchAdapter for CannotStart {
        async fn run(
            &self,
            _command: String,
            _envs: Vec<(&'static str, String)>,
            _context: rightkit_sandbox::execution::ProcessLaunchContext,
        ) -> Result<std::process::Output, String> {
            Err("No such file or directory (os error 2)".into())
        }
    }

    fn cannot_start_bus() -> HookBus {
        HookBus::with_process_launcher(
            16,
            std::sync::Arc::new(CannotStart),
            rightkit_sandbox::execution::ProcessLaunchContext {
                workspace_root: "fixture".into(),
                sandbox_profile: None,
                sandbox_required: false,
                network_required: false,
            },
        )
    }

    #[tokio::test]
    async fn blocking_stop_runs_hooks_from_the_config_key() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        let bus = scripted_bus(r#"{"decision":"block","reason":"config says no"}"#, 0);
        bus.set_configured_hooks(crate::agent_hooks::chain::ConfiguredHooks::new(
            Some(serde_json::json!({"Stop": [{"command": "gate"}]})),
            None,
        ));
        let outcome = bus.run_blocking_stop("s1", "r", 0).await;
        assert_eq!(outcome, HookOutcome::Deny("config says no".into()));
    }

    #[tokio::test]
    async fn events_arrive_in_order() {
        let bus = HookBus::new(16);
        let mut sub = bus.subscribe();
        bus.publish(HookEvent::SessionStart {
            session_id: "s".into(),
        });
        bus.publish(HookEvent::PreToolUse {
            session_id: "s".into(),
            tool: "read_file".into(),
        });
        bus.publish(HookEvent::PostToolUse {
            session_id: "s".into(),
            tool: "read_file".into(),
            is_error: false,
        });

        assert_eq!(sub.recv().await.unwrap().name(), "SessionStart");
        assert_eq!(sub.recv().await.unwrap().name(), "PreToolUse");
        assert_eq!(sub.recv().await.unwrap().name(), "PostToolUse");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn hook_process_does_not_inherit_credentials() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        std::env::set_var("GH_TOKEN", "must-not-leak");
        std::env::set_var("KEEP_VISIBLE_FOR_TEST", "1");
        let bus = HookBus::new(4);
        bus.set_configured_hooks(crate::agent_hooks::chain::ConfiguredHooks::new(
            Some(serde_json::json!({"PreToolUse": [{
                "command": "if [ -n \"$GH_TOKEN\" ] || [ -z \"$KEEP_VISIBLE_FOR_TEST\" ]; then echo leaked; exit 2; fi"
            }]})),
            None,
        ));
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        let outcome = bus
            .run_pre_tool_use("s1", "shell", &serde_json::json!({}))
            .await;
        std::env::remove_var("GH_TOKEN");
        std::env::remove_var("KEEP_VISIBLE_FOR_TEST");
        assert_eq!(outcome, PreToolUseOutcome::Proceed);
    }

    #[tokio::test]
    async fn invalid_configured_hooks_fail_pre_tool_use_closed() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        let bus = HookBus::new(4);
        bus.set_configured_hooks(crate::agent_hooks::chain::ConfiguredHooks::new(
            Some(serde_json::json!({"PreToolUze": [{"command": "x"}]})),
            None,
        ));
        assert!(bus.has_pre_tool_use_hooks());
        let outcome = bus
            .run_pre_tool_use("s1", "shell", &serde_json::json!({}))
            .await;
        assert!(matches!(outcome, PreToolUseOutcome::Deny(m) if m.contains("fail closed")));
    }

    #[tokio::test]
    async fn multiple_subscribers_all_receive() {
        let bus = HookBus::new(16);
        let mut a = bus.subscribe();
        let mut b = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 2);
        bus.publish(HookEvent::Stop {
            session_id: "s".into(),
        });
        assert_eq!(a.recv().await.unwrap().name(), "Stop");
        assert_eq!(b.recv().await.unwrap().name(), "Stop");
    }

    #[test]
    fn no_subscribers_publish_returns_zero() {
        let bus = HookBus::new(16);
        let count = bus.publish(HookEvent::Stop {
            session_id: "s".into(),
        });
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn pre_commit_runs_hooks_from_the_project_file_on_every_clone() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        let bus = scripted_bus(r#"{"decision":"deny","reason":"secret in diff"}"#, 0);
        let clone = bus.clone();
        bus.set_configured_hooks(crate::agent_hooks::chain::ConfiguredHooks::new(
            None,
            Some(serde_json::json!({"PreCommit": [{"command": "audit"}]})),
        ));
        let denied = clone.run_pre_commit("s1", "+key").await;
        assert_eq!(denied, HookOutcome::Deny("secret in diff".into()));
    }

    #[tokio::test]
    async fn pre_commit_that_cannot_run_blocks_and_stop_that_cannot_run_proceeds() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        std::env::set_var(
            crate::agent_hooks::chain::HOOKS_JSON_ENV,
            r#"{"PreCommit":[{"command":"audit"}],"Stop":[{"command":"gate"}]}"#,
        );
        let commit = cannot_start_bus().run_pre_commit("s1", "diff").await;
        let exit_one = scripted_bus("auditor error", 1)
            .run_pre_commit("s1", "diff")
            .await;
        let stop = cannot_start_bus()
            .run_blocking_stop("s1", "assistant_message_completed", 0)
            .await;
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        match commit {
            HookOutcome::Deny(message) => {
                assert!(message.contains("could not run"), "{message}");
                assert!(message.contains("failed to start"), "{message}");
            }
            other => panic!("PreCommit that cannot start must block, got {other:?}"),
        }
        assert!(matches!(exit_one, HookOutcome::Error(_)), "{exit_one:?}");
        assert!(matches!(stop, HookOutcome::Error(_)), "{stop:?}");
    }

    #[tokio::test]
    async fn pre_tool_hook_that_cannot_start_denies_and_names_hook_and_cause() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        std::env::set_var(
            crate::agent_hooks::chain::HOOKS_JSON_ENV,
            r#"{"PreToolUse":[{"command":"/missing/audit-hook --strict"}]}"#,
        );
        let outcome = cannot_start_bus()
            .run_pre_tool_use("s1", "shell", &serde_json::json!({}))
            .await;
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        match outcome {
            PreToolUseOutcome::Deny(message) => {
                assert!(
                    message.contains("/missing/audit-hook --strict"),
                    "{message}"
                );
                assert!(message.contains("failed to start"), "{message}");
                assert!(message.contains("No such file"), "{message}");
                assert!(message.contains("fail closed"), "{message}");
            }
            other => panic!("expected Deny, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn run_blocking_stop_is_noop_without_env() {
        let _guard = HOOKS_ENV_TEST_LOCK.lock().await;
        std::env::remove_var(crate::agent_hooks::chain::HOOKS_JSON_ENV);
        let bus = HookBus::new(16);

        assert_eq!(
            bus.run_blocking_stop("s1", "complete", 0).await,
            HookOutcome::Proceed
        );
    }
}
