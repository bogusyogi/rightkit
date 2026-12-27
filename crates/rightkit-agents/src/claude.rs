//! Claude Code `stream-json` protocol: line parser, frame writer, argv builder, control
//! channel and permission helpers.
//!
//! Lifted and adapted from CodeRight (`engine/crates/driver_host/src/claude.rs` and
//! `cli_runtime/transports/claude_stream_json.rs`). The structural rules are kept: the
//! `system/init` session id, `stream_event` text deltas, full `assistant` messages as the
//! authoritative tool-use source, `user` tool results, `result` as the turn outcome, and
//! control frames as transport bookkeeping. CodeRight's `NormalizedEvent` and MCP flags are
//! not carried over. Unknown messages surface as [`AgentEvent::Unknown`] unless the parser is
//! built with [`UnknownPolicy::FailClosed`].

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use serde_json::{json, Value};

use crate::event::{
    AgentEvent, ApprovalDetails, AssistantError, BackgroundTask, ControlOutcome, ControlResponse,
    McpServerStatus, ParseError, PermissionDenial, RateLimitInfo, ResultSummary, SessionInit,
    SessionNotice, TaskUsage, UnknownPolicy, UsageCounts,
};

mod hooks;
mod session_control;

pub use hooks::{hook_reply_frame, hooks_value, parse_hook_callback, HookCallback, HookMatcher};
pub use session_control::{
    interrupt_cancel_queued_frame, parse_session_reply, session_control_frame, RewindOutcome,
    SessionControl, SessionReply, THINKING_DISPLAYS,
};

/// Environment variable that turns on file checkpointing, which `rewind_files` needs.
pub const FILE_CHECKPOINTING_VAR: &str = "CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING";

/// Environment name carrying a subscription OAuth token for the Claude CLI.
pub const OAUTH_TOKEN_VAR: &str = "CLAUDE_CODE_OAUTH_TOKEN";

/// Environment name carrying a Claude API key. Built with `concat!`, like the BYOK list in
/// `session`, so the source never holds it as one literal.
pub const API_KEY_VAR: &str = concat!("ANTHROPIC", "_API_KEY");

/// Tool names Claude Code uses for a call that spawns a subagent.
const SUBAGENT_TOOLS: &[&str] = &["Task", "Agent"];

/// Permission modes the host allows on the argv. `bypassPermissions` is refused.
pub const PERMISSION_MODES: &[&str] = &["default", "acceptEdits", "dontAsk", "plan"];

/// Effort levels `--effort` accepts (`EffortLevel` in the Agent SDK).
pub const EFFORT_LEVELS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// Setting files `--setting-sources` can name (`SettingSource` in the Agent SDK).
pub const SETTING_SOURCES: &[&str] = &["user", "project", "local"];
/// Capability a session advertises in `system/init` when it reports interrupt receipts.
pub const INTERRUPT_RECEIPT_CAPABILITY: &str = "interrupt_receipt_v1";

/// How long [`answer_can_use_tool`] waits for a host answer before it fails closed.
pub const DEFAULT_PERMISSION_TIMEOUT: Duration = Duration::from_secs(300);

/// Denial message sent when no host answer arrives (no responder, or the timeout passed).
pub const NO_ANSWER_MESSAGE: &str = "Denied: no host answer in time";

/// Top-level `type` values this parser knows. Anything else is unknown.
const KNOWN_MESSAGE_TYPES: &[&str] = &[
    "system",
    "stream_event",
    "assistant",
    "user",
    "result",
    "control_request",
    "control_response",
    "rate_limit_event",
    "control_cancel_request",
    "keep_alive",
    "tool_progress",
    "tool_use_summary",
];

/// Known telemetry `system` subtypes. They never fail a turn, whatever they are named.
const TELEMETRY_SUBTYPES: &[&str] = &[
    "hook_started",
    "hook_response",
    "hook_progress",
    "status",
    "thinking_tokens",
    "api_retry",
    "session_state_changed",
    "commands_changed",
    "files_persisted",
    "local_command_output",
    "informational",
    "plugin_install",
    "worker_shutting_down",
    "background_tasks_changed",
    "notification",
    "session_writes_lost",
    "model_refusal_fallback",
    "model_refusal_no_fallback",
];

/// A non-telemetry `system` subtype containing one of these words fails closed.
const REQUIRED_SUBTYPE_WORDS: &[&str] = &["permission", "denied", "tool", "result", "error"];

/// Any `system` message carrying one of these top-level keys fails closed.
const REQUIRED_PAYLOAD_KEYS: &[&str] = &[
    "tool_use_id",
    "tool_name",
    "tool_result",
    "permission",
    "permissions",
    "permission_denials",
    "decision",
    "result",
    "is_error",
];

/// How much of the user's own Claude configuration the session loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConfigMode {
    /// User settings, plugins, hooks and CLAUDE.md load (CodeRight daily use).
    #[default]
    Full,
    /// `--bare`: no user settings, plugins or hooks; reproducible (Pulse).
    Bare,
}

/// Inputs to [`build_args`]. Arguments exclude the program itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClaudeOptions {
    pub config: ConfigMode,
    pub model: Option<String>,
    pub resume_session_id: Option<String>,
    pub session_id: Option<String>,
    pub allowed_tools: Vec<String>,
    pub disallowed_tools: Vec<String>,
    pub permission_mode: Option<String>,
    pub max_budget_usd: Option<f64>,
    pub append_system_prompt: Option<String>,
    /// Path to a settings file passed with `--settings` (used later to register hooks).
    pub settings_path: Option<String>,
    pub include_partial_messages: bool,
    /// Route tool-permission prompts to the host over stdin/stdout as `can_use_tool`
    /// control requests (answered with [`permission_allow_frame`] / [`permission_deny_frame`])
    /// instead of leaving them to the CLI's own non-interactive policy. `Session` sets this.
    pub host_approvals: bool,
}

/// Argv options added after the original [`ClaudeOptions`] shape. They live in their own
/// struct so `ClaudeOptions` literals keep compiling. Pass them with [`build_args_with`], or
/// through `SessionExtras::claude` for a session.
///
/// `#[non_exhaustive]`: start from `ClaudeExtras::default()` and assign the fields you need.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct ClaudeExtras {
    /// `--tools <list>`, comma-joined. `Some(vec![])` emits `--tools ""`, which disables every
    /// built-in tool.
    pub tools: Option<Vec<String>>,
    /// `--no-chrome`.
    pub no_chrome: bool,
    /// `--fork-session`: start a new session from the resumed one. Requires
    /// `resume_session_id`.
    pub fork_session: bool,
    /// `--resume-session-at <id>`. Requires `resume_session_id`. The CLI's exact requirement
    /// is unverified; this crate requires the resume id so the flag is never orphaned.
    pub resume_session_at: Option<String>,
    /// `--max-turns <n>`.
    pub max_turns: Option<u32>,
    /// `--fallback-model <id>`. Must differ from `model`.
    pub fallback_model: Option<String>,
    /// `--mcp-config <value>`: a JSON string or a path. Must not be empty or start with `-`.
    pub mcp_config: Option<String>,
    /// `--strict-mcp-config`: use only the servers named by `mcp_config`, ignoring the user's
    /// own MCP configuration.
    pub strict_mcp_config: bool,
    /// The account this launch runs on. Applied to the child environment by [`launch_env`]
    /// (`SessionConfig` applies it for Claude sessions).
    pub account: Option<ClaudeAccount>,
    /// `--effort <level>`, one of [`EFFORT_LEVELS`].
    pub effort: Option<String>,
    /// `--max-thinking-tokens <n>`. Must not be zero.
    pub max_thinking_tokens: Option<u32>,
    /// `--setting-sources <list>`, comma-joined, each one of [`SETTING_SOURCES`]. `Some(vec![])`
    /// emits `--setting-sources ""`, which loads none of them.
    pub setting_sources: Option<Vec<String>>,
    /// `--continue`: resume the most recent conversation of the working directory. Excludes
    /// `session_id` and `resume_session_id`.
    pub continue_session: bool,
    /// `--plugin-dir <path>`, once per entry. An entry must not be empty or start with `-`.
    pub plugin_dirs: Vec<String>,
    /// `--json-schema <schema>`: a JSON object the answer must match. It comes back as
    /// `ResultSummary::structured_output`.
    pub json_schema: Option<String>,
    /// `--thinking-display <mode>`, one of [`THINKING_DISPLAYS`].
    pub thinking_display: Option<String>,
    /// Sets [`FILE_CHECKPOINTING_VAR`] on the child (applied by `SessionConfig` and the driver
    /// host launch, not by [`build_args_with`]).
    pub file_checkpointing: bool,
    /// `--agents <json>`: subagents defined by the host, a JSON object keyed by name. A
    /// `permissionMode` outside [`PERMISSION_MODES`] is refused.
    pub agents: Option<String>,
    /// `--agent <name>`: run the main thread as this agent.
    pub agent: Option<String>,
    /// `--betas <name>...`.
    pub betas: Vec<String>,
    /// Sandbox settings, a JSON object, sent as `--settings {"sandbox": ...}`. Excludes
    /// `ClaudeOptions::settings_path`.
    pub sandbox: Option<String>,
    /// `--no-session-persistence`: the session is not saved, so it cannot be resumed.
    pub no_session_persistence: bool,
    /// `--task-budget <tokens>`. Must not be zero.
    pub task_budget: Option<u64>,
    /// `--debug`.
    pub debug: bool,
    /// `--debug-file <path>`.
    pub debug_file: Option<String>,
}

/// The account a Claude launch runs on. Each variant sets one credential variable and removes
/// the other, so a stray key in the host environment cannot silently switch the account.
#[derive(Clone, PartialEq, Eq)]
pub enum ClaudeAccount {
    /// Subscription login: sets `CLAUDE_CODE_OAUTH_TOKEN`, removes the API key.
    OAuthToken(String),
    /// API key billing: sets the API key variable, removes `CLAUDE_CODE_OAUTH_TOKEN`.
    ApiKey(String),
}

impl std::fmt::Debug for ClaudeAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The credential never reaches a log line.
        match self {
            ClaudeAccount::OAuthToken(_) => f.write_str("ClaudeAccount::OAuthToken(<redacted>)"),
            ClaudeAccount::ApiKey(_) => f.write_str("ClaudeAccount::ApiKey(<redacted>)"),
        }
    }
}

/// Environment edits for one Claude launch: variables to set and variables to remove.
/// Holds credentials, so it has no `Debug` implementation.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ClaudeLaunchEnv {
    pub set: Vec<(String, String)>,
    pub remove: Vec<String>,
}

/// The environment edits for `account`. Empty credentials are refused by
/// [`build_args_with`], so call that first.
pub fn launch_env(account: &ClaudeAccount) -> ClaudeLaunchEnv {
    match account {
        ClaudeAccount::OAuthToken(token) => ClaudeLaunchEnv {
            set: vec![(OAUTH_TOKEN_VAR.to_string(), token.clone())],
            remove: vec![API_KEY_VAR.to_string()],
        },
        ClaudeAccount::ApiKey(key) => ClaudeLaunchEnv {
            set: vec![(API_KEY_VAR.to_string(), key.clone())],
            remove: vec![OAUTH_TOKEN_VAR.to_string()],
        },
    }
}

/// Flag and value that make Claude Code ask the host (the stdio control channel, not an MCP
/// tool) about each tool permission. Spec status: see `CHANGELOG.md` 0.2.0, unverified.
const HOST_PROMPT_ARG: (&str, &str) = ("--permission-prompt-tool", "stdio");

