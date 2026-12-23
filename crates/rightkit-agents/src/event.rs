//! Vendor-neutral agent events.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Token counts for one model call or one session total.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageCounts {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// A tool call the vendor refused under its permission mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionDenial {
    pub tool: String,
    pub tool_use_id: Option<String>,
    pub input: Value,
}

/// One MCP server as the CLI reported it at session start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerStatus {
    pub name: String,
    pub status: String,
}

/// The full Claude `system/init` payload. Emitted right after [`AgentEvent::Init`], which
/// keeps its shape for existing consumers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionInit {
    pub session_id: String,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub tools: Vec<String>,
    pub permission_mode: Option<String>,
    /// Capability names the CLI advertises, for example `interrupt_receipt_v1`.
    pub capabilities: Vec<String>,
    pub mcp_servers: Vec<McpServerStatus>,
    /// The running Claude Code version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_code_version: Option<String>,
    /// The credential the session uses (`apiKeySource`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_source: Option<String>,
    /// The effort level the session runs at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// Failure text, usage and per-model usage of one Claude `result` message. Emitted right
/// before the matching [`AgentEvent::Result`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResultSummary {
    pub subtype: String,
    pub is_error: bool,
    /// The turn ended because the host interrupted it.
    pub interrupted: bool,
    /// The joined `errors` entries, else the `result` text of an error result.
    pub failure_message: Option<String>,
    pub usage: Option<UsageCounts>,
    pub model_usage: BTreeMap<String, UsageCounts>,
    /// `stop_reason` of the result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    /// `terminal_reason` of the result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_reason: Option<String>,
    /// `api_error_status` of the result (the HTTP status of the failed API call).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_error_status: Option<u16>,
    /// The `error` of the turn's last main-thread assistant message. Only a parser that saw
    /// that message (one [`StreamParser`](crate::claude) kept across lines) can set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_error: Option<AssistantError>,
    /// `structured_output` of the result: the answer to the launch's JSON schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<Value>,
}

/// Why an assistant reply failed (`SDKAssistantMessageError` in the Agent SDK). A value this
/// crate does not name reads as [`AssistantError::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantError {
    AuthenticationFailed,
    OauthOrgNotAllowed,
    AccountOnHold,
    VerificationRequired,
    BillingError,
    RateLimit,
    Overloaded,
    InvalidRequest,
    ModelNotFound,
    ServerError,
    Unknown,
    MaxOutputTokens,
    CloudCredentialError,
}

/// Result subtype of a turn that could not produce output matching the launch's JSON schema.
pub const STRUCTURED_OUTPUT_RETRIES_SUBTYPE: &str = "error_max_structured_output_retries";

/// The stated reason of a failed turn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnFailureReason {
    /// The result subtype, for example `error_max_turns`.
    pub subtype: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<AssistantError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_error_status: Option<u16>,
}

impl TurnFailureReason {
    /// The CLI gave up on the launch's JSON schema.
    pub fn structured_output_retries_exhausted(&self) -> bool {
        self.subtype == STRUCTURED_OUTPUT_RETRIES_SUBTYPE
    }
}

/// What Claude Code says about an approval request, for the approval card. Every field is
/// optional on the wire.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApprovalDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision_reason_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_server: Option<Value>,
    pub requires_user_interaction: bool,
    pub default_to_no: bool,
    pub non_blocking: bool,
    /// The `PermissionUpdate`s Claude Code suggests for "always allow". Entries this host
    /// refuses (an `auto` or `bypassPermissions` mode, an unknown shape) are left out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub permission_suggestions: Vec<Value>,
}

impl ApprovalDetails {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A rate-limit report. Claude reports it as `rate_limit_event`; a vendor rejection of a usage
/// limit is reported with `status` `rejected`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RateLimitInfo {
    pub status: String,
    pub rate_limit_type: Option<String>,
    /// Unix seconds at which the limit resets, when the vendor says so.
    pub resets_at: Option<u64>,
    pub utilization: Option<f64>,
    pub overage_status: Option<String>,
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overage_resets_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overage_disabled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_using_overage: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overage_in_use: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overage_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surpassed_threshold: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_user_purchase_credits: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_chargeable_saved_payment_method: Option<bool>,
}

/// One Codex rate-limit window: the used share, the window length and the reset time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitWindow {
    /// Percent of the window already used, as Codex reports it (0 to 100).
    pub used_percent: f64,
    /// Length of the window in minutes, when Codex reports it.
    pub window_minutes: Option<u64>,
    /// Unix seconds at which the window resets, when Codex reports it.
    pub resets_at: Option<u64>,
}

/// The `account/rateLimits/updated` snapshot: the primary and the secondary window.
/// Unverified: the key names follow the Codex app-server schema snapshot pinned in `codex`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitWindows {
    pub primary: Option<RateLimitWindow>,
    pub secondary: Option<RateLimitWindow>,
    pub plan_type: Option<String>,
}

/// One MCP server startup report (Codex `mcpServer/startupStatus/updated`). `status` is the
/// vendor's word (`starting`, `ready`, `failed`, `cancelled`); a host that needs the MCP
/// gateway up decides on it, and a `failed` report carries `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStartup {
    pub name: String,
    pub status: String,
    pub error: Option<String>,
}

