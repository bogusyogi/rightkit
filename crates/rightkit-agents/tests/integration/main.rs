//! The crate's integration tests, built as one program.

#[cfg(any(feature = "claude", feature = "codex"))]
mod common;

mod claude;
mod claude_effort;
mod claude_hooks;
mod claude_launch_options;
mod claude_saved_sessions;
mod claude_session_controls;
mod codex;
mod driver_host_acp_contract_suite;
mod idle_lanes;
mod permission_answer;
mod scope;
mod session;

/// The fake CLI that `common::spawn_fake` runs. A no-op unless spawned by it.
#[cfg(any(feature = "claude", feature = "codex"))]
#[test]
fn fake_cli_child() {
    common::run_child_if_requested();
}