/// Build the argv (without the program) for one headless stream-json session.
///
/// Every id and model is checked for shape before it reaches argv: non-empty, at most 256
/// bytes, no leading `-`, and only ASCII letters, digits and `- _ . : / [ ]`.
pub fn build_args(options: &ClaudeOptions) -> Result<Vec<String>, String> {
    build_args_with(options, &ClaudeExtras::default())
}

/// [`build_args`] with the extra options in `extras`.
pub fn build_args_with(
    options: &ClaudeOptions,
    extras: &ClaudeExtras,
) -> Result<Vec<String>, String> {
    if options.session_id.is_some() && options.resume_session_id.is_some() {
        return Err("session_id and resume_session_id are mutually exclusive".into());
    }
    if let Some(model) = &options.model {
        check_id("model", model)?;
    }
    if let Some(model) = &extras.fallback_model {
        check_id("fallback_model", model)?;
        if options.model.as_deref() == Some(model.as_str()) {
            return Err("fallback_model must differ from model".into());
        }
    }
    if let Some(id) = &options.session_id {
        check_id("session_id", id)?;
    }
    if let Some(id) = &options.resume_session_id {
        check_id("resume_session_id", id)?;
    }
    if let Some(id) = &extras.resume_session_at {
        check_id("resume_session_at", id)?;
    }
    if extras.fork_session && options.resume_session_id.is_none() {
        return Err("fork_session requires resume_session_id".into());
    }
    if extras.resume_session_at.is_some() && options.resume_session_id.is_none() {
        return Err("resume_session_at requires resume_session_id".into());
    }
    if let Some(mode) = &options.permission_mode {
        check_permission_mode(mode)?;
    }
    // Each entry is its own argument: a leading '-' would make it an option of the program.
    if let Some(tool) = options
        .allowed_tools
        .iter()
        .chain(&options.disallowed_tools)
        .find(|tool| tool.trim().is_empty() || tool.starts_with('-'))
    {
        return Err(format!(
            "tool rule must not be empty or start with '-': {tool}"
        ));
    }
    if let Some(tools) = &extras.tools {
        if let Some(tool) = tools
            .iter()
            .find(|tool| tool.starts_with('-') || tool.contains(','))
        {
            return Err(format!(
                "tool name must not start with '-' or contain ',': {tool}"
            ));
        }
    }
    if let Some(config) = &extras.mcp_config {
        if config.trim().is_empty() || config.starts_with('-') {
            return Err(
                "mcp_config must be a JSON string or a path and must not start with '-'".into(),
            );
        }
    }
    if let Some(account) = &extras.account {
        let credential = match account {
            ClaudeAccount::OAuthToken(value) | ClaudeAccount::ApiKey(value) => value,
        };
        if credential.trim().is_empty() {
            return Err("account credential is empty".into());
        }
    }

    if let Some(effort) = &extras.effort {
        if !EFFORT_LEVELS.contains(&effort.as_str()) {
            return Err(format!(
                "effort must be one of {}",
                EFFORT_LEVELS.join(", ")
            ));
        }
    }
    if extras.max_thinking_tokens == Some(0) {
        return Err("max_thinking_tokens must not be zero".into());
    }
    if let Some(sources) = &extras.setting_sources {
        if sources
            .iter()
            .any(|source| !SETTING_SOURCES.contains(&source.as_str()))
        {
            return Err(format!(
                "setting source must be one of {}",
                SETTING_SOURCES.join(", ")
            ));
        }
    }
    if extras.continue_session
        && (options.session_id.is_some() || options.resume_session_id.is_some())
    {
        return Err("continue_session excludes session_id and resume_session_id".into());
    }
    if extras
        .plugin_dirs
        .iter()
        .any(|dir| dir.trim().is_empty() || dir.starts_with('-'))
    {
        return Err("plugin_dirs entry must not be empty or start with '-'".into());
    }

    if let Some(schema) = &extras.json_schema {
        if !serde_json::from_str::<Value>(schema).is_ok_and(|schema| schema.is_object()) {
            return Err("json_schema must be a JSON object".into());
        }
    }

    if let Some(display) = &extras.thinking_display {
        if !THINKING_DISPLAYS.contains(&display.as_str()) {
            return Err(format!(
                "thinking display must be one of {}",
                THINKING_DISPLAYS.join(", ")
            ));
        }
    }
    if let Some(agents) = &extras.agents {
        check_agents(agents)?;
    }
    if let Some(agent) = &extras.agent {
        check_id("agent", agent)?;
    }
    for beta in &extras.betas {
        check_id("beta", beta)?;
    }
    if let Some(sandbox) = &extras.sandbox {
        if !serde_json::from_str::<Value>(sandbox).is_ok_and(|sandbox| sandbox.is_object()) {
            return Err("sandbox must be a JSON object".into());
        }
        if options.settings_path.is_some() {
            return Err("sandbox excludes settings_path".into());
        }
    }
    if extras.task_budget == Some(0) {
        return Err("task_budget must not be zero".into());
    }
    if extras
        .debug_file
        .as_deref()
        .is_some_and(|path| path.trim().is_empty() || path.starts_with('-'))
    {
        return Err("debug_file must not be empty or start with '-'".into());
    }

    let mut args: Vec<String> = [
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    if options.include_partial_messages {
        args.push("--include-partial-messages".into());
    }
    if options.config == ConfigMode::Bare {
        args.push("--bare".into());
    }
    if let Some(model) = &options.model {
        args.extend(["--model".to_string(), model.clone()]);
    }
    if let Some(id) = &options.session_id {
        args.extend(["--session-id".to_string(), id.clone()]);
    }
    if let Some(id) = &options.resume_session_id {
        args.extend(["--resume".to_string(), id.clone()]);
    }
    if extras.continue_session {
        args.push("--continue".into());
    }
    if extras.fork_session {
        args.push("--fork-session".into());
    }
    if let Some(id) = &extras.resume_session_at {
        args.extend(["--resume-session-at".to_string(), id.clone()]);
    }
    if let Some(tools) = &extras.tools {
        args.extend(["--tools".to_string(), tools.join(",")]);
    }
    if extras.no_chrome {
        args.push("--no-chrome".into());
    }
    if let Some(config) = &extras.mcp_config {
        args.extend(["--mcp-config".to_string(), config.clone()]);
    }
    if extras.strict_mcp_config {
        args.push("--strict-mcp-config".into());
    }
    if !options.allowed_tools.is_empty() {
        args.push("--allowedTools".into());
        args.extend(options.allowed_tools.iter().cloned());
    }
    if !options.disallowed_tools.is_empty() {
        args.push("--disallowedTools".into());
        args.extend(options.disallowed_tools.iter().cloned());
    }
    if let Some(mode) = &options.permission_mode {
        args.extend(["--permission-mode".to_string(), mode.clone()]);
    }
    if let Some(budget) = options.max_budget_usd {
        args.extend(["--max-budget-usd".to_string(), format!("{budget}")]);
    }
    if let Some(turns) = extras.max_turns {
        args.extend(["--max-turns".to_string(), turns.to_string()]);
    }
    if let Some(model) = &extras.fallback_model {
        args.extend(["--fallback-model".to_string(), model.clone()]);
    }
    if let Some(effort) = &extras.effort {
        args.extend(["--effort".to_string(), effort.clone()]);
    }
    if let Some(tokens) = extras.max_thinking_tokens {
        args.extend(["--max-thinking-tokens".to_string(), tokens.to_string()]);
    }
    if let Some(display) = &extras.thinking_display {
        args.extend(["--thinking-display".to_string(), display.clone()]);
    }
    if let Some(agents) = &extras.agents {
        args.extend(["--agents".to_string(), agents.clone()]);
    }
    if let Some(agent) = &extras.agent {
        args.extend(["--agent".to_string(), agent.clone()]);
    }
    if !extras.betas.is_empty() {
        args.push("--betas".into());
        args.extend(extras.betas.iter().cloned());
    }
    if let Some(sandbox) = &extras.sandbox {
        args.extend([
            "--settings".to_string(),
            format!("{{\"sandbox\":{sandbox}}}"),
        ]);
    }
    if extras.no_session_persistence {
        args.push("--no-session-persistence".into());
    }
    if let Some(budget) = extras.task_budget {
        args.extend(["--task-budget".to_string(), budget.to_string()]);
    }
    if extras.debug {
        args.push("--debug".into());
    }
    if let Some(path) = &extras.debug_file {
        args.extend(["--debug-file".to_string(), path.clone()]);
    }
    if let Some(sources) = &extras.setting_sources {
        args.extend(["--setting-sources".to_string(), sources.join(",")]);
    }
    if let Some(schema) = &extras.json_schema {
        args.extend(["--json-schema".to_string(), schema.clone()]);
    }
    for dir in &extras.plugin_dirs {
        args.extend(["--plugin-dir".to_string(), dir.clone()]);
    }
    if let Some(prompt) = &options.append_system_prompt {
        args.extend(["--append-system-prompt".to_string(), prompt.clone()]);
    }
    if options.host_approvals {
        args.extend([HOST_PROMPT_ARG.0.to_string(), HOST_PROMPT_ARG.1.to_string()]);
    }
    if let Some(path) = &options.settings_path {
        args.extend(["--settings".to_string(), path.clone()]);
    }
    Ok(args)
}

/// The `--agents` value: an object of agent objects, none asking for a refused permission mode.
fn check_agents(agents: &str) -> Result<(), String> {
    let parsed = serde_json::from_str::<Value>(agents).ok();
    let Some(map) = parsed.as_ref().and_then(Value::as_object) else {
        return Err("agents must be a JSON object".into());
    };
    for agent in map.values() {
        if !agent.is_object() {
            return Err("each agent must be a JSON object".into());
        }
        if let Some(mode) = agent.get("permissionMode") {
            check_permission_mode(mode.as_str().unwrap_or_default())?;
        }
    }
    Ok(())
}

/// Shape check for an id or model name placed in argv. The message names the field, never
/// the value.
fn check_id(field: &str, value: &str) -> Result<(), String> {
    let shaped = !value.is_empty()
        && value.len() <= 256
        && !value.starts_with('-')
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '[' | ']')
        });
    if shaped {
        Ok(())
    } else {
        Err(format!(
            "{field} is not a valid identifier for the Claude argv"
        ))
    }
}

/// Allowed permission modes. `bypassPermissions` gets its own refusal message.
pub fn check_permission_mode(mode: &str) -> Result<(), String> {
    if mode == "bypassPermissions" {
        return Err("permission mode bypassPermissions is refused by the host".into());
    }
    if PERMISSION_MODES.contains(&mode) {
        Ok(())
    } else {
        Err(format!(
            "permission mode must be one of {}",
            PERMISSION_MODES.join(", ")
        ))
    }
}

/// One stdin frame carrying a user turn, without a line break. The writer adds the break.
pub fn user_turn_frame(text: &str) -> String {
    json!({
        "type": "user",
        "message": {"role": "user", "content": text},
        "uuid": rightkit_agent_engine_protocol::uuid_v7(),
    })
    .to_string()
}

/// One stdin frame asking Claude to interrupt the running turn, without a line break.
pub fn interrupt_frame(request_id: &str) -> String {
    json!({
        "type": "control_request",
        "request_id": request_id,
        "request": {"subtype": "interrupt"}
    })
    .to_string()
}

/// One stdin frame answering a `can_use_tool` request with allow, without a line break.
/// `updated_input` is the tool input to run with; echo the request's input to approve as-is.
pub fn permission_allow_frame(request_id: &str, updated_input: &Value) -> String {
    control_success_frame(
        request_id,
        json!({"behavior": "allow", "updatedInput": updated_input}),
    )
}

/// One stdin frame answering a `can_use_tool` request with deny, without a line break.
/// `interrupt` also stops the running turn.
pub fn permission_deny_frame(request_id: &str, message: &str, interrupt: bool) -> String {
    control_success_frame(
        request_id,
        json!({"behavior": "deny", "message": message, "interrupt": interrupt}),
    )
}