/// One step of a plan the agent reports (Codex `turn/plan/updated`, Claude `TodoWrite`
/// rendered as a plan by the host). `status` is `pending`, `in_progress` or `completed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub step: String,
    pub status: String,
}

/// Outcome of one control request sent to the CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ControlOutcome {
    Success { payload: Value },
    Error { message: String },
}

/// A `control_response` from the CLI, answering a control request this host sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlResponse {
    pub request_id: String,
    pub outcome: ControlOutcome,
}

/// A session report that neither carries the reply nor ends the turn (Claude only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "notice", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionNotice {
    /// `system/api_retry`: a failed API call is being retried.
    ApiRetry {
        attempt: Option<u64>,
        max_retries: Option<u64>,
        retry_delay_ms: Option<u64>,
        /// HTTP status of the failed call; `None` for a connection failure.
        error_status: Option<u16>,
        error: Option<AssistantError>,
    },
    /// `system/session_writes_lost`: the transcript could not be saved, so a later resume
    /// may be missing turns.
    SessionWritesLost,
    /// `system/model_refusal_fallback` (`fallback_model` set) or
    /// `system/model_refusal_no_fallback`. A host withdraws the messages named by
    /// `retracted_message_uuids`.
    ModelRefusal {
        original_model: Option<String>,
        fallback_model: Option<String>,
        direction: Option<String>,
        category: Option<String>,
        explanation: Option<String>,
        message: Option<String>,
        retracted_message_uuids: Vec<String>,
    },
    /// `tool_progress`: a tool is still running.
    ToolProgress {
        tool_use_id: Option<String>,
        tool_name: Option<String>,
        parent_tool_use_id: Option<String>,
        task_id: Option<String>,
        elapsed_seconds: Option<u64>,
    },
    /// `tool_use_summary`.
    ToolUseSummary {
        summary: String,
        tool_use_ids: Vec<String>,
    },
    /// `system/task_started`.
    TaskStarted {
        task_id: String,
        tool_use_id: Option<String>,
        description: Option<String>,
        task_type: Option<String>,
    },
    /// `system/task_progress`.
    TaskProgress {
        task_id: String,
        tool_use_id: Option<String>,
        description: Option<String>,
        last_tool_name: Option<String>,
        summary: Option<String>,
        usage: TaskUsage,
    },
    /// `system/task_updated`: the changed fields only.
    TaskUpdated {
        task_id: String,
        status: Option<String>,
        description: Option<String>,
        error: Option<String>,
        is_backgrounded: Option<bool>,
    },
    /// `system/task_notification`: a task ended.
    TaskNotification {
        task_id: String,
        tool_use_id: Option<String>,
        status: Option<String>,
        summary: Option<String>,
        output_file: Option<String>,
        usage: TaskUsage,
    },
    /// `system/background_tasks_changed`: the whole current set.
    BackgroundTasksChanged { tasks: Vec<BackgroundTask> },
    /// `system/notification`.
    Notification {
        key: Option<String>,
        text: String,
        priority: Option<String>,
    },
    /// `system/status`, for example `compacting`; `None` when the state cleared.
    Status {
        status: Option<String>,
        permission_mode: Option<String>,
        compact_result: Option<String>,
        compact_error: Option<String>,
    },
    /// The detail of `system/compact_boundary`.
    CompactBoundary {
        trigger: Option<String>,
        pre_tokens: Option<u64>,
        post_tokens: Option<u64>,
        duration_ms: Option<u64>,
    },
}

/// What a subagent or background task has used so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskUsage {
    pub total_tokens: Option<u64>,
    pub tool_uses: Option<u64>,
    pub duration_ms: Option<u64>,
}

/// One entry of [`SessionNotice::BackgroundTasksChanged`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTask {
    pub task_id: String,
    pub task_type: Option<String>,
    pub description: Option<String>,
}

/// How a line parser treats messages it does not know.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UnknownPolicy {
    /// Unknown messages become [`AgentEvent::Unknown`]. The default.
    #[default]
    Lenient,
    /// Lines of unknown required kinds are refused with a [`ParseError`] whose
    /// [`ParseError::unknown_required_method`] names the kind.
    FailClosed,
}

