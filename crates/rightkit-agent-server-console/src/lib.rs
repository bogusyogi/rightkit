//! Interactive and headless agent sessions, execution hosts and inline MCP.

use rightkit_agent_server_access::{api_permissions, inline_host_init};
use rightkit_agent_server_cli::cli;
use rightkit_agent_server_collaboration::{api_side_question, hooks};
use rightkit_agent_server_commands::{api_commands, custom_commands};
use rightkit_agent_server_context::membrane_binding;
use rightkit_agent_server_contract::{
    host_options, model_policy, session_lease, store_write, tui_plugin_slots,
};
use rightkit_agent_server_extensions::{
    api_local_models, api_plugins, api_provider_auth, api_tool_invocations,
};
use rightkit_agent_server_host::{cli_log, github_signin, host_identity, startup};
use rightkit_agent_server_log::{audit, native_transcript_exporter, observation};
use rightkit_agent_server_projects::{api_delivery, api_run_changes};
use rightkit_agent_server_runtime::{api_runtime, api_skills};
use rightkit_agent_server_session::resume_refusal;
use rightkit_agent_server_session_routes::{api_drivers, api_sessions};
use rightkit_agent_server_state::daemon_state;
use rightkit_agent_server_stores::api_stores;
use rightkit_agent_server_supervision::{cli_presence, daemon};
use rightkit_agent_server_tools::{inline_shell_runner, permission_rules_check};
use rightkit_agent_server_tui::{tui_host, tui_image_input, tui_projects};
use rightkit_agent_server_workspace::git_workspace;

mod api {
    pub(crate) use rightkit_agent_server_commands::api::STATUSLINE_ITEMS;
    pub(crate) use rightkit_agent_server_contract::Attachment;
    pub(crate) use rightkit_agent_server_launch::prompt::{
        compose_session_system_prompt, plugin_prompt_context, session_context_block,
        SessionPromptParts,
    };
    pub(crate) use rightkit_agent_server_launch::session_config::{
        normalize_effort, workspace_trust_key,
    };
    pub(crate) use rightkit_agent_server_live::events::now_iso;
    pub(crate) use rightkit_agent_server_session::reminders::{
        build_session_environment_snapshot, round_limit, session_posture_block,
    };
    pub(crate) use rightkit_agent_server_session_routes::api::{
        same_path, AfterQuery, AnswerQuestion, CreateSession, PostMessage, ResolvePlan,
        SessionSearchQuery,
    };
    pub(crate) use rightkit_agent_server_state::api::{
        DaemonState, DriverToolRequest, LiveSession, SharedStorage,
    };
}

#[path = "main_runtime.rs"]
pub mod main_runtime;
pub mod mcp_server;
mod session_seen;
pub mod session_startup_recovery;
mod vendor_mcp_pipe;
