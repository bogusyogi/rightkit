//! Claude Code launch and stream adapter over `rightkit-agents` (`claude` feature).
//!
//! RightKit owns the argv builder (`build_args_with`), the `stream-json` line parser
//! (`StreamParser`, fail-closed on unknown required messages), the control and permission frames
//! and the typed init, result and rate-limit payloads. What stays here is the host app's own model:
//! the MCP gateway lockdown flags, the account/credential environment, the run flags and the
//! mapping of RightKit's `AgentEvent`s onto the host app's durable `NormalizedEvent` (stable event
//! keys, source offsets, `DriverHostError`).
use crate::claude as rk;
use crate::driver_host::cli_runtime::account_identity::is_default_claude_home;
use crate::driver_host::host_names;
use crate::driver_host::host_options;
use crate::driver_host::{
    event_key, invalid, stable_event_key, DriverHostError, DriverKind, LaunchSpec, NormalizedEvent,
    NormalizedEventKind,
};
use crate::event::{
    AgentEvent, ParseError, RateLimitInfo, ResultSummary, SessionInit, SessionNotice,
    TurnFailureReason, UnknownPolicy,
};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeLaunchOptions {
    pub executable: PathBuf,
    pub cwd: PathBuf,
    pub mcp_config: String,
    pub session_id: Option<String>,
    pub resume_session_id: Option<String>,
    /// Optional caller-selected model: an alias (`sonnet`, `opus`, `haiku`, `fable`) or a full
    /// model name, appended as `--model <id>` per the Claude Code CLI reference. Validated by
    /// RightKit's argv builder before it is interpolated into the argv.
    pub model: Option<String>,
}

impl ClaudeLaunchOptions {
    pub fn launch_spec(&self) -> Result<LaunchSpec, DriverHostError> {
        self.launch_spec_with(&ClaudeLaunchExtras::default())
    }

    /// [`Self::launch_spec`] plus the optional session-fork and run-limit flags. With default
    /// extras the argv is identical to `launch_spec`.
    ///
    /// The argv is `crate::claude::build_args_with`, locked down for a host app run:
    /// every native tool is disabled (`--tools ""`), only the host's MCP server's tools are
    /// allowed (`--allowedTools` takes [`host_names::mcp_tool_scope`], `mcp__rightkit` for the
    /// default host and `mcp__coderight` for the host `CODERIGHT`), the run-scoped policy
    /// ([`host_names::run_scoped_policy`]) is appended, and the strict MCP config below is the
    /// only MCP configuration the CLI may load.
    ///
    /// `env_remove` carries [`host_names::forbidden_byok_env_vars`] and, when the host turned on
    /// `rightkit_agent_coding_tools::shell::set_strip_parent_claude_session_env`, the variables
    /// of a parent Claude Code session ([`CLAUDE_HOST_SESSION_ENV`]).
    pub fn launch_spec_with(
        &self,
        extras: &ClaudeLaunchExtras,
    ) -> Result<LaunchSpec, DriverHostError> {
        let options = rk::ClaudeOptions {
            model: self.model.clone(),
            resume_session_id: self.resume_session_id.clone(),
            session_id: self.session_id.clone(),
            allowed_tools: vec![host_names::mcp_tool_scope()],
            permission_mode: extras.permission_mode.clone(),
            max_budget_usd: extras.max_budget_usd,
            append_system_prompt: Some(host_names::run_scoped_policy()),
            include_partial_messages: true,
            ..rk::ClaudeOptions::default()
        };
        let rk_extras = rk::ClaudeExtras {
            tools: Some(Vec::new()),
            no_chrome: true,
            fork_session: extras.fork_session,
            resume_session_at: extras.resume_session_at.clone(),
            max_turns: extras.max_turns,
            fallback_model: extras.fallback_model.clone(),
            effort: extras.effort.clone(),
            max_thinking_tokens: extras.max_thinking_tokens,
            setting_sources: extras.setting_sources.clone(),
            continue_session: extras.continue_session,
            plugin_dirs: extras.plugin_dirs.clone(),
            json_schema: extras.json_schema.clone(),
            thinking_display: extras.thinking_display.clone(),
            file_checkpointing: extras.file_checkpointing,
            agents: extras.agents.clone(),
            agent: extras.agent.clone(),
            betas: extras.betas.clone(),
            sandbox: extras.sandbox.clone(),
            no_session_persistence: extras.no_session_persistence,
            task_budget: extras.task_budget,
            debug: extras.debug,
            debug_file: extras.debug_file.clone(),
            ..rk::ClaudeExtras::default()
        };
        let mut args = rk::build_args_with(&options, &rk_extras)
            .map_err(|reason| invalid(DriverKind::Claude, reason))?;
        // RightKit's builder has no MCP-config field: the host app's gateway config is the only
        // MCP configuration the CLI loads.
        args.extend([
            "--strict-mcp-config".to_string(),
            "--mcp-config".to_string(),
            self.mcp_config.clone(),
        ]);
        Ok(LaunchSpec {
            program: self.executable.clone(),
            args,
            env: extras
                .file_checkpointing
                .then(|| (rk::FILE_CHECKPOINTING_VAR.to_string(), "true".to_string()))
                .into_iter()
                .collect(),
            env_remove: env_remove_names(),
            cwd: self.cwd.clone(),
        })
    }
}

/// Variables a Claude Code session exports to the programs it starts; a launch removes them when
/// the host turned on `rightkit_agent_coding_tools::shell::set_strip_parent_claude_session_env`.
/// One list for every launch path: see `rightkit_agent_coding_tools::process_launch`.
pub use rightkit_agent_coding_tools::process_launch::CLAUDE_HOST_SESSION_ENV;

/// The names a Claude launch removes from the child's environment.
fn env_remove_names() -> std::collections::BTreeSet<String> {
    let mut names: std::collections::BTreeSet<String> =
        host_names::forbidden_byok_env_vars().into_iter().collect();
    if rightkit_agent_coding_tools::shell::strip_parent_claude_session_env() {
        names.extend(
            CLAUDE_HOST_SESSION_ENV
                .iter()
                .map(|name| (*name).to_string()),
        );
    }
    names
}