/// One stdin frame answering a control request with an error, without a line break.
pub fn control_error_frame(request_id: &str, error: &str) -> String {
    json!({
        "type": "control_response",
        "response": {"subtype": "error", "request_id": request_id, "error": error}
    })
    .to_string()
}

/// The request id and subtype of a control request this crate does not handle (anything but
/// `can_use_tool`). `None` for other lines and for a request without an id, which cannot be
/// answered.
pub fn parse_unhandled_control_request(value: &Value) -> Option<(String, String)> {
    if value.get("type").and_then(Value::as_str) != Some("control_request") {
        return None;
    }
    let subtype = value
        .get("request")
        .and_then(|request| str_field(request, "subtype"))
        .unwrap_or_default();
    if subtype == "can_use_tool" {
        return None;
    }
    let request_id = str_field(value, "request_id").filter(|id| !id.is_empty())?;
    Some((request_id, subtype))
}

/// The one answer to a control request the host does not handle: an `elicitation` is declined,
/// anything else gets an error. Never an approval.
pub fn unhandled_control_reply(request_id: &str, subtype: &str) -> String {
    if subtype == "elicitation" {
        control_success_frame(request_id, json!({"action": "decline"}))
    } else {
        control_error_frame(
            request_id,
            &format!("this host does not support the '{subtype}' request"),
        )
    }
}

/// Where a permission update may be written (`PermissionUpdateDestination` in the Agent SDK).
const PERMISSION_DESTINATIONS: &[&str] = &[
    "userSettings",
    "projectSettings",
    "localSettings",
    "session",
    "cliArg",
];

/// Whether this host may send `update` (a `PermissionUpdate` of the Agent SDK) back to the
/// CLI: see [`rebuild_permission_update`].
pub fn check_permission_update(update: &Value) -> Result<(), String> {
    rebuild_permission_update(update).map(|_| ())
}

/// `update` rebuilt from the fields the Agent SDK declares for its type; anything else it
/// carried is left behind. An unknown type or destination, a malformed rule or directory, and
/// a `setMode` outside [`PERMISSION_MODES`] (so `auto` and `bypassPermissions`) are refused.
pub fn rebuild_permission_update(update: &Value) -> Result<Value, String> {
    let refused = || "permission update is refused by the host".to_string();
    let text = |key: &str| update.get(key).and_then(Value::as_str);
    let destination = text("destination")
        .filter(|to| PERMISSION_DESTINATIONS.contains(to))
        .ok_or_else(refused)?;
    let list = |key: &str| {
        update
            .get(key)
            .and_then(Value::as_array)
            .ok_or_else(refused)
    };
    let rule = |rule: &Value| -> Result<Value, String> {
        let tool = str_field(rule, "toolName")
            .filter(|name| !name.is_empty())
            .ok_or_else(refused)?;
        let mut built = json!({"toolName": tool});
        match rule.get("ruleContent") {
            None => {}
            Some(Value::String(content)) => built["ruleContent"] = json!(content),
            Some(_) => return Err(refused()),
        }
        Ok(built)
    };
    match text("type") {
        Some(kind @ ("addRules" | "replaceRules" | "removeRules")) => {
            let behavior = text("behavior")
                .filter(|b| matches!(*b, "allow" | "deny" | "ask"))
                .ok_or_else(refused)?;
            let rules = list("rules")?
                .iter()
                .map(rule)
                .collect::<Result<Vec<Value>, String>>()?;
            Ok(
                json!({"type": kind, "rules": rules, "behavior": behavior, "destination": destination}),
            )
        }
        Some("setMode") => {
            let mode = text("mode")
                .filter(|mode| PERMISSION_MODES.contains(mode))
                .ok_or_else(refused)?;
            Ok(json!({"type": "setMode", "mode": mode, "destination": destination}))
        }
        Some(kind @ ("addDirectories" | "removeDirectories")) => {
            let directories = list("directories")?;
            if !directories.iter().all(Value::is_string) {
                return Err(refused());
            }
            Ok(json!({"type": kind, "directories": directories, "destination": destination}))
        }
        _ => Err(refused()),
    }
}

/// [`permission_allow_frame`] that also saves rules (`updatedPermissions`). Every update must
/// pass [`check_permission_update`]. No updates gives the plain allow frame.
pub fn permission_allow_with_updates_frame(
    request_id: &str,
    updated_input: &Value,
    updates: &[Value],
) -> Result<String, String> {
    if updates.is_empty() {
        return Ok(permission_allow_frame(request_id, updated_input));
    }
    let updates = updates
        .iter()
        .map(rebuild_permission_update)
        .collect::<Result<Vec<Value>, String>>()?;
    Ok(control_success_frame(
        request_id,
        json!({
            "behavior": "allow",
            "updatedInput": updated_input,
            "updatedPermissions": updates
        }),
    ))
}

/// Largest base64 text of one attachment.
pub const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
/// Largest text and base64 of one user message together.
pub const MAX_USER_CONTENT_BYTES: usize = 32 * 1024 * 1024;

/// One block of a user message. `data` is base64.
#[derive(Clone, PartialEq, Eq)]
pub enum UserContent {
    Text(String),
    Image { media_type: String, data: String },
    Document { media_type: String, data: String },
}

impl std::fmt::Debug for UserContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Prompts and attachments never reach a log line.
        match self {
            UserContent::Text(_) => f.write_str("UserContent::Text(<redacted>)"),
            UserContent::Image { .. } => f.write_str("UserContent::Image(<redacted>)"),
            UserContent::Document { .. } => f.write_str("UserContent::Document(<redacted>)"),
        }
    }
}

/// The `user` message of `content`. Refusals name the problem, never the content.
pub(crate) fn user_content_value(
    content: &[UserContent],
    uuid: Option<&str>,
) -> Result<Value, String> {
    if content.is_empty() {
        return Err("user content must not be empty".into());
    }
    let mut total = 0usize;
    let mut blocks = Vec::with_capacity(content.len());
    for block in content {
        let (kind, media_type, data) = match block {
            UserContent::Text(text) => {
                total = total.saturating_add(text.len());
                blocks.push(json!({"type": "text", "text": text}));
                continue;
            }
            UserContent::Image { media_type, data } => {
                if !media_type.starts_with("image/") {
                    return Err("image media type must be image/*".into());
                }
                ("image", media_type, data)
            }
            UserContent::Document { media_type, data } => {
                if media_type != "application/pdf" {
                    return Err("document media type must be application/pdf".into());
                }
                ("document", media_type, data)
            }
        };
        if data.len() > MAX_ATTACHMENT_BYTES {
            return Err("attachment is over the size limit".into());
        }
        let base64 = !data.is_empty()
            && data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
        if !base64 {
            return Err("attachment data must be base64".into());
        }
        total = total.saturating_add(data.len());
        blocks.push(json!({
            "type": kind,
            "source": {"type": "base64", "media_type": media_type, "data": data}
        }));
    }
    if total > MAX_USER_CONTENT_BYTES {
        return Err("user message is over the size limit".into());
    }
    let mut message = json!({"type": "user", "message": {"role": "user", "content": blocks}});
    message["uuid"] = Value::String(match uuid {
        Some(uuid) => {
            check_id("uuid", uuid)?;
            uuid.to_string()
        }
        None => rightkit_agent_engine_protocol::uuid_v7(),
    });
    Ok(message)
}

/// One stdin frame carrying a user turn of text, images and documents, without a line break.
/// [`user_turn_frame`] stays the text-only form.
pub fn user_content_frame(content: &[UserContent], uuid: Option<&str>) -> Result<String, String> {
    user_content_value(content, uuid).map(|message| message.to_string())
}

/// How much counting `get_context_usage` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextDetail {
    Summary,
    Full,
}

/// A typed control request about the running session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlQuery {
    ContextUsage { detail: Option<ContextDetail> },
    SessionCost,
    Usage { skip_behaviors: bool },
    ListModels,
    McpStatus,
    McpReconnect { server_name: String },
    McpToggle { server_name: String, enabled: bool },
}

/// The control request frame of `query`, without a line break.
pub fn control_query_frame(request_id: &str, query: &ControlQuery) -> Result<String, String> {
    let named = |name: &str| {
        if name.is_empty() || name.len() > 256 {
            Err("server name must be 1 to 256 bytes".to_string())
        } else {
            Ok(())
        }
    };
    let request = match query {
        ControlQuery::ContextUsage { detail } => {
            let mut request = json!({"subtype": "get_context_usage"});
            if let Some(detail) = detail {
                request["detail"] = json!(match detail {
                    ContextDetail::Summary => "summary",
                    ContextDetail::Full => "full",
                });
            }
            request
        }
        ControlQuery::SessionCost => json!({"subtype": "get_session_cost"}),
        ControlQuery::Usage { skip_behaviors } => {
            let mut request = json!({"subtype": "get_usage"});
            if *skip_behaviors {
                request["skip_behaviors"] = Value::Bool(true);
            }
            request
        }
        ControlQuery::ListModels => json!({"subtype": "list_models"}),
        ControlQuery::McpStatus => json!({"subtype": "mcp_status"}),
        ControlQuery::McpReconnect { server_name } => {
            named(server_name)?;
            json!({"subtype": "mcp_reconnect", "serverName": server_name})
        }
        ControlQuery::McpToggle {
            server_name,
            enabled,
        } => {
            named(server_name)?;
            json!({"subtype": "mcp_toggle", "serverName": server_name, "enabled": enabled})
        }
    };
    Ok(control_request_frame(request_id, request))
}

/// One category of the context window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextCategory {
    pub name: String,
    pub tokens: u64,
}

/// The `get_context_usage` answer (the totals and categories).
#[derive(Debug, Clone, PartialEq)]
pub struct ContextUsage {
    pub total_tokens: u64,
    pub max_tokens: u64,
    pub percentage: f64,
    pub model: String,
    pub categories: Vec<ContextCategory>,
}

/// The `get_usage` answer. `rate_limits` is passed through as sent.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionUsage {
    pub total_cost_usd: f64,
    pub subscription_type: Option<String>,
    pub rate_limits_available: bool,
    pub rate_limits: Value,
}

/// One server of the `mcp_status` answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerDetail {
    pub name: String,
    /// `connected`, `failed`, `needs-auth`, `pending` or `disabled`.
    pub status: String,
    pub error: Option<String>,
    pub scope: Option<String>,
    pub tools: Vec<String>,
}

/// The parsed answer to a [`ControlQuery`].
#[derive(Debug, Clone, PartialEq)]
pub enum ControlAnswer {
    ContextUsage(ContextUsage),
    /// As sent: the Agent SDK declares no response type for `get_session_cost`.
    SessionCost(Value),
    Usage(SessionUsage),
    /// As sent: the Agent SDK declares no response type for `list_models`.
    Models(Value),
    McpStatus(Vec<McpServerDetail>),
    /// A reconnect or toggle that succeeded.
    Done,
}