/// One event from a vendor agent session.
///
/// Unknown vendor fields and messages never fail parsing; they surface as
/// [`AgentEvent::Unknown`] so a CLI upgrade degrades instead of breaking.
///
/// Variants added after 0.2.0 are additive. Where a variant repeats information another
/// variant already carries (`TextBlockDelta` next to `TextDelta`, `ToolResultContent` next to
/// `ToolResult`, `SessionInit` next to `Init`, `ResultDetail` next to `Result`), the older
/// variant is kept for compatibility: render from one of the pair, not both.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentEvent {
    Init {
        session_id: String,
        model: Option<String>,
        tools: Vec<String>,
        permission_mode: Option<String>,
    },
    /// The full session start payload (Claude). Follows [`AgentEvent::Init`].
    SessionInit(Box<SessionInit>),
    TextDelta {
        text: String,
    },
    /// The same text delta as [`AgentEvent::TextDelta`], with the content block index the
    /// partial-message stream reported.
    TextBlockDelta {
        index: Option<u64>,
        text: String,
    },
    /// A content block opened on the partial-message stream. `id` and `name` are set for
    /// `tool_use` blocks.
    ContentBlockStart {
        index: Option<u64>,
        block_type: String,
        id: Option<String>,
        name: Option<String>,
    },
    Text {
        text: String,
        parent_tool_use_id: Option<String>,
    },
    Thinking {
        text: String,
        parent_tool_use_id: Option<String>,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
        parent_tool_use_id: Option<String>,
    },
    /// The text of one `tool_result` block (text parts joined with newlines). Emitted right
    /// before the matching [`AgentEvent::ToolResult`].
    ToolResultContent {
        id: String,
        is_error: bool,
        content: String,
        parent_tool_use_id: Option<String>,
    },
    ToolResult {
        id: String,
        is_error: bool,
        parent_tool_use_id: Option<String>,
    },
    /// A tool call that spawns a subagent (Claude `Task`/`Agent`, Codex `collabAgentToolCall`).
    SubagentStarted {
        id: String,
        description: Option<String>,
        parent_tool_use_id: Option<String>,
    },
    SubagentFinished {
        id: String,
        is_error: bool,
    },
    ApprovalRequested {
        id: String,
        tool: String,
        input: Value,
        /// The tool call the request belongs to (Claude `can_use_tool`), when the CLI names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_use_id: Option<String>,
        /// The subagent that asked, when the request came from one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
        /// The path the CLI reports as blocked, when the request is about a path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocked_path: Option<String>,
        /// The CLI's own wording, reason and suggested rules.
        #[serde(default, skip_serializing_if = "ApprovalDetails::is_empty")]
        details: Box<ApprovalDetails>,
    },
    ApprovalResolved {
        id: String,
    },
    /// The CLI withdrew an approval request (`control_cancel_request`). Close its card; it
    /// must not be answered.
    ApprovalWithdrawn {
        request_id: String,
    },
    /// A control request other than `can_use_tool`. It must get exactly one answer, never an
    /// approval: see `claude::unhandled_control_reply`.
    UnhandledControlRequest {
        request_id: String,
        subtype: String,
    },
    /// A piece of thinking on the partial-message stream.
    ThinkingDelta {
        index: Option<u64>,
        text: String,
    },
    /// A piece of a tool call's arguments (JSON text) on the partial-message stream. `index`
    /// matches the [`AgentEvent::ContentBlockStart`] that named the call.
    ToolArgumentsDelta {
        index: Option<u64>,
        partial_json: String,
    },
    /// A partial-message event of a subagent (`ContentBlockStart`, `TextBlockDelta`,
    /// `ThinkingDelta` or `ToolArgumentsDelta`), kept apart from the main turn's stream. Its
    /// block index counts within that subagent.
    SubagentStreamEvent {
        parent_tool_use_id: String,
        event: Box<AgentEvent>,
    },
    /// The `error` field of an assistant message.
    AssistantError {
        error: AssistantError,
        parent_tool_use_id: Option<String>,
    },
    Usage {
        usage: UsageCounts,
    },
    Compacted,
    Result {
        cost_usd: Option<f64>,
        duration_ms: Option<u64>,
        num_turns: Option<u64>,
        permission_denials: Vec<PermissionDenial>,
        is_error: bool,
        subtype: String,
    },
    /// Failure text, usage and per-model usage of the turn. Precedes [`AgentEvent::Result`].
    ResultDetail(Box<ResultSummary>),
    /// A rate-limit report from the vendor, or a rejected usage limit.
    RateLimit(Box<RateLimitInfo>),
    /// A retry, a lost transcript write, a model refusal or a progress report.
    Notice(SessionNotice),
    /// Codex `account/rateLimits/updated`: the primary and secondary windows.
    RateLimitWindows(RateLimitWindows),
    /// Codex `mcpServer/startupStatus/updated`.
    McpStartup(McpStartup),
    /// The agent's current plan (Codex `turn/plan/updated`). Each report replaces the last.
    PlanUpdated {
        plan: Vec<PlanStep>,
    },
    /// The CLI answered a control request this host sent.
    ControlResponse(ControlResponse),
    Stderr {
        line: String,
    },
    Unknown {
        raw: Value,
    },
}

/// The wire line was not usable JSON of the expected outer shape, or a parser under
/// [`UnknownPolicy::FailClosed`] refused an unknown required message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl ParseError {
    const UNKNOWN_REQUIRED_PREFIX: &'static str = "unknown required event: ";

    /// The refusal for an unknown required message kind named `method`.
    pub fn unknown_required(method: &str) -> Self {
        ParseError(format!("{}{method}", Self::UNKNOWN_REQUIRED_PREFIX))
    }

    /// The refused message kind when this error is a fail-closed refusal; `None` otherwise.
    pub fn unknown_required_method(&self) -> Option<&str> {
        self.0.strip_prefix(Self::UNKNOWN_REQUIRED_PREFIX)
    }
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}