/// Optional launch flags beyond the frozen baseline argv (issues #331 and #339). Every field
/// defaults to "not set", which emits nothing, so existing launches are unchanged.
///
/// Mapping (Claude Code CLI reference):
/// - `fork_session` -> `--fork-session` (resume into a new session id; needs a resume id)
/// - `resume_session_at` -> `--resume-session-at <message uuid>` (needs a resume id)
/// - `max_turns` -> `--max-turns`
/// - `max_budget_usd` -> `--max-budget-usd`
/// - `permission_mode` -> `--permission-mode` (`bypassPermissions` is refused)
/// - `fallback_model` -> `--fallback-model` (must differ from the main model)
/// - `effort` -> `--effort`
/// - `max_thinking_tokens` -> `--max-thinking-tokens`
/// - `setting_sources` -> `--setting-sources`
/// - `continue_session` -> `--continue` (excludes a session or resume id)
/// - `plugin_dirs` -> `--plugin-dir`, once per entry
/// - `json_schema` -> `--json-schema`
/// - `thinking_display` -> `--thinking-display`
/// - `file_checkpointing` -> the [`rk::FILE_CHECKPOINTING_VAR`] environment variable
/// - `agents`, `agent`, `betas`, `no_session_persistence`, `task_budget`, `debug`,
///   `debug_file` -> the flags of the same names
/// - `sandbox` -> `--settings {"sandbox": ...}`
///
/// `ClaudeRunFlags::apply` also writes `--max-turns`/`--max-budget-usd`; it replaces an existing
/// value instead of emitting a second flag, so the two can be combined with the run flag winning.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClaudeLaunchExtras {
    pub fork_session: bool,
    pub resume_session_at: Option<String>,
    pub max_turns: Option<u32>,
    pub max_budget_usd: Option<f64>,
    pub permission_mode: Option<String>,
    pub fallback_model: Option<String>,
    pub effort: Option<String>,
    pub max_thinking_tokens: Option<u32>,
    pub setting_sources: Option<Vec<String>>,
    pub continue_session: bool,
    pub plugin_dirs: Vec<String>,
    pub json_schema: Option<String>,
    pub thinking_display: Option<String>,
    pub file_checkpointing: bool,
    pub agents: Option<String>,
    pub agent: Option<String>,
    pub betas: Vec<String>,
    pub sandbox: Option<String>,
    pub no_session_persistence: bool,
    pub task_budget: Option<u64>,
    pub debug: bool,
    pub debug_file: Option<String>,
}

/// Set `flag value` in argv, replacing the value when the flag is already present.
fn set_flag_value(args: &mut Vec<String>, flag: &str, value: String) {
    if let Some(index) = args.iter().position(|arg| arg == flag) {
        if let Some(existing) = args.get_mut(index + 1) {
            *existing = value;
            return;
        }
    }
    args.extend([flag.to_string(), value]);
}

/// Per-run host app run flags forwarded to the Claude Code CLI's own flags.
///
/// Mapping (Claude Code CLI reference, <https://code.claude.com/docs/en/cli-reference>):
/// `--max-turns`, `--max-budget-usd` (print mode only), `--system-prompt`,
/// `--system-prompt-file`, `--append-system-prompt`, `--append-system-prompt-file`,
/// `--mcp-config` (extra servers; the host app gateway config and
/// `--strict-mcp-config` stay in force) and `--add-dir`.
///
/// The run-scoped policy ([`host_names::run_scoped_policy`]) is never dropped: a replacement
/// system prompt is passed through while the policy stays appended, and caller append text is
/// merged into the same `--append-system-prompt` value rather than emitted as a second flag.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClaudeRunFlags {
    pub max_turns: Option<u32>,
    pub max_budget_usd: Option<f64>,
    pub system_prompt: Option<String>,
    pub system_prompt_file: Option<String>,
    pub append_system_prompt: Option<String>,
    pub append_system_prompt_file: Option<String>,
    /// File path or inline JSON, as accepted by `claude --mcp-config`.
    pub mcp_config: Option<String>,
    pub add_dirs: Vec<String>,
}

impl ClaudeRunFlags {
    /// Append the mapped flags to an argv built by [`ClaudeLaunchOptions::launch_spec`].
    pub fn apply(&self, args: &mut Vec<String>) {
        if let Some(turns) = self.max_turns {
            set_flag_value(args, "--max-turns", turns.to_string());
        }
        if let Some(budget) = self.max_budget_usd {
            set_flag_value(args, "--max-budget-usd", budget.to_string());
        }
        if let Some(text) = self.system_prompt.as_ref() {
            args.extend(["--system-prompt".into(), text.clone()]);
        }
        if let Some(path) = self.system_prompt_file.as_ref() {
            args.extend(["--system-prompt-file".into(), path.clone()]);
        }
        if let Some(text) = self.append_system_prompt.as_ref() {
            if let Some(index) = args.iter().position(|arg| arg == "--append-system-prompt") {
                if let Some(value) = args.get_mut(index + 1) {
                    value.push_str("\n\n");
                    value.push_str(text);
                }
            } else {
                args.extend(["--append-system-prompt".into(), text.clone()]);
            }
        }
        if let Some(path) = self.append_system_prompt_file.as_ref() {
            args.extend(["--append-system-prompt-file".into(), path.clone()]);
        }
        if let Some(config) = self.mcp_config.as_ref() {
            args.extend(["--mcp-config".into(), config.clone()]);
        }
        for dir in &self.add_dirs {
            args.extend(["--add-dir".into(), dir.clone()]);
        }
    }
}