/// Parse the success payload that answers `query`. A missing required field is an error,
/// never a zero.
pub fn parse_control_answer(
    query: &ControlQuery,
    payload: &Value,
) -> Result<ControlAnswer, ParseError> {
    let missing = |field: &str| ParseError(format!("control answer: missing {field}"));
    let count = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(Value::as_u64)
            .ok_or_else(|| missing(key))
    };
    let list = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_array)
            .ok_or_else(|| missing(key))
    };
    Ok(match query {
        ControlQuery::ContextUsage { .. } => ControlAnswer::ContextUsage(ContextUsage {
            total_tokens: count(payload, "totalTokens")?,
            max_tokens: count(payload, "maxTokens")?,
            percentage: payload
                .get("percentage")
                .and_then(Value::as_f64)
                .ok_or_else(|| missing("percentage"))?,
            model: str_field(payload, "model").unwrap_or_default(),
            categories: list("categories")?
                .iter()
                .map(|item| {
                    Ok(ContextCategory {
                        name: str_field(item, "name").ok_or_else(|| missing("name"))?,
                        tokens: count(item, "tokens")?,
                    })
                })
                .collect::<Result<_, ParseError>>()?,
        }),
        ControlQuery::SessionCost => ControlAnswer::SessionCost(payload.clone()),
        ControlQuery::Usage { .. } => ControlAnswer::Usage(SessionUsage {
            total_cost_usd: payload
                .pointer("/session/total_cost_usd")
                .and_then(Value::as_f64)
                .ok_or_else(|| missing("session.total_cost_usd"))?,
            subscription_type: str_field(payload, "subscription_type"),
            rate_limits_available: payload
                .get("rate_limits_available")
                .and_then(Value::as_bool)
                .ok_or_else(|| missing("rate_limits_available"))?,
            rate_limits: payload.get("rate_limits").cloned().unwrap_or(Value::Null),
        }),
        ControlQuery::ListModels => ControlAnswer::Models(payload.clone()),
        ControlQuery::McpStatus => ControlAnswer::McpStatus(
            list("mcpServers")?
                .iter()
                .map(|item| {
                    Ok(McpServerDetail {
                        name: str_field(item, "name").ok_or_else(|| missing("name"))?,
                        status: str_field(item, "status").ok_or_else(|| missing("status"))?,
                        error: str_field(item, "error"),
                        scope: str_field(item, "scope"),
                        tools: item
                            .get("tools")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(|tool| str_field(tool, "name"))
                            .collect(),
                    })
                })
                .collect::<Result<_, ParseError>>()?,
        ),
        ControlQuery::McpReconnect { .. } | ControlQuery::McpToggle { .. } => ControlAnswer::Done,
    })
}

fn control_success_frame(request_id: &str, response: Value) -> String {
    json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": request_id, "response": response}
    })
    .to_string()
}

fn control_request_frame(request_id: &str, request: Value) -> String {
    json!({
        "type": "control_request",
        "request_id": request_id,
        "request": request
    })
    .to_string()
}

/// Process-wide counter behind [`next_request_id`].
static REQUEST_IDS: AtomicU64 = AtomicU64::new(1);

/// A control request id unique within this process: `rk-<kind>-<n>`.
pub fn next_request_id(kind: &str) -> String {
    next_request_id_with("rk", kind)
}

/// A control request id unique within this process: `<prefix>-<kind>-<n>`. The prefix lets a
/// host keep its own id shape (for example `coderight`). `prefix` must be non-empty and use
/// only ASCII letters, digits, `_` and `-`; a bad prefix falls back to `rk`.
pub fn next_request_id_with(prefix: &str, kind: &str) -> String {
    let shaped = !prefix.is_empty()
        && prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let prefix = if shaped { prefix } else { "rk" };
    format!(
        "{prefix}-{kind}-{}",
        REQUEST_IDS.fetch_add(1, Ordering::Relaxed)
    )
}

/// `initialize` control request, without a line break. `hooks` is passed through unchanged
/// when given. Unverified: the wire body follows the issue's description of the control
/// channel, not a recorded session.
pub fn initialize_frame(request_id: &str, hooks: Option<&Value>) -> String {
    let mut request = json!({"subtype": "initialize"});
    if let Some(hooks) = hooks {
        request["hooks"] = hooks.clone();
    }
    control_request_frame(request_id, request)
}

/// `set_model` control request, without a line break. `None` selects the default model.
/// Unverified: `null` as the default is an assumption, not a recorded reply.
pub fn set_model_frame(request_id: &str, model: Option<&str>) -> Result<String, String> {
    if let Some(model) = model {
        check_id("model", model)?;
    }
    Ok(control_request_frame(
        request_id,
        json!({"subtype": "set_model", "model": model}),
    ))
}

/// `set_max_thinking_tokens` control request, without a line break. `None` sends `null`.
pub fn set_max_thinking_tokens_frame(request_id: &str, max_thinking_tokens: Option<u32>) -> String {
    control_request_frame(
        request_id,
        json!({"subtype": "set_max_thinking_tokens", "max_thinking_tokens": max_thinking_tokens}),
    )
}

/// `set_permission_mode` control request, without a line break. `bypassPermissions` is refused.
/// Unverified: the subtype and field names follow the issue, not a recorded session.
pub fn set_permission_mode_frame(request_id: &str, mode: &str) -> Result<String, String> {
    check_permission_mode(mode)?;
    Ok(control_request_frame(
        request_id,
        json!({"subtype": "set_permission_mode", "mode": mode}),
    ))
}

/// Parse a `control_response` envelope into its request id and outcome. `None` when the
/// envelope has no request id or an unknown subtype; [`try_parse_control_response`] says why.
pub fn parse_control_response(value: &Value) -> Option<ControlResponse> {
    try_parse_control_response(value).ok()
}

/// Parse a `control_response` envelope, or say why it is not usable. A host that treats a
/// malformed answer as a protocol failure uses this form: a missing `response` object, a
/// missing or empty `request_id`, and an unknown or missing `subtype` each yield a
/// [`ParseError`]. The error arm reads an `error` string, as the issue describes.
pub fn try_parse_control_response(value: &Value) -> Result<ControlResponse, ParseError> {
    let response = value
        .get("response")
        .ok_or_else(|| ParseError("control_response: missing response".into()))?;
    let request_id = str_field(response, "request_id")
        .filter(|id| !id.is_empty())
        .ok_or_else(|| ParseError("control_response: missing request_id".into()))?;
    let subtype = response
        .get("subtype")
        .and_then(Value::as_str)
        .ok_or_else(|| ParseError("control_response: missing subtype".into()))?;
    let outcome = match subtype {
        "success" => ControlOutcome::Success {
            payload: response.get("response").cloned().unwrap_or(Value::Null),
        },
        "error" => ControlOutcome::Error {
            message: str_field(response, "error").unwrap_or_default(),
        },
        other => {
            return Err(ParseError(format!(
                "control_response: unknown subtype {other}"
            )));
        }
    };
    Ok(ControlResponse {
        request_id,
        outcome,
    })
}

/// Account identity from the `initialize` answer. Read from `account` (the Agent SDK shape)
/// or `accountInfo` (the earlier shape), whichever is present. Unverified key names: `email`,
/// `organization` (or `org`), `plan`, `subscriptionType`, `tokenSource` and `apiKeySource`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeAccountIdentity {
    pub email: Option<String>,
    pub organization: Option<String>,
    pub plan: Option<String>,
    /// Subscription tier the account reports (`subscriptionType`), for example `max`.
    pub subscription_type: Option<String>,
    /// Where the credential came from, as the CLI names it (`tokenSource`).
    pub token_source: Option<String>,
    /// Where the API key came from, as the CLI names it (`apiKeySource`).
    pub api_key_source: Option<String>,
}

/// The typed `initialize` answer. Unverified: `models` is read as strings or as objects
/// with a `value` field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InitializeResponse {
    pub account: Option<ClaudeAccountIdentity>,
    pub models: Vec<String>,
    /// The effort support of each model reported as an object.
    pub model_efforts: Vec<ModelEffort>,
    /// The slash commands the session offers.
    pub commands: Vec<SlashCommand>,
}

/// Which effort levels one model takes (`supportsEffort`, `supportedEffortLevels`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelEffort {
    /// The model id, as listed in [`InitializeResponse::models`].
    pub model: String,
    /// `None` when the CLI did not say.
    pub supports_effort: Option<bool>,
    pub supported_levels: Vec<String>,
}

/// One entry of the `initialize` answer's `commands`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    pub argument_hint: String,
}

/// Parse the success payload of an `initialize` control response.
pub fn parse_initialize_response(payload: &Value) -> InitializeResponse {
    let account = payload
        .get("account")
        .or_else(|| payload.get("accountInfo"))
        .map(|info| ClaudeAccountIdentity {
            email: str_field(info, "email"),
            organization: str_field(info, "organization").or_else(|| str_field(info, "org")),
            plan: str_field(info, "plan"),
            subscription_type: str_field(info, "subscriptionType"),
            token_source: str_field(info, "tokenSource"),
            api_key_source: str_field(info, "apiKeySource"),
        });
    let models: Vec<String> = payload
        .get("models")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .map(str::to_string)
                        .or_else(|| str_field(item, "value"))
                })
                .collect()
        })
        .unwrap_or_default();
    let model_efforts = payload
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(ModelEffort {
                model: str_field(item, "value")?,
                supports_effort: item.get("supportsEffort").and_then(Value::as_bool),
                supported_levels: string_array(item, "supportedEffortLevels"),
            })
        })
        .collect();
    let commands = payload
        .get("commands")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(SlashCommand {
                name: str_field(item, "name")?,
                description: str_field(item, "description").unwrap_or_default(),
                argument_hint: str_field(item, "argumentHint").unwrap_or_default(),
            })
        })
        .collect();
    InitializeResponse {
        account,
        models,
        model_efforts,
        commands,
    }
}

/// The typed interrupt answer. `queued_user_messages` counts the messages the CLI reports as
/// queued when the turn was interrupted; `pending` holds those messages as sent, so a host can
/// re-queue them. Unverified key name (`queuedUserMessages`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InterruptReceipt {
    pub queued_user_messages: u64,
    pub pending: Vec<Value>,
}

/// Parse an interrupt answer. `None` unless the session advertised
/// [`INTERRUPT_RECEIPT_CAPABILITY`] in `system/init`.
pub fn parse_interrupt_receipt(
    payload: &Value,
    capabilities: &[String],
) -> Option<InterruptReceipt> {
    if !capabilities
        .iter()
        .any(|capability| capability == INTERRUPT_RECEIPT_CAPABILITY)
    {
        return None;
    }
    let pending: Vec<Value> = payload
        .get("queuedUserMessages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Some(InterruptReceipt {
        queued_user_messages: pending.len() as u64,
        pending,
    })
}

/// A `can_use_tool` request: what the CLI asks the host to decide. Field names follow the
/// issue; the wire placement of `tool_use_id`, `agent_id` and `blocked_path` is unverified.
#[derive(Debug, Clone, PartialEq)]
pub struct CanUseTool {
    pub request_id: String,
    pub tool_name: String,
    pub input: Value,
    pub tool_use_id: Option<String>,
    pub agent_id: Option<String>,
    pub blocked_path: Option<String>,
    /// The CLI's wording, reason and suggested rules.
    pub details: ApprovalDetails,
}

/// Parse a `control_request` with subtype `can_use_tool`. `None` for any other message.
pub fn parse_can_use_tool(value: &Value) -> Option<CanUseTool> {
    let request = value.get("request")?;
    if request.get("subtype").and_then(Value::as_str) != Some("can_use_tool") {
        return None;
    }
    Some(CanUseTool {
        request_id: str_field(value, "request_id").unwrap_or_default(),
        tool_name: str_field(request, "tool_name").unwrap_or_default(),
        input: request.get("input").cloned().unwrap_or(Value::Null),
        tool_use_id: str_field(request, "tool_use_id"),
        agent_id: str_field(request, "agent_id"),
        blocked_path: str_field(request, "blocked_path"),
        details: approval_details(request),
    })
}

