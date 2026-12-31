//! Slash command evaluation, formatting and discovery.
use axum::{extract::Query, http::StatusCode, response::Json};
use rightkit_agent_engine_protocol::{ProtocolEvent, TranscriptMessage};
use rightkit_agent_server_access::{api_permissions::render_permissions_command, WorkspaceQuery};
use rightkit_agent_server_collaboration::{
    api_coordination::{render_messages_command, render_teams_command},
    api_session_handoff::{command_export, command_handoff, command_summary},
};
use rightkit_agent_server_extensions::{
    api_memory::render_memory_command, api_plugins::plugin_manifests_with_roots,
};
use rightkit_agent_server_launch::session_config::normalize_effort;
pub(crate) use rightkit_agent_server_live::events::now_iso;
pub(crate) use rightkit_agent_server_log::now_millis;
pub(crate) use rightkit_agent_server_session_routes::api::{
    load_workspace_task_records, session_workspace_root, workspace_tasks_path, OrchestrateBody,
    PatchSession,
};
pub(crate) use rightkit_agent_server_state::api::{
    load_workspace_config_with_env, lock_recover, model_switch_cache_warning,
    update_session_effort, update_session_model, DaemonState,
};
use rightkit_agent_skills::{CommandAction, CommandResult, SlashCommand};
use serde_json::{json, Value};
use std::path::Path as FsPath;

use crate::api_command_mcp::command_mcp;
use crate::api_command_renderers::{
    command_benchmarks, command_caps, command_context, command_diff, command_doctor,
    command_instructions, command_plugins, command_schedules, command_skills, command_spec,
    command_status, command_tasks, command_terminal_bench,
};

#[path = "api_session_context.rs"]
mod api_session_context;
#[path = "api_slash_local_commands.rs"]
mod api_slash_local_commands;
#[path = "api_slash_session_commands.rs"]
mod api_slash_session_commands;

pub(crate) use api_session_context::{discover_instruction_files, execute_daemon_command};
pub use api_session_context::{get_capability_discovery_handler, get_instructions_handler};
pub use api_slash_local_commands::STATUSLINE_ITEMS;
pub(crate) use api_slash_local_commands::{
    command_agents, command_clone, command_daemon, command_debug_config, command_experimental,
    command_feedback, command_ps, command_pwd, command_recap, command_reload, command_rename,
    command_rollout, command_skill_doctor, command_statusline, command_warm, command_warnings,
};
use api_slash_session_commands::{command_effort, command_model, command_usage};