/// Which Claude account a launched CLI runs under. Selection is explicit (session or project
/// default); no variant is ever chosen automatically or as a fallback.
#[derive(Clone, PartialEq, Eq)]
pub enum ClaudeAccountLaunch {
    /// A managed subscription profile: the CLI reads its own login from this home.
    Subscription { managed_home: PathBuf },
    /// An API-key account: the key is handed to this one child only.
    ApiKey { key: String },
}

// The key must never reach logs or panic output.
impl std::fmt::Debug for ClaudeAccountLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Subscription { managed_home } => f
                .debug_struct("Subscription")
                .field("managed_home", managed_home)
                .finish(),
            Self::ApiKey { .. } => f
                .debug_struct("ApiKey")
                .field("key", &"<redacted>")
                .finish(),
        }
    }
}

/// Credential variables a selected account must not inherit from the daemon environment.
const CLAUDE_ACCOUNT_STRIPPED_ENV: [&str; 2] = ["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"];

/// Apply the selected account to a Claude launch spec. `None` leaves the default behaviour
/// untouched.
///
/// - subscription: `CLAUDE_CONFIG_DIR` points at the profile's managed home and both ambient
///   credential variables are stripped, so the profile login is the only credential in play.
///   `HOME` is left alone here, on purpose: a managed profile is a folder the host made, so
///   isolation of the vendor's files is its whole point (the persistent harness also pins `HOME`
///   to it), while a linked profile (option [`host_options::set_linked_profiles`]) is a folder
///   the user already had, whose login may live outside it (the macOS keychain,
///   `~/.claude.json`), so the real `HOME` must stay for that lookup to work. With that option
///   on and the home being the default Claude folder (`<home>/.claude`), the variable is
///   removed instead of set, because Claude Code uses that folder when it is unset and setting
///   it would move the CLI's state file and keychain name, so the login the user already has
///   would not be found.
/// - api key: `ANTHROPIC_API_KEY` is set on this spec only (it is never removed-then-inherited)
///   and the ambient OAuth token is stripped.
pub fn apply_claude_account_env(spec: &mut LaunchSpec, account: Option<&ClaudeAccountLaunch>) {
    let Some(account) = account else { return };
    match account {
        ClaudeAccountLaunch::Subscription { managed_home } => {
            for name in CLAUDE_ACCOUNT_STRIPPED_ENV {
                spec.env.remove(name);
                spec.env_remove.insert(name.to_string());
            }
            if host_options::linked_profiles() && is_default_claude_home(managed_home) {
                spec.env.remove("CLAUDE_CONFIG_DIR");
                spec.env_remove.insert("CLAUDE_CONFIG_DIR".into());
            } else {
                spec.env.insert(
                    "CLAUDE_CONFIG_DIR".into(),
                    managed_home.to_string_lossy().into_owned(),
                );
            }
        }
        ClaudeAccountLaunch::ApiKey { key } => {
            spec.env.remove("CLAUDE_CODE_OAUTH_TOKEN");
            spec.env_remove.insert("CLAUDE_CODE_OAUTH_TOKEN".into());
            spec.env_remove.remove("ANTHROPIC_API_KEY");
            spec.env.insert("ANTHROPIC_API_KEY".into(), key.clone());
        }
    }
}

/// Parse one stream line with RightKit's fail-closed `StreamParser`, returning the line's JSON
/// (for the durable event key) and the events RightKit derived from it.
fn parse_events(line: &str) -> Result<(String, Value, Vec<AgentEvent>), DriverHostError> {
    let value: Value = serde_json::from_str(line)
        .map_err(|error| invalid(DriverKind::Claude, error.to_string()))?;
    let message_type = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(DriverKind::Claude, "missing type"))?
        .to_string();
    if host_options::ignore_sdk_housekeeping_messages() {
        if let Some(what) = sdk_message_without_turn_effect(&value, &message_type) {
            eprintln!(
                "{}: Claude {what} (no effect on the turn)",
                host_names::stderr_prefix()
            );
            return Ok((message_type, value, Vec::new()));
        }
    }
    let events = rk::StreamParser::with_policy(UnknownPolicy::FailClosed)
        .parse_line(line)
        .map_err(map_parse_error)?;
    Ok((message_type, value, events))
}

/// Messages the Agent SDK defines (`sdk.d.ts` of `@anthropic-ai/claude-agent-sdk` 0.3.351,
/// Claude Code 2.1.351) that RightKit's fail-closed parser refuses as unknown, and that carry
/// nothing the turn depends on. They are named here one by one so that a message this list does
/// not name is still refused: fail-closed stays the rule for anything not understood. Applied
/// only when the host turned on [`host_options::set_ignore_sdk_housekeeping_messages`].
///
/// - `prompt_suggestion`: a predicted next prompt.
/// - `active_goal`: the state of Claude Code's own `/goal`, which the host does not use.
/// - `auth_status`: sign-in progress; a failed sign-in ends the turn through `result`.
/// - `conversation_reset`: `/clear` and plan-mode exit in Claude Code's own interface.
/// - `system/permission_denied`: a tool call Claude Code denied by itself; the model receives
///   the denial as that call's tool result, which is reported as usual.
/// - `system/mirror_error`: Claude Code's transcript mirror failed to save a batch.
fn sdk_message_without_turn_effect(value: &Value, message_type: &str) -> Option<String> {
    match message_type {
        "prompt_suggestion" | "active_goal" | "auth_status" | "conversation_reset" => {
            Some(message_type.to_string())
        }
        "system" => match value.get("subtype").and_then(Value::as_str) {
            Some(subtype @ ("permission_denied" | "mirror_error")) => {
                Some(format!("system/{subtype}"))
            }
            _ => None,
        },
        _ => None,
    }
}

fn map_parse_error(error: ParseError) -> DriverHostError {
    match error.unknown_required_method() {
        Some(method) => DriverHostError::UnknownRequiredEvent {
            driver: DriverKind::Claude,
            method: method.to_string(),
        },
        None => invalid(DriverKind::Claude, error.to_string()),
    }
}