fn approval_details(request: &Value) -> ApprovalDetails {
    let flag = |key: &str| request.get(key).and_then(Value::as_bool).unwrap_or(false);
    ApprovalDetails {
        title: str_field(request, "title"),
        display_name: str_field(request, "display_name"),
        description: str_field(request, "description"),
        decision_reason: str_field(request, "decision_reason"),
        decision_reason_type: str_field(request, "decision_reason_type"),
        mcp_server: request.get("mcp_server").filter(|v| !v.is_null()).cloned(),
        requires_user_interaction: flag("requires_user_interaction"),
        default_to_no: flag("default_to_no"),
        non_blocking: flag("non_blocking"),
        permission_suggestions: request
            .get("permission_suggestions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|update| rebuild_permission_update(update).ok())
            .collect(),
    }
}

/// The host's answer to a `can_use_tool` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionAnswer {
    Allow,
    /// `message` is shown to the model; `None` uses "Denied by the host".
    Deny {
        message: Option<String>,
    },
}

/// A decision ready to send back to the CLI.
#[derive(Debug, Clone, PartialEq)]
pub enum PermissionDecision {
    Allow { updated_input: Value },
    Deny { message: String },
}

impl PermissionDecision {
    /// Build the decision for a host answer. Allow runs the tool with the original input.
    pub fn from_answer(answer: PermissionAnswer, original_input: &Value) -> Self {
        match answer {
            PermissionAnswer::Allow => PermissionDecision::Allow {
                updated_input: original_input.clone(),
            },
            PermissionAnswer::Deny { message } => PermissionDecision::Deny {
                message: message.unwrap_or_else(|| "Denied by the host".to_string()),
            },
        }
    }

    /// The control response that carries this decision, without a line break.
    pub fn frame(&self, request_id: &str) -> String {
        match self {
            PermissionDecision::Allow { updated_input } => {
                permission_allow_frame(request_id, updated_input)
            }
            PermissionDecision::Deny { message } => {
                permission_deny_frame(request_id, message, false)
            }
        }
    }
}

fn no_answer() -> PermissionDecision {
    PermissionDecision::Deny {
        message: NO_ANSWER_MESSAGE.to_string(),
    }
}

/// Wait for the host's answer to this request and fail closed. No thread is spawned.
/// The host creates one answer channel per request, dispatches `request` itself, and owns
/// the producer's cancellation & cleanup. Passing a receiver does not transfer producer
/// lifecycle ownership into this crate. Do not reuse an answer channel for other requests.
///
/// No receiver, timeout (use [`DEFAULT_PERMISSION_TIMEOUT`]) or disconnect yields denial.
/// The receiver is consumed, so a late producer send fails after this call returns. Hosts
/// must still cancel/join their own pending work; a failed send does not stop that work.
pub fn answer_can_use_tool(
    request: &CanUseTool,
    answer: Option<Receiver<PermissionAnswer>>,
    timeout: Duration,
) -> PermissionDecision {
    let Some(answer) = answer else {
        return no_answer();
    };
    match answer.recv_timeout(timeout) {
        Ok(answer) => PermissionDecision::from_answer(answer, &request.input),
        Err(_) => no_answer(),
    }
}

/// Async form of [`answer_can_use_tool`] for hosts on a tokio runtime. The host creates a
/// `tokio::sync::oneshot` channel per request and sends the answer on it. The wait is bounded
/// by `timeout`; no receiver, a timeout, or a dropped sender yields the same fail-closed denial
/// (`NO_ANSWER_MESSAGE`). Nothing is spawned here.
#[cfg(any(feature = "driver_host", feature = "agent_host"))]
pub async fn answer_can_use_tool_async(
    request: &CanUseTool,
    answer: Option<tokio::sync::oneshot::Receiver<PermissionAnswer>>,
    timeout: Duration,
) -> PermissionDecision {
    let Some(answer) = answer else {
        return no_answer();
    };
    match tokio::time::timeout(timeout, answer).await {
        Ok(Ok(answer)) => PermissionDecision::from_answer(answer, &request.input),
        Ok(Err(_)) | Err(_) => no_answer(),
    }
}

/// Make `args` ask the host about permissions. Idempotent: an existing permission-prompt
/// flag is set to the stdio channel and never duplicated.
pub fn enable_permission_prompt(args: &mut Vec<String>) {
    match args.iter().position(|arg| arg == HOST_PROMPT_ARG.0) {
        Some(index) => match args.get_mut(index + 1) {
            Some(value) => *value = HOST_PROMPT_ARG.1.to_string(),
            None => args.push(HOST_PROMPT_ARG.1.to_string()),
        },
        None => args.extend([HOST_PROMPT_ARG.0.to_string(), HOST_PROMPT_ARG.1.to_string()]),
    }
}

/// Stateful line parser. State tracks subagent tool ids so a later `tool_result` for a
/// `Task` call yields [`AgentEvent::SubagentFinished`].
#[derive(Debug, Default)]
pub struct StreamParser {
    subagents: HashSet<String>,
    policy: UnknownPolicy,
    /// `can_use_tool` request ids seen and not withdrawn.
    approvals: HashSet<String>,
    /// The `error` of the turn's last main-thread assistant message.
    reply_error: Option<AssistantError>,
}

impl StreamParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// A parser with the given unknown-message policy.
    pub fn with_policy(policy: UnknownPolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    /// Parse one NDJSON line into zero or more events. `Err` for malformed JSON, a line that
    /// is not an object with a `type`, or (under [`UnknownPolicy::FailClosed`]) a line of an
    /// unknown required kind; see [`ParseError::unknown_required_method`].
    pub fn parse_line(&mut self, line: &str) -> Result<Vec<AgentEvent>, ParseError> {
        let value: Value =
            serde_json::from_str(line).map_err(|error| ParseError(error.to_string()))?;
        let message_type = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| ParseError("missing type".into()))?
            .to_string();
        if self.policy == UnknownPolicy::FailClosed {
            if let Some(method) = unknown_required_method(&value, &message_type) {
                return Err(ParseError::unknown_required(&method));
            }
            if message_type == "system" {
                // A system message without its identity is refused, never defaulted.
                let subtype = value.get("subtype").and_then(Value::as_str);
                let Some(subtype) = subtype.filter(|s| !s.is_empty()) else {
                    return Err(ParseError("system message missing subtype".into()));
                };
                let has_session = str_field(&value, "session_id").is_some_and(|s| !s.is_empty());
                if subtype == "init" && !has_session {
                    return Err(ParseError("system init missing session_id".into()));
                }
            }
        }
        let parent = parent_tool_use_id(&value);
        let mut events = Vec::new();
        match message_type.as_str() {
            "system" => self.system(&value, &mut events),
            "stream_event" => match parent {
                None => stream_event(&value, &mut events),
                Some(parent) => subagent_stream_event(&value, parent, &mut events),
            },
            "assistant" => self.assistant(&value, parent, &mut events),
            "user" => self.user(&value, parent, &mut events),
            "result" => {
                let mut summary = parse_result_summary(&value);
                summary.assistant_error = self.reply_error.take();
                events.push(AgentEvent::ResultDetail(Box::new(summary)));
                events.push(result_event(&value));
            }
            "control_request" => {
                control_request(&value, &mut events);
                for event in &events {
                    if let AgentEvent::ApprovalRequested { id, .. } = event {
                        self.approvals.insert(id.clone());
                    }
                }
            }
            "control_response" => {
                events.extend(parse_control_response(&value).map(AgentEvent::ControlResponse));
            }
            "rate_limit_event" => {
                events.push(AgentEvent::RateLimit(Box::new(parse_rate_limit(&value))))
            }
            // A withdrawal of a request this parser never saw is ignored.
            "control_cancel_request" => {
                if let Some(request_id) = str_field(&value, "request_id") {
                    if self.approvals.remove(&request_id) {
                        events.push(AgentEvent::ApprovalWithdrawn { request_id });
                    }
                }
            }
            "keep_alive" => {}
            "tool_progress" => events.push(AgentEvent::Notice(SessionNotice::ToolProgress {
                tool_use_id: str_field(&value, "tool_use_id"),
                tool_name: str_field(&value, "tool_name"),
                parent_tool_use_id: parent,
                task_id: str_field(&value, "task_id"),
                elapsed_seconds: value
                    .get("elapsed_time_seconds")
                    .and_then(Value::as_f64)
                    .map(|seconds| seconds as u64),
            })),
            "tool_use_summary" => events.push(AgentEvent::Notice(SessionNotice::ToolUseSummary {
                summary: str_field(&value, "summary").unwrap_or_default(),
                tool_use_ids: string_array(&value, "preceding_tool_use_ids"),
            })),
            _ => events.push(AgentEvent::Unknown { raw: value }),
        }
        Ok(events)
    }

    fn system(&mut self, value: &Value, events: &mut Vec<AgentEvent>) {
        match value.get("subtype").and_then(Value::as_str) {
            Some("init") => {
                let session_id = str_field(value, "session_id").unwrap_or_default();
                let tools = string_array(value, "tools");
                let model = str_field(value, "model");
                let permission_mode = str_field(value, "permissionMode");
                events.push(AgentEvent::Init {
                    session_id: session_id.clone(),
                    model: model.clone(),
                    tools: tools.clone(),
                    permission_mode: permission_mode.clone(),
                });
                events.push(AgentEvent::SessionInit(Box::new(SessionInit {
                    session_id,
                    model,
                    cwd: str_field(value, "cwd"),
                    tools,
                    permission_mode,
                    capabilities: string_array(value, "capabilities"),
                    mcp_servers: mcp_servers(value),
                    claude_code_version: str_field(value, "claude_code_version"),
                    api_key_source: str_field(value, "apiKeySource"),
                    effort: str_field(value, "effort"),
                })));
            }
            Some("compact_boundary") => {
                events.push(AgentEvent::Compacted);
                events.extend(system_notice(value).map(AgentEvent::Notice));
            }
            Some("hook_started" | "hook_response" | "thinking_tokens") => {}
            _ => events.push(match system_notice(value) {
                Some(notice) => AgentEvent::Notice(notice),
                None => AgentEvent::Unknown { raw: value.clone() },
            }),
        }
    }

    fn assistant(&mut self, value: &Value, parent: Option<String>, events: &mut Vec<AgentEvent>) {
        let message = value.get("message");
        let blocks = message
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array);
        // Every tool_use block of the message is emitted, not only the first one.
        for block in blocks.into_iter().flatten() {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => events.push(AgentEvent::Text {
                    text: str_field(block, "text").unwrap_or_default(),
                    parent_tool_use_id: parent.clone(),
                }),
                Some("thinking") => events.push(AgentEvent::Thinking {
                    text: str_field(block, "thinking").unwrap_or_default(),
                    parent_tool_use_id: parent.clone(),
                }),
                // Encrypted thinking has nothing to show, but the line is thinking, not an
                // empty reply.
                Some("redacted_thinking") => events.push(AgentEvent::Thinking {
                    text: String::new(),
                    parent_tool_use_id: parent.clone(),
                }),
                // Calls the API runs itself, and their answers, stay on the assistant message.
                Some("server_tool_use" | "mcp_tool_use") => events.push(AgentEvent::ToolUse {
                    id: str_field(block, "id").unwrap_or_default(),
                    name: block_tool_name(block).unwrap_or_default(),
                    input: block.get("input").cloned().unwrap_or(Value::Null),
                    parent_tool_use_id: parent.clone(),
                }),
                Some(kind) if kind.ends_with("_tool_result") => {
                    let id = str_field(block, "tool_use_id").unwrap_or_default();
                    let is_error = server_result_failed(block);
                    events.push(AgentEvent::ToolResultContent {
                        id: id.clone(),
                        is_error,
                        content: server_result_text(block),
                        parent_tool_use_id: parent.clone(),
                    });
                    events.push(AgentEvent::ToolResult {
                        id,
                        is_error,
                        parent_tool_use_id: parent.clone(),
                    });
                }
                Some("tool_use") => {
                    let id = str_field(block, "id").unwrap_or_default();
                    let name = str_field(block, "name").unwrap_or_default();
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    if SUBAGENT_TOOLS.contains(&name.as_str()) {
                        self.subagents.insert(id.clone());
                        events.push(AgentEvent::SubagentStarted {
                            id: id.clone(),
                            description: input
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            parent_tool_use_id: parent.clone(),
                        });
                    }
                    events.push(AgentEvent::ToolUse {
                        id,
                        name,
                        input,
                        parent_tool_use_id: parent.clone(),
                    });
                }
                _ => {}
            }
        }
        if let Some(usage) = message.and_then(|m| m.get("usage")) {
            events.push(AgentEvent::Usage {
                usage: usage_counts(usage),
            });
        }
        let error = assistant_error(value);
        if parent.is_none() {
            // A later good reply clears an earlier error.
            self.reply_error = error;
        }
        if let Some(error) = error {
            events.push(AgentEvent::AssistantError {
                error,
                parent_tool_use_id: parent,
            });
        }
    }

    fn user(&mut self, value: &Value, parent: Option<String>, events: &mut Vec<AgentEvent>) {
        let blocks = value
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array);
        for block in blocks.into_iter().flatten() {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let id = str_field(block, "tool_use_id").unwrap_or_default();
            let is_error = block
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            events.push(AgentEvent::ToolResultContent {
                id: id.clone(),
                is_error,
                content: tool_result_text(block),
                parent_tool_use_id: parent.clone(),
            });
            events.push(AgentEvent::ToolResult {
                id: id.clone(),
                is_error,
                parent_tool_use_id: parent.clone(),
            });
            if self.subagents.remove(&id) {
                events.push(AgentEvent::SubagentFinished { id, is_error });
            }
        }
    }
}

