//! Native driver host: vendor harnesses, agent runtime and the CLI adapters.
//!
//! The protocol-independent core lives in `rightkit-agent-driver-host` and is re-exported
//! here under the same paths.

#![allow(
    dead_code,
    unused_variables,
    unused_imports,
    unused_mut,
    clippy::type_complexity,
    clippy::match_like_matches_macro,
    clippy::manual_contains,
    clippy::match_result_ok,
    clippy::needless_borrow,
    clippy::ptr_arg
)]

pub mod agy_harness;
pub mod claude_harness;
pub mod cli_runtime;

pub use rightkit_agent_driver_host::driver_host::{
    apply_claude_account_env, apply_codex_account_env, claude_permission_response_frame,
    denied_vendor_subprocess_env_vars, enable_stdio_permission_prompt_for_spec, host_names,
    host_options, parse_claude_assistant_tool_uses, parse_claude_can_use_tool,
    parse_claude_stream_events, parse_claude_stream_line, parse_codex_jsonrpc_line,
    parse_codex_usage_limit_event, run_scoped_policy, scan_claude_account_usage, stamp_account,
    vendor_cli, CapabilityRecord, CapabilitySupport, ClaudeAccountHome, ClaudeAccountIdentity,
    ClaudeAccountLaunch, ClaudeAccountUsage, ClaudeLaunchExtras, ClaudeLaunchOptions,
    ClaudeMcpServerStatus, ClaudeModelUsage, ClaudePermissionDecision, ClaudePermissionRequest,
    ClaudeRunFlags, ClaudeSessionInit, ClaudeToolUse, CodexLaunchOptions, CodexMessage,
    DedupAdmission, DelegateCapability, DelegateCapabilityReport, DriverBinding,
    DriverBindingStatus, DriverCursor, DriverGatewayState, DriverHostError, DriverKind,
    DriverVersionRecord, EventDeduplicator, InMemoryEventDeduplicator, LaunchSpec, NormalizedEvent,
    NormalizedEventKind, RateLimitSnapshot, RateLimitState, DELEGATE_CAPABILITY_NAMES,
    DENIED_VENDOR_SUBPROCESS_ENV_VARS, RUN_SCOPED_POLICY,
};
pub(crate) use rightkit_agent_driver_host::driver_host::{
    binary_lookup, claude, claude_permission, claude_usage_scan, codex, contracts, dedupe,
    event_key, invalid, rate_limit_state, stable_event_key, validate_model_id,
};
/// The wire-key helpers plus the record macro, under the path the harness records use.
pub(crate) mod wire_keys {
    pub(crate) use rightkit_agent_driver_host::session_keyed_serde;
}
