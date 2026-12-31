use crate::api::{self, now_iso};
use crate::cli::InputFormat;
use crate::cli::{
    cli_provider_ids, parse_provider_key_provider, Command, ExecutionCommand, HooksCommand,
    LaunchCli, LocalModelCommand, ModelCommand, OutputFormat, PermissionCommand, ProviderCommand,
    RecipeCommand, ScheduleCommand, SpecCommand, ToolsetCommand,
};
use crate::inline_host_init::{
    inline_host_initializer, trust_workspace, workspace_trust_for, InlineHostState,
};
use crate::startup::generate_token;
use crate::{audit, observation};
use axum::extract::{Path as AxumPath, Query as AxumQuery, State as AxumState};
use axum::http::HeaderMap;
use axum::response::Json as AxumJson;
use hosted_run_session::{run_error_exit, select_run_output_mode, RunOutputMode};
use rightkit_agent_engine_core::conduit::{
    seq_of, ConduitReceive, ConduitReplay, ConduitSubscription,
};
use rightkit_agent_engine_protocol::{ProtocolEvent, ToolCall};
use rightkit_agent_server_client::*;
use rightkit_agent_server_config::*;
use rightkit_agent_server_preferences::*;
use rightkit_agent_server_run::*;
use rightkit_agent_server_supervision::discovery::*;
use rightkit_agents::driver_host::vendor_cli::VendorCli;
use rightkit_agents::driver_host::{
    agy_harness, apply_claude_account_env, parse_claude_stream_events, ClaudeAccountIdentity,
    ClaudeAccountLaunch, ClaudeLaunchOptions, NormalizedEvent, NormalizedEventKind,
};
use rightkit_terminal_ui::transcript::timeline::{DaemonEvent, ToolStatus};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::Arc;
use std::sync::{Mutex, OnceLock};

#[path = "main_runtime_interactive_session.rs"]
mod main_runtime_interactive_session;
pub use main_runtime_interactive_session::interactive_session;

#[path = "main_runtime_cli_controls.rs"]
mod main_runtime_cli_controls;
pub use main_runtime_cli_controls::*;

#[path = "main_runtime_input.rs"]
pub mod headless_input;

#[path = "main_runtime_cli_tools.rs"]
mod main_runtime_cli_tools;
pub use main_runtime_cli_tools::*;

#[path = "main_runtime_run_session.rs"]
mod main_runtime_run_session;
pub use main_runtime_run_session::*;

#[path = "main_runtime_vendor_turn.rs"]
mod main_runtime_vendor_turn;
use main_runtime_vendor_turn::*;

#[cfg(test)]
#[path = "main_runtime_vendor_initialize_tests.rs"]
mod vendor_initialize_tests;

#[path = "main_runtime_run_command.rs"]
mod run_command;
pub use run_command::run_command;
#[path = "main_runtime_worktree.rs"]
mod worktree;
pub use worktree::cli_apply_worktree;

pub fn install_launch_preset_system_prompt(prompt: String) {
    let _ = LAUNCH_PRESET_SYSTEM_PROMPT.set(prompt);
}

/// Exit the process after the call's one journal line is written (headless
/// R19). Every exit of a CLI call goes through here.
pub fn cli_exit(code: i32) -> ! {
    crate::cli_log::clean_up_before_exit(code);
    std::process::exit(code)
}

/// `run --fork`: fork the named session and return the fork's id.
async fn fork_run_session(source: &str, workspace_root: &str) -> Result<String, String> {
    let host = SessionExecutionHost::select_for_call().await?;
    // The fork works in the folder the run is in: the source's own folder may be gone.
    let forked = host
        .session_action("fork_into", source, Some(workspace_root))
        .await?;
    forked
        .get("id")
        .or_else(|| forked.get("sessionId"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "the fork did not return a session id".to_string())
}

/// Tool selection from the interactive launch flags (`--tools`,
/// `--exclude-tools`, `--no-mcp`), applied to every turn of the session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct LaunchToolFilters {
    tools: Vec<String>,
    exclude_tools: Vec<String>,
    no_mcp: bool,
}

/// Preset system prompt for interactive turns (`-p` carries it as
/// `--append-system-prompt`); appended to every turn's system prompt.
static LAUNCH_PRESET_SYSTEM_PROMPT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

static LAUNCH_TOOL_FILTERS: std::sync::OnceLock<LaunchToolFilters> = std::sync::OnceLock::new();

/// Validate launch tool flags up front (unknown-only lists are a usage error,
/// exit 2) and record them for interactive turns.
pub fn install_launch_tool_filters(launch: &LaunchCli) -> Result<(), String> {
    let filters = LaunchToolFilters {
        tools: launch.tools.clone(),
        exclude_tools: launch.exclude_tools.clone(),
        no_mcp: launch.no_mcp,
    };
    resolve_cli_tool_filters_with_mcp(
        None,
        filters.tools.clone(),
        filters.exclude_tools.clone(),
        filters.no_mcp,
    )?;
    let _ = LAUNCH_TOOL_FILTERS.set(filters);
    Ok(())
}