/// The unknown-message classifier behind [`UnknownPolicy::FailClosed`]. Returns the refused
/// kind, or `None` when the line may be handled.
fn unknown_required_method(value: &Value, message_type: &str) -> Option<String> {
    if !KNOWN_MESSAGE_TYPES.contains(&message_type) {
        return Some(message_type.to_string());
    }
    if message_type != "system" {
        return None;
    }
    let subtype = value.get("subtype").and_then(Value::as_str).unwrap_or("");
    if matches!(subtype, "init" | "compact_boundary") {
        return None;
    }
    if TELEMETRY_SUBTYPES.contains(&subtype) || subtype.starts_with("task_") {
        return None;
    }
    let named_required = REQUIRED_SUBTYPE_WORDS
        .iter()
        .any(|word| subtype.contains(word));
    // A key counts only when it carries a value: `"tool_use_id": null` is no required payload.
    let carries_required = value.as_object().is_some_and(|object| {
        REQUIRED_PAYLOAD_KEYS
            .iter()
            .any(|key| object.get(*key).is_some_and(|present| !present.is_null()))
    });
    if named_required || carries_required {
        Some(format!("system:{subtype}"))
    } else {
        None
    }
}

fn stream_event(value: &Value, events: &mut Vec<AgentEvent>) {
    let Some(event) = value.get("event") else {
        return;
    };
    let index = event.get("index").and_then(Value::as_u64);
    match event.get("type").and_then(Value::as_str) {
        Some("content_block_start") => {
            let block = event.get("content_block");
            events.push(AgentEvent::ContentBlockStart {
                index,
                block_type: block.and_then(|b| str_field(b, "type")).unwrap_or_default(),
                id: block.and_then(|b| str_field(b, "id")),
                name: block.and_then(block_tool_name),
            });
        }
        Some("content_block_delta") => {
            let delta = event.get("delta");
            let field = |key: &str| {
                delta
                    .and_then(|d| d.get(key))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            match delta.and_then(|d| d.get("type")).and_then(Value::as_str) {
                Some("text_delta") => {
                    let text = field("text");
                    events.push(AgentEvent::TextDelta { text: text.clone() });
                    events.push(AgentEvent::TextBlockDelta { index, text });
                }
                Some("thinking_delta") => {
                    let text = field("thinking");
                    if !text.is_empty() {
                        events.push(AgentEvent::ThinkingDelta { index, text });
                    }
                }
                Some("input_json_delta") => {
                    let partial_json = field("partial_json");
                    if !partial_json.is_empty() {
                        events.push(AgentEvent::ToolArgumentsDelta {
                            index,
                            partial_json,
                        });
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

/// A subagent's partial-message events, each wrapped with its parent. `TextDelta` is left out:
/// `TextBlockDelta` carries the same text.
fn subagent_stream_event(value: &Value, parent: String, events: &mut Vec<AgentEvent>) {
    let mut inner = Vec::new();
    stream_event(value, &mut inner);
    events.extend(
        inner
            .into_iter()
            .filter(|event| !matches!(event, AgentEvent::TextDelta { .. }))
            .map(|event| AgentEvent::SubagentStreamEvent {
                parent_tool_use_id: parent.clone(),
                event: Box::new(event),
            }),
    );
}

fn control_request(value: &Value, events: &mut Vec<AgentEvent>) {
    let request = value.get("request");
    if request
        .and_then(|r| r.get("subtype"))
        .and_then(Value::as_str)
        == Some("can_use_tool")
    {
        let text = |key: &str| request.and_then(|r| str_field(r, key));
        events.push(AgentEvent::ApprovalRequested {
            id: str_field(value, "request_id").unwrap_or_default(),
            tool: text("tool_name").unwrap_or_default(),
            input: request
                .and_then(|r| r.get("input"))
                .cloned()
                .unwrap_or(Value::Null),
            tool_use_id: text("tool_use_id"),
            agent_id: text("agent_id"),
            blocked_path: text("blocked_path"),
            details: Box::new(request.map(approval_details).unwrap_or_default()),
        });
    } else if let Some((request_id, subtype)) = parse_unhandled_control_request(value) {
        events.push(AgentEvent::UnhandledControlRequest {
            request_id,
            subtype,
        });
    }
}

/// The `error` of an assistant message.
fn assistant_error(value: &Value) -> Option<AssistantError> {
    let error = value.get("error").filter(|error| error.is_string())?;
    Some(serde_json::from_value(error.clone()).unwrap_or(AssistantError::Unknown))
}

/// The rate-limit report of a `rate_limit_event`. The fields are read from `rate_limit_info`
/// when present, otherwise from the message itself; the names match `SDKRateLimitInfo` in the
/// Agent SDK's `sdk.d.ts` (0.3.351).
pub fn parse_rate_limit(value: &Value) -> RateLimitInfo {
    let info = value.get("rate_limit_info").unwrap_or(value);
    RateLimitInfo {
        status: str_field(info, "status").unwrap_or_default(),
        rate_limit_type: str_field(info, "rateLimitType"),
        resets_at: info.get("resetsAt").and_then(Value::as_u64),
        utilization: info.get("utilization").and_then(Value::as_f64),
        overage_status: str_field(info, "overageStatus"),
        error_code: str_field(info, "errorCode"),
        overage_resets_at: info.get("overageResetsAt").and_then(Value::as_u64),
        overage_disabled_reason: str_field(info, "overageDisabledReason"),
        is_using_overage: info.get("isUsingOverage").and_then(Value::as_bool),
        overage_in_use: info.get("overageInUse").and_then(Value::as_bool),
        overage_enabled: info.get("overageEnabled").and_then(Value::as_bool),
        surpassed_threshold: info.get("surpassedThreshold").and_then(Value::as_f64),
        limit_scope: str_field(info, "limitScope"),
        can_user_purchase_credits: info.get("canUserPurchaseCredits").and_then(Value::as_bool),
        has_chargeable_saved_payment_method: info
            .get("hasChargeableSavedPaymentMethod")
            .and_then(Value::as_bool),
    }
}

fn u64_field(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

fn system_notice(value: &Value) -> Option<SessionNotice> {
    Some(match value.get("subtype").and_then(Value::as_str)? {
        "api_retry" => SessionNotice::ApiRetry {
            attempt: u64_field(value, "attempt"),
            max_retries: u64_field(value, "max_retries"),
            retry_delay_ms: value
                .get("retry_delay_ms")
                .and_then(Value::as_f64)
                .map(|delay| delay as u64),
            error_status: u64_field(value, "error_status")
                .and_then(|status| u16::try_from(status).ok()),
            error: assistant_error(value),
        },
        "session_writes_lost" => SessionNotice::SessionWritesLost,
        "model_refusal_fallback" | "model_refusal_no_fallback" => SessionNotice::ModelRefusal {
            original_model: str_field(value, "original_model"),
            fallback_model: str_field(value, "fallback_model"),
            direction: str_field(value, "direction"),
            category: str_field(value, "api_refusal_category"),
            explanation: str_field(value, "api_refusal_explanation"),
            message: str_field(value, "content"),
            retracted_message_uuids: string_array(value, "retracted_message_uuids"),
        },
        "task_started" => SessionNotice::TaskStarted {
            task_id: str_field(value, "task_id")?,
            tool_use_id: str_field(value, "tool_use_id"),
            description: str_field(value, "description"),
            task_type: str_field(value, "task_type"),
        },
        "task_progress" => SessionNotice::TaskProgress {
            task_id: str_field(value, "task_id")?,
            tool_use_id: str_field(value, "tool_use_id"),
            description: str_field(value, "description"),
            last_tool_name: str_field(value, "last_tool_name"),
            summary: str_field(value, "summary"),
            usage: task_usage(value),
        },
        "task_updated" => {
            let patch = value.get("patch").unwrap_or(&Value::Null);
            SessionNotice::TaskUpdated {
                task_id: str_field(value, "task_id")?,
                status: str_field(patch, "status"),
                description: str_field(patch, "description"),
                error: str_field(patch, "error"),
                is_backgrounded: patch.get("is_backgrounded").and_then(Value::as_bool),
            }
        }
        "task_notification" => SessionNotice::TaskNotification {
            task_id: str_field(value, "task_id")?,
            tool_use_id: str_field(value, "tool_use_id"),
            status: str_field(value, "status"),
            summary: str_field(value, "summary"),
            output_file: str_field(value, "output_file"),
            usage: task_usage(value),
        },
        "background_tasks_changed" => SessionNotice::BackgroundTasksChanged {
            tasks: value
                .get("tasks")?
                .as_array()?
                .iter()
                .filter_map(|task| {
                    Some(BackgroundTask {
                        task_id: str_field(task, "task_id")?,
                        task_type: str_field(task, "task_type"),
                        description: str_field(task, "description"),
                    })
                })
                .collect(),
        },
        "notification" => SessionNotice::Notification {
            key: str_field(value, "key"),
            text: str_field(value, "text")?,
            priority: str_field(value, "priority"),
        },
        "status" => SessionNotice::Status {
            status: str_field(value, "status"),
            permission_mode: str_field(value, "permissionMode"),
            compact_result: str_field(value, "compact_result"),
            compact_error: str_field(value, "compact_error"),
        },
        "compact_boundary" => {
            let meta = value.get("compact_metadata")?;
            SessionNotice::CompactBoundary {
                trigger: str_field(meta, "trigger"),
                pre_tokens: u64_field(meta, "pre_tokens"),
                post_tokens: u64_field(meta, "post_tokens"),
                duration_ms: u64_field(meta, "duration_ms"),
            }
        }
        _ => return None,
    })
}

fn task_usage(value: &Value) -> TaskUsage {
    let usage = value.get("usage").unwrap_or(&Value::Null);
    TaskUsage {
        total_tokens: u64_field(usage, "total_tokens"),
        tool_uses: u64_field(usage, "tool_uses"),
        duration_ms: u64_field(usage, "duration_ms"),
    }
}

/// The detail of a `result` message: failure text, usage and per-model usage. `interrupted`
/// is set for `terminal_reason` `aborted_streaming` or `aborted_tools`, and for subtype
/// `interrupted`, the subtype the session fixtures use for a host interrupt.
pub fn parse_result_summary(value: &Value) -> ResultSummary {
    let subtype = str_field(value, "subtype").unwrap_or_default();
    let is_error = value
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let errors: Vec<String> = value
        .get("errors")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .map(str::to_string)
                        .or_else(|| str_field(item, "message"))
                })
                .collect::<Vec<String>>()
        })
        .unwrap_or_default();
    let failure_message = if !errors.is_empty() {
        Some(errors.join("\n"))
    } else if is_error {
        str_field(value, "result")
    } else {
        None
    };
    let model_usage: BTreeMap<String, UsageCounts> = value
        .get("modelUsage")
        .and_then(Value::as_object)
        .map(|models| {
            models
                .iter()
                .map(|(name, usage)| (name.clone(), model_usage_counts(usage)))
                .collect::<BTreeMap<String, UsageCounts>>()
        })
        .unwrap_or_default();
    ResultSummary {
        interrupted: subtype == "interrupted"
            || matches!(
                value.get("terminal_reason").and_then(Value::as_str),
                Some("aborted_streaming" | "aborted_tools")
            ),
        is_error,
        failure_message,
        usage: value.get("usage").map(usage_counts),
        model_usage,
        subtype,
        stop_reason: str_field(value, "stop_reason"),
        terminal_reason: str_field(value, "terminal_reason"),
        api_error_status: value
            .get("api_error_status")
            .and_then(Value::as_u64)
            .and_then(|status| u16::try_from(status).ok()),
        assistant_error: None,
        structured_output: value
            .get("structured_output")
            .filter(|output| !output.is_null())
            .cloned(),
    }
}

fn result_event(value: &Value) -> AgentEvent {
    let denials = value
        .get("permission_denials")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| PermissionDenial {
                    tool: str_field(item, "tool_name").unwrap_or_default(),
                    tool_use_id: str_field(item, "tool_use_id"),
                    input: item.get("tool_input").cloned().unwrap_or(Value::Null),
                })
                .collect()
        })
        .unwrap_or_default();
    AgentEvent::Result {
        cost_usd: value.get("total_cost_usd").and_then(Value::as_f64),
        duration_ms: value.get("duration_ms").and_then(Value::as_u64),
        num_turns: value.get("num_turns").and_then(Value::as_u64),
        permission_denials: denials,
        is_error: value
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        subtype: str_field(value, "subtype").unwrap_or_default(),
    }
}

/// Text of a `tool_result` block. A string content is returned as is; an array content
/// contributes its `text` parts joined with newlines.
fn tool_result_text(block: &Value) -> String {
    match block.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<Vec<&str>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn server_result_failed(block: &Value) -> bool {
    block.get("is_error").and_then(Value::as_bool) == Some(true)
        || block
            .get("content")
            .and_then(|content| content.get("type"))
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.ends_with("_error"))
}

/// The text of a server tool's answer, or else the answer as JSON without the encrypted
/// fields only the API can read.
fn server_result_text(block: &Value) -> String {
    let text = tool_result_text(block);
    if !text.is_empty() {
        return text;
    }
    let Some(mut content) = block.get("content").cloned() else {
        return String::new();
    };
    drop_encrypted(&mut content);
    content.to_string()
}

fn drop_encrypted(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|key, _| !key.starts_with("encrypted_"));
            map.values_mut().for_each(drop_encrypted);
        }
        Value::Array(items) => items.iter_mut().for_each(drop_encrypted),
        _ => {}
    }
}