pub fn parse_claude_stream_line(
    line: &str,
    source_offset: u64,
) -> Result<Option<NormalizedEvent>, DriverHostError> {
    let (message_type, value, events) = parse_events(line)?;
    normalize(&message_type, &value, &events, source_offset)
}

/// Map the events RightKit derived from one line onto the host app's single normalized event.
fn normalize(
    message_type: &str,
    value: &Value,
    events: &[AgentEvent],
    source_offset: u64,
) -> Result<Option<NormalizedEvent>, DriverHostError> {
    let kind = match message_type {
        "system" => {
            let init = events.iter().find_map(|event| match event {
                AgentEvent::SessionInit(init) => Some(init.as_ref()),
                _ => None,
            });
            match init {
                Some(init) => {
                    if init.session_id.is_empty() {
                        return Err(invalid(
                            DriverKind::Claude,
                            "system/init missing session_id",
                        ));
                    }
                    NormalizedEventKind::SessionStarted {
                        vendor_session_id: init.session_id.clone(),
                        init: Some(Box::new(ClaudeSessionInit::from(init))),
                    }
                }
                None if notice_of(events).is_some() => NormalizedEventKind::Notice {
                    notice: notice_of(events).ok_or_else(|| {
                        invalid(DriverKind::Claude, "system notice carried no body")
                    })?,
                },
                None => {
                    // Hooks, status updates and compaction boundaries are bookkeeping; an
                    // unknown subtype RightKit did not refuse is progress or telemetry.
                    if events
                        .iter()
                        .any(|event| matches!(event, AgentEvent::Unknown { .. }))
                    {
                        let subtype = value.get("subtype").and_then(Value::as_str).unwrap_or("");
                        eprintln!(
                            "{}: ignoring Claude system/{subtype} (progress or telemetry)",
                            host_names::stderr_prefix()
                        );
                    }
                    return Ok(None);
                }
            }
        }
        "stream_event" => match stream_event_kind(value, events) {
            Some(kind) => kind,
            None => return Ok(None),
        },
        "assistant" => match tool_uses_of(events)?.into_iter().next() {
            Some(tool) => NormalizedEventKind::ToolCallStarted {
                call_id: tool.call_id,
                tool_name: tool.tool_name,
                arguments: tool.arguments,
            },
            None if is_thinking_only(events) => NormalizedEventKind::ThinkingCompleted {
                text: thinking_of(events),
            },
            None => NormalizedEventKind::AssistantCompleted {
                text: events
                    .iter()
                    .filter_map(|event| match event {
                        AgentEvent::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(""),
            },
        },
        "control_cancel_request" => match value.get("request_id").and_then(Value::as_str) {
            Some(request_id) if !request_id.is_empty() => NormalizedEventKind::ApprovalWithdrawn {
                request_id: request_id.to_string(),
            },
            _ => return Ok(None),
        },
        "user" => {
            let result = events.iter().find_map(|event| match event {
                AgentEvent::ToolResultContent {
                    id,
                    is_error,
                    content,
                    ..
                } => Some((id, *is_error, content)),
                _ => None,
            });
            let Some((id, is_error, content)) = result else {
                return Ok(None);
            };
            if id.is_empty() {
                return Err(invalid(
                    DriverKind::Claude,
                    "tool_result missing tool_use_id",
                ));
            }
            NormalizedEventKind::ToolResult {
                call_id: id.clone(),
                is_error,
                content: Value::String(content.clone()),
            }
        }
        "result" => {
            let summary = result_summary(events)
                .ok_or_else(|| invalid(DriverKind::Claude, "result message carried no summary"))?;
            result_kind(summary)
        }
        // `rate_limit_event` carries no account identity; the typed event leaves `account` unset
        // for the caller that owns the managed profile to stamp (`stamp_account`).
        "rate_limit_event" => {
            let info = events
                .iter()
                .find_map(|event| match event {
                    AgentEvent::RateLimit(info) => Some(info.as_ref()),
                    _ => None,
                })
                .ok_or_else(|| invalid(DriverKind::Claude, "rate_limit_event carried no info"))?;
            if info.status.is_empty() {
                return Err(invalid(
                    DriverKind::Claude,
                    "rate_limit_info missing status",
                ));
            }
            NormalizedEventKind::RateLimit {
                account: None,
                status: info.status.clone(),
                rate_limit_type: info.rate_limit_type.clone(),
                resets_at: info.resets_at,
                utilization: info.utilization,
                overage_status: info.overage_status.clone(),
                error_code: info.error_code.clone(),
                details: has_newer_fields(info).then(|| Box::new(info.clone())),
            }
        }
        // Replay acknowledgements and permission requests are transport bookkeeping, not
        // session truth (the can_use_tool request is answered by `claude_permission`). Any
        // other top-level type was already refused by the fail-closed parser.
        "tool_progress" | "tool_use_summary" => match notice_of(events) {
            Some(notice) => NormalizedEventKind::Notice { notice },
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    Ok(Some(NormalizedEvent {
        event_key: stable_event_key(DriverKind::Claude, message_type, value, source_offset),
        driver: DriverKind::Claude,
        source_offset,
        vendor_method: message_type.into(),
        kind,
    }))
}

/// Partial-message events: text deltas (RightKit's `TextDelta`) and the turn start, which
/// RightKit does not surface and is read from the raw `message_start`. Everything else on the
/// partial-message stream is presentation-only.
fn stream_event_kind(value: &Value, events: &[AgentEvent]) -> Option<NormalizedEventKind> {
    // A subagent's partial stream is not part of the main turn: no text, thinking, arguments
    // or turn start from it.
    if value
        .get("parent_tool_use_id")
        .is_some_and(Value::is_string)
    {
        return None;
    }
    if let Some(text) = events.iter().find_map(|event| match event {
        AgentEvent::TextDelta { text } => Some(text.clone()),
        _ => None,
    }) {
        return Some(NormalizedEventKind::AssistantDelta { text });
    }
    for found in events {
        match found {
            AgentEvent::ThinkingDelta { text, .. } => {
                return Some(NormalizedEventKind::ThinkingDelta { text: text.clone() });
            }
            AgentEvent::ToolArgumentsDelta {
                index,
                partial_json,
            } => {
                return Some(NormalizedEventKind::ToolArgumentsDelta {
                    index: *index,
                    call_id: None,
                    tool_name: None,
                    partial_json: partial_json.clone(),
                });
            }
            AgentEvent::ContentBlockStart {
                index,
                block_type,
                id,
                name,
            } if block_type == "tool_use" => {
                return Some(NormalizedEventKind::ToolArgumentsDelta {
                    index: *index,
                    call_id: id.clone(),
                    tool_name: name.clone(),
                    partial_json: String::new(),
                });
            }
            _ => {}
        }
    }
    let event = value.get("event")?;
    if event.get("type").and_then(Value::as_str) == Some("message_start") {
        return Some(NormalizedEventKind::TurnStarted {
            vendor_turn_id: event
                .get("message")
                .and_then(|message| message.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string(),
        });
    }
    None
}

fn has_newer_fields(info: &RateLimitInfo) -> bool {
    info.overage_resets_at.is_some()
        || info.overage_disabled_reason.is_some()
        || info.is_using_overage.is_some()
        || info.overage_in_use.is_some()
        || info.overage_enabled.is_some()
        || info.surpassed_threshold.is_some()
        || info.limit_scope.is_some()
        || info.can_user_purchase_credits.is_some()
        || info.has_chargeable_saved_payment_method.is_some()
}

fn notice_of(events: &[AgentEvent]) -> Option<SessionNotice> {
    events.iter().find_map(|event| match event {
        AgentEvent::Notice(notice) => Some(notice.clone()),
        _ => None,
    })
}

fn result_summary(events: &[AgentEvent]) -> Option<&ResultSummary> {
    events.iter().find_map(|event| match event {
        AgentEvent::ResultDetail(summary) => Some(summary.as_ref()),
        _ => None,
    })
}

fn result_kind(summary: &ResultSummary) -> NormalizedEventKind {
    if summary.interrupted {
        return NormalizedEventKind::TurnInterrupted;
    }
    if summary.is_error {
        return turn_failed(summary);
    }
    match summary.subtype.as_str() {
        "success" | "" => {
            if summary.usage.is_none() && summary.structured_output.is_none() {
                return NormalizedEventKind::TurnCompleted;
            }
            let usage = summary.usage.unwrap_or_default();
            NormalizedEventKind::TurnCompletedWithUsage {
                prompt_tokens: saturating_u32(usage.input),
                completion_tokens: saturating_u32(usage.output),
                cache_read_tokens: saturating_u32(usage.cache_read),
                cache_creation_tokens: saturating_u32(usage.cache_write),
                structured_output: summary.structured_output.clone(),
            }
        }
        _ => turn_failed(summary),
    }
}

fn turn_failed(summary: &ResultSummary) -> NormalizedEventKind {
    NormalizedEventKind::TurnFailed {
        message: failure_message(summary),
        reason: Some(TurnFailureReason {
            subtype: summary.subtype.clone(),
            error: summary.assistant_error,
            terminal_reason: summary.terminal_reason.clone(),
            stop_reason: summary.stop_reason.clone(),
            api_error_status: summary.api_error_status,
        }),
    }
}

fn thinking_of(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::Thinking { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// An assistant line that carries thinking and neither text nor a tool call.
fn is_thinking_only(events: &[AgentEvent]) -> bool {
    !thinking_of(events).is_empty()
        && !events
            .iter()
            .any(|event| matches!(event, AgentEvent::Text { .. } | AgentEvent::ToolUse { .. }))
}

fn saturating_u32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// Message for a failed `result` line: RightKit's failure text (the joined `errors`, else the
/// `result` text of an error result), or the subtype when the CLI sent neither.
fn failure_message(summary: &ResultSummary) -> String {
    match summary
        .failure_message
        .as_deref()
        .filter(|text| !text.is_empty())
    {
        Some(text) => text.to_string(),
        None if summary.subtype.is_empty() => "Claude turn failed".to_string(),
        None => format!("Claude turn failed ({})", summary.subtype),
    }
}

/// One `tool_use` block of an assistant message (issue #334).
#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeToolUse {
    pub call_id: String,
    pub tool_name: String,
    pub arguments: Value,
    /// Set when the call was made inside a subagent: the id of the parent `Task` tool_use.
    pub parent_tool_use_id: Option<String>,
}

fn tool_uses_of(events: &[AgentEvent]) -> Result<Vec<ClaudeToolUse>, DriverHostError> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::ToolUse {
                id,
                name,
                input,
                parent_tool_use_id,
            } => Some((id, name, input, parent_tool_use_id)),
            _ => None,
        })
        .map(
            |(id, name, input, parent)| -> Result<ClaudeToolUse, DriverHostError> {
                if id.is_empty() {
                    return Err(invalid(DriverKind::Claude, "tool_use missing id"));
                }
                if name.is_empty() {
                    return Err(invalid(DriverKind::Claude, "tool_use missing name"));
                }
                Ok(ClaudeToolUse {
                    call_id: id.clone(),
                    tool_name: name.clone(),
                    arguments: input.clone(),
                    parent_tool_use_id: parent.clone(),
                })
            },
        )
        .collect()
}

/// Every `tool_use` block of an assistant line, in order, with the message's
/// `parent_tool_use_id`. Empty for any other line type.
pub fn parse_claude_assistant_tool_uses(line: &str) -> Result<Vec<ClaudeToolUse>, DriverHostError> {
    if !line.contains("tool_use") {
        return Ok(Vec::new());
    }
    let value: Value = serde_json::from_str(line)
        .map_err(|error| invalid(DriverKind::Claude, error.to_string()))?;
    if value.get("type").and_then(Value::as_str) != Some("assistant") {
        return Ok(Vec::new());
    }
    let events = rk::StreamParser::new()
        .parse_line(line)
        .map_err(map_parse_error)?;
    tool_uses_of(&events)
}

/// The events a line implies beyond the one [`parse_claude_stream_line`] yields.
pub(crate) fn claude_followup_events(
    line: &str,
    source_offset: u64,
) -> Result<Vec<NormalizedEvent>, DriverHostError> {
    let (message_type, value, events) = parse_events(line)?;
    followup_events(&message_type, &value, &events, source_offset)
}

/// For an assistant line: the second and later tool calls, thinking that shares the line with
/// text or a tool call, and a main-thread reply error.
fn followup_events(
    message_type: &str,
    value: &Value,
    events: &[AgentEvent],
    source_offset: u64,
) -> Result<Vec<NormalizedEvent>, DriverHostError> {
    let mut out = extra_tool_use_events(tool_uses_of(events)?, source_offset);
    if message_type != "assistant" {
        return Ok(out);
    }
    let thinking = thinking_of(events);
    let thinking = (!thinking.is_empty() && !is_thinking_only(events)).then_some((
        "thinking",
        NormalizedEventKind::ThinkingCompleted { text: thinking },
    ));
    let error = events.iter().find_map(|event| match event {
        AgentEvent::AssistantError {
            error,
            parent_tool_use_id: None,
        } => Some((
            "error",
            NormalizedEventKind::AssistantError { error: *error },
        )),
        _ => None,
    });
    let key = stable_event_key(DriverKind::Claude, message_type, value, source_offset);
    out.extend(
        thinking
            .into_iter()
            .chain(error)
            .map(|(suffix, kind)| NormalizedEvent {
                event_key: format!("{key}:{suffix}"),
                driver: DriverKind::Claude,
                source_offset,
                vendor_method: format!("assistant/{suffix}"),
                kind,
            }),
    );
    Ok(out)
}

fn extra_tool_use_events(tools: Vec<ClaudeToolUse>, source_offset: u64) -> Vec<NormalizedEvent> {
    tools
        .into_iter()
        .skip(1)
        .map(|tool| NormalizedEvent {
            event_key: format!("claude:tool_use:{}", tool.call_id),
            driver: DriverKind::Claude,
            source_offset,
            vendor_method: "assistant/tool_use".into(),
            kind: NormalizedEventKind::ToolCallStarted {
                call_id: tool.call_id,
                tool_name: tool.tool_name,
                arguments: tool.arguments,
            },
        })
        .collect()
}

/// MCP server entry of the `system/init` payload.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeMcpServerStatus {
    pub name: String,
    pub status: Option<String>,
}

/// Typed `system/init` payload (issue #332), as `crate::event::SessionInit` reports
/// it. Absent fields stay empty; unknown fields are ignored.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSessionInit {
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub permission_mode: Option<String>,
    pub tools: Vec<String>,
    pub mcp_servers: Vec<ClaudeMcpServerStatus>,
    /// Protocol capabilities the CLI advertises, such as `interrupt_receipt_v1`.
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_code_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_source: Option<String>,
}

impl ClaudeSessionInit {
    pub fn supports_interrupt_receipt(&self) -> bool {
        self.capabilities
            .iter()
            .any(|capability| capability == rk::INTERRUPT_RECEIPT_CAPABILITY)
    }
}

impl From<&SessionInit> for ClaudeSessionInit {
    fn from(init: &SessionInit) -> Self {
        ClaudeSessionInit {
            model: init.model.clone(),
            cwd: init.cwd.clone(),
            permission_mode: init.permission_mode.clone(),
            tools: init.tools.clone(),
            mcp_servers: init
                .mcp_servers
                .iter()
                .map(|server| ClaudeMcpServerStatus {
                    name: server.name.clone(),
                    status: Some(server.status.clone()),
                })
                .collect(),
            capabilities: init.capabilities.clone(),
            claude_code_version: init.claude_code_version.clone(),
            api_key_source: init.api_key_source.clone(),
        }
    }
}

/// Parse one stream line into all events it implies. Identical to `parse_claude_stream_line`
/// except that further `tool_use` blocks follow the first, a `result` line also yields a
/// trailing `TurnCostReported`, and `account` (when known) is stamped onto account-scoped
/// events.
pub fn parse_claude_stream_events(
    line: &str,
    source_offset: u64,
    account: Option<&ClaudeAccountIdentity>,
) -> Result<Vec<NormalizedEvent>, DriverHostError> {
    let (message_type, value, events) = parse_events(line)?;
    let mut out = Vec::new();
    if let Some(mut event) = normalize(&message_type, &value, &events, source_offset)? {
        stamp_account(&mut event.kind, account);
        out.push(event);
    }
    // Parallel tool calls: the first `tool_use` is the line's event; the rest follow here.
    out.extend(followup_events(
        &message_type,
        &value,
        &events,
        source_offset,
    )?);
    let cost = events.iter().find_map(|event| match event {
        AgentEvent::Result {
            cost_usd,
            duration_ms,
            num_turns,
            ..
        } => Some((*cost_usd, *duration_ms, *num_turns)),
        _ => None,
    });
    if let (Some((total_cost_usd, duration_ms, num_turns)), Some(summary)) =
        (cost, result_summary(&events))
    {
        let mut kind = NormalizedEventKind::TurnCostReported {
            account: None,
            total_cost_usd,
            duration_ms,
            num_turns,
            model_usage: summary
                .model_usage
                .iter()
                .map(|(model, usage)| ClaudeModelUsage {
                    model: model.clone(),
                    input_tokens: usage.input,
                    output_tokens: usage.output,
                    cache_read_input_tokens: usage.cache_read,
                    cache_creation_input_tokens: usage.cache_write,
                })
                .collect(),
        };
        stamp_account(&mut kind, account);
        out.push(NormalizedEvent {
            event_key: event_key(DriverKind::Claude, "result:cost", source_offset),
            driver: DriverKind::Claude,
            source_offset,
            vendor_method: "result".into(),
            kind,
        });
    }
    Ok(out)
}

/// Fill the unset `account` of an account-scoped event.
pub fn stamp_account(kind: &mut NormalizedEventKind, who: Option<&ClaudeAccountIdentity>) {
    if let NormalizedEventKind::RateLimit { account, .. }
    | NormalizedEventKind::TurnCostReported { account, .. } = kind
    {
        if account.is_none() {
            *account = who.cloned();
        }
    }
}

/// Account identity stamped on rate-limit telemetry. The caller fills it from the managed account
/// profile (the `CLAUDE_CONFIG_DIR` the CLI ran under); this crate never reads or stores
/// Claude.ai credentials or session tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeAccountIdentity {
    pub provider_id: String,
    /// Account email, only when the vendor CLI reports one. Never a label or a key tail.
    pub email: Option<String>,
    pub organization: Option<String>,
    /// Stable account id (`subscription/<provider>/<label>` or `api_key/<provider>/<slug>`).
    #[serde(default)]
    pub account_id: Option<String>,
    /// Human label the user gave the account (profile label or API-config label).
    #[serde(default)]
    pub label: Option<String>,
    /// `subscription` or `api_key`.
    #[serde(default)]
    pub kind: Option<String>,
}

