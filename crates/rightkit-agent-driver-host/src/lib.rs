//! Lower layer of `rightkit-agents`: the vendor-neutral event model, the Claude Code and Codex
//! protocol clients, vendor CLI discovery and the driver host core (launch specs, stream
//! parsing, host identity, CLI runtime types, qualification, recovery and the adapter
//! registry). Apps use these through `rightkit-agents`, which re-exports them.

pub mod discovery;
pub mod event;
pub mod rate_limit;

#[cfg(feature = "claude")]
pub mod claude;
#[cfg(feature = "claude")]
pub mod claude_sessions;
#[cfg(feature = "codex")]
pub mod codex;
#[cfg(feature = "driver_host")]
pub mod driver_host;

pub use event::{
    AgentEvent, ControlOutcome, ControlResponse, McpServerStatus, McpStartup, ParseError,
    PermissionDenial, PlanStep, RateLimitInfo, RateLimitWindow, RateLimitWindows, ResultSummary,
    SessionInit, UnknownPolicy, UsageCounts,
};
pub use event::{ApprovalDetails, AssistantError, TurnFailureReason};