fn mcp_servers(value: &Value) -> Vec<McpServerStatus> {
    value
        .get("mcp_servers")
        .or_else(|| value.get("mcpServers"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| McpServerStatus {
                    name: str_field(item, "name").unwrap_or_default(),
                    status: str_field(item, "status").unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn string_array(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn usage_counts(usage: &Value) -> UsageCounts {
    let get = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    UsageCounts {
        input: get("input_tokens"),
        output: get("output_tokens"),
        cache_read: get("cache_read_input_tokens"),
        cache_write: get("cache_creation_input_tokens"),
    }
}

/// Per-model usage uses camelCase keys, as `ModelUsage` in the Agent SDK's `sdk.d.ts` does.
fn model_usage_counts(usage: &Value) -> UsageCounts {
    let get = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    UsageCounts {
        input: get("inputTokens"),
        output: get("outputTokens"),
        cache_read: get("cacheReadInputTokens"),
        cache_write: get("cacheCreationInputTokens"),
    }
}

fn parent_tool_use_id(value: &Value) -> Option<String> {
    value
        .get("parent_tool_use_id")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// A block's tool name. A connector call carries its server apart; it is put in the name, as
/// for any MCP tool, so that two servers' same-named tools stay apart.
fn block_tool_name(block: &Value) -> Option<String> {
    let name = str_field(block, "name")?;
    match str_field(block, "server_name") {
        Some(server) if !server.is_empty() && !name.is_empty() => {
            Some(format!("mcp__{server}__{name}"))
        }
        _ => Some(name),
    }
}

fn str_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strict(line: &str) -> Result<Vec<AgentEvent>, ParseError> {
        StreamParser::with_policy(UnknownPolicy::FailClosed).parse_line(line)
    }

    #[test]
    fn withdrawn_approval_is_ignored() {
        let line = r#"{"type":"control_cancel_request","request_id":"req_1"}"#;
        assert_eq!(strict(line), Ok(Vec::new()));
    }

    #[test]
    fn keep_alive_produces_no_event() {
        assert_eq!(strict(r#"{"type":"keep_alive"}"#), Ok(Vec::new()));
    }

    #[test]
    fn telemetry_with_a_tool_id_passes() {
        for subtype in ["task_started", "task_progress", "informational"] {
            let line = format!(
                r#"{{"type":"system","subtype":"{subtype}","tool_use_id":"toolu_1","session_id":"s1","uuid":"u1"}}"#
            );
            assert!(strict(&line).is_ok(), "{subtype}");
        }
        let other =
            r#"{"type":"system","subtype":"quiet","tool_use_id":"toolu_1","session_id":"s1"}"#;
        assert!(strict(other).is_err());
    }

    #[test]
    fn aborted_terminal_reason_marks_the_turn_interrupted() {
        for reason in ["aborted_streaming", "aborted_tools"] {
            let summary = parse_result_summary(&json!({
                "type": "result", "subtype": "error_during_execution", "is_error": true,
                "terminal_reason": reason
            }));
            assert!(summary.interrupted, "{reason}");
        }
        let completed = parse_result_summary(&json!({
            "type": "result", "subtype": "success", "terminal_reason": "completed"
        }));
        assert!(!completed.interrupted);
    }

    #[test]
    fn effort_and_thinking_budget_reach_argv_and_control_frame() {
        let options = ClaudeOptions::default();
        let mut extras = ClaudeExtras {
            effort: Some("high".into()),
            max_thinking_tokens: Some(8000),
            ..ClaudeExtras::default()
        };
        let args = build_args_with(&options, &extras).unwrap().join(" ");
        assert!(args.contains("--effort high --max-thinking-tokens 8000"));
        let plain = build_args(&options).unwrap().join(" ");
        assert!(!plain.contains("--effort") && !plain.contains("--max-thinking-tokens"));
        extras.effort = Some("huge".into());
        assert!(build_args_with(&options, &extras).is_err());
        extras.effort = None;
        extras.max_thinking_tokens = Some(0);
        assert!(build_args_with(&options, &extras).is_err());
        let frame: Value =
            serde_json::from_str(&set_max_thinking_tokens_frame("r1", Some(8000))).unwrap();
        assert_eq!(
            frame["request"],
            json!({"subtype": "set_max_thinking_tokens", "max_thinking_tokens": 8000})
        );
    }

    #[test]
    fn init_carries_version_and_credential_source() {
        let line = r#"{"type":"system","subtype":"init","session_id":"s1","claude_code_version":"2.1.351","apiKeySource":"oauth"}"#;
        let events = strict(line).unwrap();
        assert!(events.iter().any(|event| matches!(
            event,
            AgentEvent::SessionInit(init)
                if init.claude_code_version.as_deref() == Some("2.1.351")
                    && init.api_key_source.as_deref() == Some("oauth")
        )));
    }

    #[test]
    fn setting_sources_continue_and_plugin_dirs_reach_argv() {
        let options = ClaudeOptions::default();
        let mut extras = ClaudeExtras {
            setting_sources: Some(vec!["user".into(), "project".into()]),
            continue_session: true,
            plugin_dirs: vec!["/plugins/a".into(), "/plugins/b".into()],
            ..ClaudeExtras::default()
        };
        let args = build_args_with(&options, &extras).unwrap().join(" ");
        assert!(args.contains("--continue"));
        assert!(args.contains("--setting-sources user,project"));
        assert!(args.contains("--plugin-dir /plugins/a --plugin-dir /plugins/b"));
        let plain = build_args(&options).unwrap().join(" ");
        for flag in ["--continue", "--setting-sources", "--plugin-dir"] {
            assert!(!plain.contains(flag), "{flag}");
        }
        let resumed = ClaudeOptions {
            resume_session_id: Some("s1".into()),
            ..ClaudeOptions::default()
        };
        assert!(build_args_with(&resumed, &extras).is_err());
        extras.plugin_dirs = vec!["-x".into()];
        assert!(build_args_with(&options, &extras).is_err());
        extras.plugin_dirs.clear();
        extras.setting_sources = Some(vec!["managed".into()]);
        assert!(build_args_with(&options, &extras).is_err());
    }

    #[test]
    fn rate_limit_reads_the_overage_and_credit_fields() {
        let info = parse_rate_limit(&json!({
            "type": "rate_limit_event",
            "rate_limit_info": {
                "status": "rejected", "overageResetsAt": 1_700_000_000u64,
                "overageDisabledReason": "out_of_credits", "isUsingOverage": false,
                "overageInUse": false, "overageEnabled": true, "surpassedThreshold": 0.9,
                "limitScope": "group_pool", "canUserPurchaseCredits": true,
                "hasChargeableSavedPaymentMethod": false
            }
        }));
        assert_eq!(info.overage_resets_at, Some(1_700_000_000));
        assert_eq!(
            info.overage_disabled_reason.as_deref(),
            Some("out_of_credits")
        );
        assert_eq!(info.is_using_overage, Some(false));
        assert_eq!(info.overage_in_use, Some(false));
        assert_eq!(info.overage_enabled, Some(true));
        assert_eq!(info.surpassed_threshold, Some(0.9));
        assert_eq!(info.limit_scope.as_deref(), Some("group_pool"));
        assert_eq!(info.can_user_purchase_credits, Some(true));
        assert_eq!(info.has_chargeable_saved_payment_method, Some(false));
    }

    #[test]
    fn withdrawn_pending_approval_is_reported_once() {
        let mut parser = StreamParser::with_policy(UnknownPolicy::FailClosed);
        let ask = r#"{"type":"control_request","request_id":"req_1","request":{"subtype":"can_use_tool","tool_name":"Edit","input":{}}}"#;
        let cancel = r#"{"type":"control_cancel_request","request_id":"req_1"}"#;
        parser.parse_line(ask).unwrap();
        assert_eq!(
            parser.parse_line(cancel),
            Ok(vec![AgentEvent::ApprovalWithdrawn {
                request_id: "req_1".into()
            }])
        );
        assert_eq!(parser.parse_line(cancel), Ok(Vec::new()));
    }

    #[test]
    fn unhandled_control_requests_are_declined_or_errored() {
        let line =
            r#"{"type":"control_request","request_id":"r9","request":{"subtype":"hook_callback"}}"#;
        assert_eq!(
            strict(line),
            Ok(vec![AgentEvent::UnhandledControlRequest {
                request_id: "r9".into(),
                subtype: "hook_callback".into()
            }])
        );
        let reply: Value =
            serde_json::from_str(&unhandled_control_reply("r9", "hook_callback")).unwrap();
        assert_eq!(reply["response"]["subtype"], "error");
        assert_eq!(reply["response"]["request_id"], "r9");
        let reply: Value =
            serde_json::from_str(&unhandled_control_reply("r8", "elicitation")).unwrap();
        assert_eq!(reply["response"]["response"], json!({"action": "decline"}));
    }

    #[test]
    fn a_failed_reply_states_its_reason_on_the_result() {
        let mut parser = StreamParser::new();
        parser
            .parse_line(r#"{"type":"assistant","error":"billing_error","message":{"content":[]}}"#)
            .unwrap();
        let events = parser
            .parse_line(r#"{"type":"result","subtype":"success","is_error":true,"stop_reason":"stop_sequence","terminal_reason":"api_error","api_error_status":402}"#)
            .unwrap();
        let AgentEvent::ResultDetail(summary) = &events[0] else {
            panic!("expected the result detail");
        };
        assert_eq!(summary.assistant_error, Some(AssistantError::BillingError));
        assert_eq!(summary.stop_reason.as_deref(), Some("stop_sequence"));
        assert_eq!(summary.terminal_reason.as_deref(), Some("api_error"));
        assert_eq!(summary.api_error_status, Some(402));
    }

    #[test]
    fn thinking_and_tool_argument_deltas_are_events() {
        let thinking = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}}}"#;
        assert_eq!(
            strict(thinking),
            Ok(vec![AgentEvent::ThinkingDelta {
                index: Some(0),
                text: "hm".into()
            }])
        );
        let arguments = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"a\""}}}"#;
        assert_eq!(
            strict(arguments),
            Ok(vec![AgentEvent::ToolArgumentsDelta {
                index: Some(1),
                partial_json: "{\"a\"".into()
            }])
        );
    }

    #[test]
    fn approval_carries_details_without_refused_modes() {
        let value = json!({"type": "control_request", "request_id": "r1", "request": {
            "subtype": "can_use_tool", "tool_name": "Bash", "input": {},
            "title": "Run?", "decision_reason": "rule",
            "permission_suggestions": [
                {"type": "setMode", "mode": "auto", "destination": "session"},
                {"type": "setMode", "mode": "bypassPermissions", "destination": "session"},
                {"type": "addRules", "rules": [], "behavior": "allow", "destination": "session"}
            ]
        }});
        let details = parse_can_use_tool(&value).unwrap().details;
        assert_eq!(details.title.as_deref(), Some("Run?"));
        assert_eq!(details.decision_reason.as_deref(), Some("rule"));
        assert_eq!(details.permission_suggestions.len(), 1);
        assert_eq!(details.permission_suggestions[0]["type"], "addRules");
    }

    #[test]
    fn allow_with_updates_refuses_auto_and_bypass_modes() {
        for mode in ["auto", "bypassPermissions"] {
            let update = json!({"type": "setMode", "mode": mode, "destination": "session"});
            assert!(permission_allow_with_updates_frame("r", &json!({}), &[update]).is_err());
        }
        let rule = json!({"type": "addRules", "rules": [{"toolName": "Read"}], "behavior": "allow", "destination": "session"});
        let frame =
            permission_allow_with_updates_frame("r", &json!({}), std::slice::from_ref(&rule))
                .unwrap();
        let frame: Value = serde_json::from_str(&frame).unwrap();
        assert_eq!(
            frame["response"]["response"]["updatedPermissions"],
            json!([rule])
        );
        assert_eq!(
            permission_allow_with_updates_frame("r", &json!({}), &[]).unwrap(),
            permission_allow_frame("r", &json!({}))
        );
    }

    #[test]
    fn user_content_frame_carries_blocks_and_limits_size() {
        let image = |data: String| UserContent::Image {
            media_type: "image/png".into(),
            data,
        };
        let content = [UserContent::Text("see".into()), image("aGk=".into())];
        let frame: Value =
            serde_json::from_str(&user_content_frame(&content, Some("u-1")).unwrap()).unwrap();
        assert_eq!(frame["uuid"], "u-1");
        assert_eq!(
            frame["message"]["content"][1],
            json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "aGk="}})
        );
        let large = image("A".repeat(MAX_ATTACHMENT_BYTES + 1));
        assert!(user_content_frame(&[large], None).is_err());
        assert!(!format!("{:?}", content).contains("aGk="));
    }

    #[test]
    fn user_frames_carry_a_fresh_uuid() {
        let id = |frame: String| {
            let frame: Value = serde_json::from_str(&frame).unwrap();
            frame["uuid"].as_str().unwrap().to_string()
        };
        let content = [UserContent::Text("hi".into())];
        let minted = id(user_content_frame(&content, None).unwrap());
        assert_eq!(minted.len(), 36);
        assert_ne!(id(user_turn_frame("hi")), id(user_turn_frame("hi")));
    }

    #[test]
    fn control_queries_frame_and_parse() {
        let query = ControlQuery::McpToggle {
            server_name: "gw".into(),
            enabled: false,
        };
        let frame: Value =
            serde_json::from_str(&control_query_frame("r", &query).unwrap()).unwrap();
        assert_eq!(
            frame["request"],
            json!({"subtype": "mcp_toggle", "serverName": "gw", "enabled": false})
        );
        let usage = ControlQuery::ContextUsage { detail: None };
        let answer = parse_control_answer(
            &usage,
            &json!({"totalTokens": 5, "maxTokens": 10, "percentage": 50, "model": "m",
                    "categories": [{"name": "messages", "tokens": 5}]}),
        )
        .unwrap();
        assert!(matches!(answer, ControlAnswer::ContextUsage(u) if u.total_tokens == 5));
        assert!(parse_control_answer(&usage, &json!({})).is_err());
    }

    #[test]
    fn subagent_deltas_stay_out_of_the_main_stream() {
        let line = r#"{"type":"stream_event","parent_tool_use_id":"toolu_a","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{"}}}"#;
        assert_eq!(
            strict(line),
            Ok(vec![AgentEvent::SubagentStreamEvent {
                parent_tool_use_id: "toolu_a".into(),
                event: Box::new(AgentEvent::ToolArgumentsDelta {
                    index: Some(1),
                    partial_json: "{".into()
                })
            }])
        );
    }

    #[test]
    fn a_permission_update_is_rebuilt_from_known_fields() {
        let update = json!({"type": "addRules", "behavior": "allow", "destination": "session",
            "mode": "bypassPermissions",
            "rules": [{"toolName": "Bash", "ruleContent": "ls", "extra": 1}]});
        assert_eq!(
            rebuild_permission_update(&update).unwrap(),
            json!({"type": "addRules", "behavior": "allow", "destination": "session",
                "rules": [{"toolName": "Bash", "ruleContent": "ls"}]})
        );
        let bad = json!({"type": "addRules", "behavior": "allow", "destination": "session",
            "rules": [{"toolName": "Bash", "ruleContent": {"any": true}}]});
        assert!(rebuild_permission_update(&bad).is_err());
    }

    #[test]
    fn a_good_reply_clears_an_earlier_error() {
        let mut parser = StreamParser::new();
        for line in [
            r#"{"type":"assistant","error":"overloaded","message":{"content":[]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"ok"}]}}"#,
        ] {
            parser.parse_line(line).unwrap();
        }
        let events = parser
            .parse_line(r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#)
            .unwrap();
        assert!(matches!(&events[0], AgentEvent::ResultDetail(s) if s.assistant_error.is_none()));
    }
}

#[cfg(test)]
mod argv_tests {
    use super::*;

    #[test]
    fn argv_refuses_bypass_and_hostile_ids_before_interpolation() {
        let bypass = ClaudeOptions {
            permission_mode: Some("bypassPermissions".into()),
            ..ClaudeOptions::default()
        };
        assert!(build_args(&bypass).is_err());
        let hostile = ClaudeOptions {
            model: Some("--dangerously".into()),
            ..ClaudeOptions::default()
        };
        assert!(build_args(&hostile).is_err());
        let fork = ClaudeExtras {
            fork_session: true,
            ..ClaudeExtras::default()
        };
        assert!(build_args_with(&ClaudeOptions::default(), &fork).is_err());
    }

    #[test]
    fn argv_emits_tool_lockdown_and_fallback_flags() {
        let options = ClaudeOptions {
            model: Some("opus".into()),
            ..ClaudeOptions::default()
        };
        let extras = ClaudeExtras {
            tools: Some(Vec::new()),
            no_chrome: true,
            fallback_model: Some("sonnet".into()),
            max_turns: Some(4),
            ..ClaudeExtras::default()
        };
        let args = build_args_with(&options, &extras).unwrap();
        let at = |flag: &str| args.iter().position(|arg| arg == flag).unwrap();
        assert_eq!(args[at("--tools") + 1], "");
        assert!(args.contains(&"--no-chrome".to_string()));
        assert_eq!(args[at("--fallback-model") + 1], "sonnet");
        assert_eq!(args[at("--max-turns") + 1], "4");
        let same = ClaudeOptions {
            model: Some("opus".into()),
            ..ClaudeOptions::default()
        };
        let same_extras = ClaudeExtras {
            fallback_model: Some("opus".into()),
            ..ClaudeExtras::default()
        };
        assert!(build_args_with(&same, &same_extras).is_err());
        // The original entry point never emits the extension flags.
        let plain = build_args(&options).unwrap();
        assert!(!plain.contains(&"--no-chrome".to_string()));
        assert!(!plain.contains(&"--fallback-model".to_string()));
    }

    #[test]
    fn enable_permission_prompt_is_idempotent() {
        let mut args = vec!["--print".to_string()];
        enable_permission_prompt(&mut args);
        enable_permission_prompt(&mut args);
        assert_eq!(
            args.iter().filter(|arg| *arg == HOST_PROMPT_ARG.0).count(),
            1
        );
        assert_eq!(args.last().map(String::as_str), Some(HOST_PROMPT_ARG.1));
    }

    #[test]
    fn fail_closed_refuses_required_kinds_and_keeps_telemetry() {
        let mut strict = StreamParser::with_policy(UnknownPolicy::FailClosed);
        let refused = strict.parse_line(r#"{"type":"future_kind"}"#).unwrap_err();
        assert_eq!(refused.unknown_required_method(), Some("future_kind"));
        assert!(strict
            .parse_line(r#"{"type":"system","subtype":"task_progress"}"#)
            .is_ok());
        assert!(strict
            .parse_line(r#"{"type":"system","subtype":"permission_request"}"#)
            .is_err());
        assert!(strict
            .parse_line(r#"{"type":"system","subtype":"quiet","tool_use_id":"t1"}"#)
            .is_err());
        let mut lenient = StreamParser::new();
        assert!(lenient.parse_line(r#"{"type":"future_kind"}"#).is_ok());
    }

    #[test]
    fn stream_parser_emits_lossless_tool_result_and_result_detail() {
        let mut parser = StreamParser::new();
        let events = parser
            .parse_line(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]}]}}"#)
            .unwrap();
        assert!(events.iter().any(|event| matches!(
            event,
            AgentEvent::ToolResultContent { content, .. } if content == "a\nb"
        )));
        let events = parser
            .parse_line(r#"{"type":"result","subtype":"error_max_turns","is_error":true,"errors":["too many"],"modelUsage":{"m":{"inputTokens":3}}}"#)
            .unwrap();
        assert!(events.iter().any(|event| matches!(
            event,
            AgentEvent::ResultDetail(summary) if summary.failure_message.as_deref() == Some("too many")
                && summary.model_usage["m"].input == 3
        )));
    }
}
