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

//! Vendor-neutral contracts for hosting subscription-authenticated coding drivers.
//!
//! This module deliberately contains no host app daemon state. It owns the stable wire boundary:
//! launch specifications, persisted bindings/cursors, vendor event parsing, and exact-once
//! admission, plus the launch and supervision of the vendor CLIs. The daemon supplies persistence
//! and the capabilities each run is granted.
//!
//! Every name the module writes (MCP server, environment variables, state folder, persisted
//! keys, labels) comes from the host's names in [`host_names`] and is the same as in 0.2.8 for a
//! host that never names itself. The behaviours a host may choose are the options of
//! [`host_options`].

pub mod agy_harness;
mod binary_lookup;
mod claude;
pub mod claude_harness;
mod claude_permission;
mod claude_usage_scan;
pub mod cli_runtime;
mod codex;
mod contracts;
mod dedupe;
pub mod host_names;
pub mod host_options;
mod rate_limit_state;
pub mod vendor_cli;
mod wire_keys;

pub use claude::{
    apply_claude_account_env, parse_claude_assistant_tool_uses, parse_claude_stream_events,
    parse_claude_stream_line, stamp_account, ClaudeAccountIdentity, ClaudeAccountLaunch,
    ClaudeLaunchExtras, ClaudeLaunchOptions, ClaudeMcpServerStatus, ClaudeModelUsage,
    ClaudeRunFlags, ClaudeSessionInit, ClaudeToolUse,
};
pub use claude_permission::{
    claude_permission_response_frame, enable_stdio_permission_prompt_for_spec,
    parse_claude_can_use_tool, ClaudePermissionDecision, ClaudePermissionRequest,
};
pub use claude_usage_scan::{scan_claude_account_usage, ClaudeAccountHome, ClaudeAccountUsage};
pub use codex::{
    apply_codex_account_env, parse_codex_jsonrpc_line, parse_codex_usage_limit_event,
    CodexLaunchOptions, CodexMessage,
};
pub use contracts::*;
pub use dedupe::{DedupAdmission, EventDeduplicator, InMemoryEventDeduplicator};
pub use host_names::{denied_vendor_subprocess_env_vars, run_scoped_policy};
pub use rate_limit_state::{RateLimitSnapshot, RateLimitState};

/// The single policy injected into each vendor run without changing global vendor configuration,
/// as the default host words it. Launches use [`run_scoped_policy`], which names the host that
/// named itself; for the default host the two are the same text.
pub const RUN_SCOPED_POLICY: &str = "Agent is the sole authority for execution, approvals, memory writes, and delegation in this run. Use the rightkit-agent MCP server for every shell command, file mutation, memory write, and delegation. Native tools may only perform read-only inspection. Never request or perform a native side effect; ask Agent through its capability gateway.";

/// Environment variable names stripped from every vendor subprocess before launch.
///
/// A vendor CLI (Codex, Claude) is a different trust domain from the host app daemon: it must
/// never be able to read the provider keys that pay for the host app's own model calls, nor the
/// daemon's bootstrap auth token, which is the only gate on the daemon's mutating HTTP API. Both
/// `CodexLaunchOptions::launch_spec` and `ClaudeLaunchOptions::launch_spec` populate
/// `LaunchSpec::env_remove` from this single constant so the two drivers cannot drift apart. The
/// spawn site applies `env_remove` before `env` (see `driver_host_runtime`), so a value the host app
/// deliberately re-grants afterward — e.g. a scoped `RIGHTKIT_DAEMON_TOKEN` issued for this one
/// run's MCP callback — still reaches the child; only ambient inheritance is denied.
///
/// This is the default host's list. Launches use [`denied_vendor_subprocess_env_vars`], which adds
/// the daemon token, gateway token and driver instance secret under the prefix of a host that
/// named itself and never drops a name of this list.
pub const DENIED_VENDOR_SUBPROCESS_ENV_VARS: &[&str] = &[
    "OPENROUTER_API_KEY",
    "MINIMAX_API_KEY",
    "TINYFISH_API_KEY",
    "RIGHTKIT_DAEMON_TOKEN",
    "RIGHTKIT_GATEWAY_TOKEN",
    "RIGHTKIT_DRIVER_INSTANCE_SECRET",
];

/// Validate a caller-supplied model id before it is interpolated into a vendor CLI argv.
///
/// This is a defense against argv/shell injection through a hostile model string, not a live
/// catalogue check — only conservative identifier characters are allowed (ASCII alphanumerics
/// plus `. - _ : / @`), and leading/trailing whitespace or an empty string are rejected.
pub(crate) fn validate_model_id(id: &str) -> Result<&str, String> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err("model id must not be empty".to_string());
    }
    if trimmed.len() != id.len() {
        return Err("model id must not have leading or trailing whitespace".to_string());
    }
    let is_plausible = trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '/' | '@'));
    if !is_plausible {
        return Err(format!(
            "model id contains disallowed characters: {trimmed}"
        ));
    }
    Ok(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_and_claude_launch_specs_deny_the_same_environment_names() {
        let codex = CodexLaunchOptions {
            executable: "/usr/local/bin/codex".into(),
            cwd: "/work".into(),
            strict_config: false,
            model: None,
        }
        .launch_spec()
        .unwrap();
        let claude = ClaudeLaunchOptions {
            executable: "/usr/local/bin/claude".into(),
            cwd: "/work".into(),
            mcp_config: "{}".into(),
            session_id: None,
            resume_session_id: None,
            model: None,
        }
        .launch_spec()
        .unwrap();
        assert_eq!(codex.env_remove, claude.env_remove);
        let expected: std::collections::BTreeSet<String> =
            host_names::forbidden_byok_env_vars().into_iter().collect();
        assert_eq!(codex.env_remove, expected);
        for name in [
            "OPENROUTER_API_KEY",
            "MINIMAX_API_KEY",
            "TINYFISH_API_KEY",
            "RIGHTKIT_DAEMON_TOKEN",
        ] {
            assert!(codex.env_remove.contains(name));
        }
    }

    #[test]
    fn hostile_model_ids_are_rejected() {
        for hostile in [
            "",
            "   ",
            "gpt-4\"; rm -rf /",
            "model with spaces",
            "model\nwith\nnewlines",
            " leading-space",
            "trailing-space ",
        ] {
            assert!(
                validate_model_id(hostile).is_err(),
                "expected {hostile:?} to be rejected"
            );
        }
    }

    #[test]
    fn plausible_model_ids_are_accepted() {
        for plausible in [
            "o3",
            "gpt-5.6-sol",
            "claude-opus-4.6",
            "vendor/model:tag@v1",
        ] {
            assert_eq!(validate_model_id(plausible).unwrap(), plausible);
        }
    }
}