impl ClaudeAccountIdentity {
    /// Typed identity for an API-key config: label and kind, never an email.
    pub fn api_key(provider_id: &str, slug: &str, label: &str) -> Self {
        Self {
            provider_id: provider_id.to_string(),
            email: None,
            organization: None,
            account_id: Some(format!("api_key/{provider_id}/{slug}")),
            label: Some(label.to_string()),
            kind: Some("api_key".to_string()),
        }
    }

    /// Display name for logs and messages: label, else email, else the account id.
    pub fn display(&self) -> String {
        self.label
            .clone()
            .or_else(|| self.email.clone())
            .or_else(|| self.account_id.clone())
            .unwrap_or_else(|| self.provider_id.clone())
    }
}

/// Per-model token usage of one turn (`result.modelUsage`, as RightKit's `ResultSummary`
/// reports it).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeModelUsage {
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice_from(line: &str) -> SessionNotice {
        let event = parse_claude_stream_line(line, 0).unwrap().unwrap();
        let NormalizedEventKind::Notice { notice } = event.kind else {
            panic!("expected a notice");
        };
        notice
    }

    #[test]
    fn retries_and_lost_writes_reach_the_host() {
        assert_eq!(
            notice_from(
                r#"{"type":"system","subtype":"api_retry","attempt":2,"max_retries":10,"retry_delay_ms":1500.5,"error_status":529,"error":"overloaded","session_id":"s1","uuid":"u1"}"#
            ),
            SessionNotice::ApiRetry {
                attempt: Some(2),
                max_retries: Some(10),
                retry_delay_ms: Some(1500),
                error_status: Some(529),
                error: Some(crate::event::AssistantError::Overloaded),
            }
        );
        assert_eq!(
            notice_from(
                r#"{"type":"system","subtype":"session_writes_lost","session_id":"s1","uuid":"u2"}"#
            ),
            SessionNotice::SessionWritesLost
        );
    }

    #[test]
    fn model_refusal_names_the_retracted_messages() {
        let notice = notice_from(
            r#"{"type":"system","subtype":"model_refusal_fallback","trigger":"refusal","direction":"retry","original_model":"a","fallback_model":"b","api_refusal_category":"cyber","retracted_message_uuids":["m1","m2"],"content":"Retried","session_id":"s1","uuid":"u3"}"#,
        );
        let SessionNotice::ModelRefusal {
            fallback_model,
            retracted_message_uuids,
            ..
        } = notice
        else {
            panic!("expected a refusal");
        };
        assert_eq!(fallback_model.as_deref(), Some("b"));
        assert_eq!(retracted_message_uuids, ["m1", "m2"]);
    }

    #[test]
    fn progress_messages_reach_the_host() {
        assert!(matches!(
            notice_from(
                r#"{"type":"tool_progress","tool_use_id":"toolu_1","tool_name":"Bash","parent_tool_use_id":null,"elapsed_time_seconds":12.4,"session_id":"s1","uuid":"p1"}"#
            ),
            SessionNotice::ToolProgress {
                elapsed_seconds: Some(12),
                ..
            }
        ));
        assert!(matches!(
            notice_from(
                r#"{"type":"system","subtype":"task_progress","task_id":"t1","tool_use_id":"toolu_1","description":"Read files","usage":{"total_tokens":900,"tool_uses":3,"duration_ms":4000},"last_tool_name":"Read","session_id":"s1","uuid":"p2"}"#
            ),
            SessionNotice::TaskProgress { usage, .. } if usage.tool_uses == Some(3)
        ));
        assert!(matches!(
            notice_from(
                r#"{"type":"system","subtype":"status","status":"compacting","session_id":"s1","uuid":"p3"}"#
            ),
            SessionNotice::Status { status: Some(status), .. } if status == "compacting"
        ));
        assert!(matches!(
            notice_from(
                r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto","pre_tokens":150000},"session_id":"s1","uuid":"p4"}"#
            ),
            SessionNotice::CompactBoundary {
                pre_tokens: Some(150_000),
                ..
            }
        ));
    }

    #[test]
    fn newer_rate_limit_fields_reach_the_host() {
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","isUsingOverage":true,"limitScope":"organization"},"session_id":"s1","uuid":"r1"}"#;
        let event = parse_claude_stream_line(line, 0).unwrap().unwrap();
        let NormalizedEventKind::RateLimit {
            details: Some(details),
            ..
        } = event.kind
        else {
            panic!("expected rate-limit details");
        };
        assert_eq!(details.is_using_overage, Some(true));
        assert_eq!(details.limit_scope.as_deref(), Some("organization"));
    }

    #[test]
    fn structured_output_reaches_the_host() {
        let line = r#"{"type":"result","subtype":"success","is_error":false,"structured_output":{"ok":true},"usage":{"input_tokens":1,"output_tokens":2},"session_id":"s1","uuid":"o1"}"#;
        let event = parse_claude_stream_line(line, 0).unwrap().unwrap();
        let NormalizedEventKind::TurnCompletedWithUsage {
            structured_output, ..
        } = event.kind
        else {
            panic!("expected a completed turn");
        };
        assert_eq!(structured_output, Some(serde_json::json!({"ok": true})));
    }

    #[test]
    fn exhausted_schema_retries_are_a_named_outcome() {
        let line = r#"{"type":"result","subtype":"error_max_structured_output_retries","is_error":true,"session_id":"s1","uuid":"o2"}"#;
        let event = parse_claude_stream_line(line, 0).unwrap().unwrap();
        let NormalizedEventKind::TurnFailed {
            reason: Some(reason),
            ..
        } = event.kind
        else {
            panic!("expected a failed turn");
        };
        assert!(reason.structured_output_retries_exhausted());
    }

    #[test]
    fn a_launch_carries_the_json_schema() {
        let extras = rk::ClaudeExtras {
            json_schema: Some(r#"{"type":"object"}"#.into()),
            ..rk::ClaudeExtras::default()
        };
        let args = rk::build_args_with(&rk::ClaudeOptions::default(), &extras).unwrap();
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--json-schema", r#"{"type":"object"}"#]));
    }

    #[test]
    fn aborted_result_is_turn_interrupted() {
        let line = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_tools","session_id":"s1","uuid":"u1"}"#;
        let event = parse_claude_stream_line(line, 0).unwrap().unwrap();
        assert_eq!(event.kind, NormalizedEventKind::TurnInterrupted);
    }

    #[test]
    fn session_started_carries_version_and_credential_source() {
        let line = r#"{"type":"system","subtype":"init","session_id":"s1","claude_code_version":"2.1.351","apiKeySource":"none","uuid":"u1"}"#;
        let event = parse_claude_stream_line(line, 0).unwrap().unwrap();
        let NormalizedEventKind::SessionStarted {
            init: Some(init), ..
        } = event.kind
        else {
            panic!("expected session started");
        };
        assert_eq!(init.claude_code_version.as_deref(), Some("2.1.351"));
        assert_eq!(init.api_key_source.as_deref(), Some("none"));
    }

    #[test]
    fn failed_result_carries_a_typed_reason() {
        let line = r#"{"type":"result","subtype":"success","is_error":true,"terminal_reason":"api_error","api_error_status":401,"uuid":"u1"}"#;
        let event = parse_claude_stream_line(line, 0).unwrap().unwrap();
        let NormalizedEventKind::TurnFailed {
            reason: Some(reason),
            ..
        } = event.kind
        else {
            panic!("expected a failed turn with a reason");
        };
        assert_eq!(reason.terminal_reason.as_deref(), Some("api_error"));
        assert_eq!(reason.api_error_status, Some(401));
    }

    #[test]
    fn assistant_line_yields_thinking_and_reply_error() {
        let line = r#"{"type":"assistant","error":"rate_limit","uuid":"u1","message":{"content":[{"type":"thinking","thinking":"plan"},{"type":"text","text":"no"}]}}"#;
        let events = parse_claude_stream_events(line, 0, None).unwrap();
        let kinds: Vec<_> = events.into_iter().map(|event| event.kind).collect();
        assert_eq!(
            kinds,
            [
                NormalizedEventKind::AssistantCompleted { text: "no".into() },
                NormalizedEventKind::ThinkingCompleted {
                    text: "plan".into()
                },
                NormalizedEventKind::AssistantError {
                    error: crate::event::AssistantError::RateLimit
                },
            ]
        );
    }

    #[test]
    fn tool_arguments_stream_and_withdrawals_are_normalized() {
        let start = r#"{"type":"stream_event","uuid":"u1","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"mcp__x__y"}}}"#;
        assert_eq!(
            parse_claude_stream_line(start, 0).unwrap().unwrap().kind,
            NormalizedEventKind::ToolArgumentsDelta {
                index: Some(1),
                call_id: Some("t1".into()),
                tool_name: Some("mcp__x__y".into()),
                partial_json: String::new()
            }
        );
        let cancel = r#"{"type":"control_cancel_request","request_id":"req_1"}"#;
        assert_eq!(
            parse_claude_stream_line(cancel, 0).unwrap().unwrap().kind,
            NormalizedEventKind::ApprovalWithdrawn {
                request_id: "req_1".into()
            }
        );
    }

    #[test]
    fn launch_extras_reach_argv() {
        let options = ClaudeLaunchOptions {
            executable: "claude".into(),
            cwd: ".".into(),
            mcp_config: "{}".into(),
            session_id: None,
            resume_session_id: None,
            model: None,
        };
        let extras = ClaudeLaunchExtras {
            effort: Some("low".into()),
            max_thinking_tokens: Some(100),
            setting_sources: Some(vec!["user".into()]),
            continue_session: true,
            plugin_dirs: vec!["/p".into()],
            ..ClaudeLaunchExtras::default()
        };
        let args = options.launch_spec_with(&extras).unwrap().args.join(" ");
        for flag in [
            "--effort low",
            "--max-thinking-tokens 100",
            "--setting-sources user",
            "--continue",
            "--plugin-dir /p",
        ] {
            assert!(args.contains(flag), "{flag}");
        }
    }

    #[test]
    fn a_subagent_partial_stream_is_not_the_main_turn() {
        for event in [
            r#"{"type":"message_start","message":{"id":"m"}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"x"}}"#,
        ] {
            let line = format!(
                r#"{{"type":"stream_event","parent_tool_use_id":"toolu_a","uuid":"u","event":{event}}}"#
            );
            assert!(parse_claude_stream_line(&line, 0).unwrap().is_none());
        }
    }
}
