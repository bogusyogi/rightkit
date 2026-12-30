use crate::api::{self, build_router, now_iso, DaemonState, SharedStorage};
use crate::cli::{
    cli_provider_ids, parse_provider_key_provider, AppCommand, Cli, Command, CompletionShell,
    ConfigCommand, DebugCommand, DiagnosticsCommand, ExecpolicyCommand, ExecutionCommand,
    FeaturesCommand, HooksCommand, ImportSource, LaunchCli, LearningCommand, LocalModelCommand,
    McpCommand, ModelCommand, OutputFormat, PermissionCommand, PluginCommand, ProviderCommand,
    RecipeCommand, RemoteCommand, ScheduleCommand, SessionCommand, SkillCommand, SpecCommand,
    ToolsetCommand,
};
use crate::inline_host_init::{
    inline_host_initializer, trust_workspace, workspace_trust_for, InlineHostState,
};
use crate::startup::generate_token;
use crate::{
    api_recipes, api_specs, api_toolsets, audit, doctor, evo_db, learning, mcp_server, observation,
    scheduler, telegram_task, trajectory,
};
use rightkit_agent_orchestration::coding::registry::AgentRegistry;
use rightkit_agent_recipes::{
    build_recipe_deeplink, recipe_checksum, render_recipe, stable_recipe_id,
    validate_recipe_with_catalog, InstalledRecipe, Recipe, RecipeRun, RecipeRunStatus,
    RecipeSource, RecipeStore, RecipeVerdict,
};
pub(crate) use rightkit_agent_server_config::*;
use rightkit_daemon::loopback::{LoopbackRecord, RecordLabels};
use std::io::{BufRead, Write};
use std::sync::Arc;

use crate::api::lock_recover;
pub use crate::cli::InputFormat;
use axum::extract::{Path as AxumPath, Query as AxumQuery, State as AxumState};
use axum::http::HeaderMap;
use axum::response::Json as AxumJson;
use futures_util::{Stream, StreamExt};
use hosted_run_session::{run_error_exit, select_run_output_mode, RunOutputMode};
use rightkit_agent_engine_core::conduit::{
    seq_of, ConduitReceive, ConduitReplay, ConduitSubscription,
};
use rightkit_agent_engine_protocol::TrustEnvelope;
use rightkit_agent_engine_protocol::{ProtocolEvent, ToolCall};
use rightkit_agents::driver_host::vendor_cli::VendorCli;
use rightkit_agents::driver_host::{
    agy_harness, apply_claude_account_env, parse_claude_stream_events, ClaudeAccountIdentity,
    ClaudeAccountLaunch, ClaudeLaunchOptions, NormalizedEvent, NormalizedEventKind,
};
use rightkit_bot_messaging::daemon::event_seq;
use rightkit_terminal_ui::transcript::timeline::{DaemonEvent, ToolStatus};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Mutex, OnceLock};

#[path = "main_runtime_interactive_session.rs"]
mod main_runtime_interactive_session;
use main_runtime_interactive_session::*;
#[path = "main_runtime_entry.rs"]
mod main_runtime_entry;
pub use main_runtime_entry::*;
#[path = "main_runtime_cli_management.rs"]
mod main_runtime_cli_management;
use main_runtime_cli_management::*;
#[path = "main_runtime_cli_extras.rs"]
mod main_runtime_cli_extras;
use main_runtime_cli_extras::*;
#[path = "main_runtime_mcp_catalog.rs"]
mod main_runtime_mcp_catalog;
use main_runtime_mcp_catalog::*;
#[path = "main_runtime_cli_controls.rs"]
mod main_runtime_cli_controls;
pub(crate) use main_runtime_cli_controls::*;
#[path = "main_runtime_diagnostics.rs"]
mod main_runtime_diagnostics;
pub(crate) use main_runtime_diagnostics::*;
#[path = "main_runtime_specs.rs"]
mod main_runtime_specs;
use main_runtime_specs::*;
#[path = "main_runtime_recipes.rs"]
mod main_runtime_recipes;
use main_runtime_recipes::*;
#[path = "main_runtime_recipes_plan.rs"]
mod main_runtime_recipes_plan;
use main_runtime_recipes_plan::*;
#[path = "main_runtime_remote_setup.rs"]
mod main_runtime_remote_setup;
use main_runtime_remote_setup::*;
#[path = "main_runtime_remote_daemon.rs"]
mod main_runtime_remote_daemon;
use main_runtime_remote_daemon::*;
#[path = "main_runtime_skills.rs"]
mod main_runtime_skills;
use main_runtime_skills::*;
#[path = "main_runtime_learning.rs"]
mod main_runtime_learning;
use main_runtime_learning::*;
#[path = "main_runtime_input.rs"]
mod headless_input;
#[path = "main_runtime_run_input_format.rs"]
mod main_runtime_run_input_format;
pub use main_runtime_run_input_format::*;
#[path = "main_runtime_cli_tools.rs"]
mod main_runtime_cli_tools;
pub(crate) use main_runtime_cli_tools::*;
#[path = "main_runtime_run_types.rs"]
mod main_runtime_run_types;
pub(crate) use main_runtime_run_types::*;
#[path = "main_runtime_run_exit_code.rs"]
mod main_runtime_run_exit_code;
pub use main_runtime_run_exit_code::*;
#[path = "main_runtime_daemon_session_client.rs"]
mod main_runtime_daemon_session_client;
pub(crate) use main_runtime_daemon_session_client::*;
#[path = "main_runtime_run_session.rs"]
mod main_runtime_run_session;
pub(crate) use main_runtime_run_session::*;
#[path = "main_runtime_run_output_schema.rs"]
mod main_runtime_run_output_schema;
pub(crate) use main_runtime_run_output_schema::*;
#[path = "main_runtime_output.rs"]
mod main_runtime_output;
pub(crate) use main_runtime_output::*;
#[path = "main_runtime_vendor_turn.rs"]
mod main_runtime_vendor_turn;
pub(crate) use main_runtime_vendor_turn::*;
pub(crate) use rightkit_agent_server_supervision::discovery::*;
#[path = "main_runtime_daemon_status.rs"]
mod main_runtime_daemon_status;
use main_runtime_daemon_status::*;
#[path = "main_runtime_daemon_sessions.rs"]
mod main_runtime_daemon_sessions;
use main_runtime_daemon_sessions::*;
#[path = "main_runtime_daemon_streams.rs"]
mod main_runtime_daemon_streams;
pub use main_runtime_daemon_streams::*;
#[path = "main_runtime_daemon_actions.rs"]
mod main_runtime_daemon_actions;
use main_runtime_daemon_actions::*;
#[path = "main_runtime_daemon_exports.rs"]
mod main_runtime_daemon_exports;
use main_runtime_daemon_exports::*;
#[path = "main_runtime_server.rs"]
mod main_runtime_server;
pub(crate) use main_runtime_server::*;
#[path = "main_runtime_config.rs"]
mod main_runtime_config;
pub(crate) use main_runtime_config::*;
#[path = "main_runtime_model_switch.rs"]
mod main_runtime_model_switch;
pub(crate) use main_runtime_model_switch::*;
#[path = "main_runtime_config_cmd.rs"]
mod main_runtime_config_cmd;
pub(crate) use main_runtime_config_cmd::*;

#[cfg(test)]
#[path = "main_runtime_vendor_initialize_tests.rs"]
mod vendor_initialize_tests;
