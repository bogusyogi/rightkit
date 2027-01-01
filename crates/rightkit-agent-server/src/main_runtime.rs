use crate::api::{build_router, now_iso, DaemonState, SharedStorage};
use crate::cli::{
    AppCommand, Cli, Command, CompletionShell, DebugCommand, DiagnosticsCommand, ExecpolicyCommand,
    FeaturesCommand, ImportSource, LaunchCli, McpCommand, OutputFormat, PluginCommand,
    ProviderCommand, RecipeCommand, RemoteCommand, SkillCommand, SpecCommand,
};
use crate::inline_host_init::{trust_workspace, workspace_trust_for};
use crate::startup::generate_token;
use crate::{
    api_recipes, api_specs, audit, doctor, evo_db, learning, mcp_server, observation, scheduler,
    telegram_task, trajectory,
};
use rightkit_agent_orchestration::coding::registry::AgentRegistry;
use rightkit_agent_recipes::{
    build_recipe_deeplink, recipe_checksum, render_recipe, stable_recipe_id,
    validate_recipe_with_catalog, InstalledRecipe, Recipe, RecipeRun, RecipeRunStatus,
    RecipeSource, RecipeStore, RecipeVerdict,
};
pub(crate) use rightkit_agent_server_config::*;
pub(crate) use rightkit_agent_server_preferences::*;
use rightkit_daemon::loopback::{LoopbackRecord, RecordLabels};
use std::io::Write;
use std::sync::Arc;

use crate::api::lock_recover;
pub use crate::cli::InputFormat;
pub(crate) use rightkit_agent_server_console::main_runtime::*;
#[path = "main_runtime_entry.rs"]
mod main_runtime_entry;
pub(crate) use main_runtime_entry::*;
#[path = "main_runtime_cli_management.rs"]
mod main_runtime_cli_management;
use main_runtime_cli_management::*;
#[path = "main_runtime_cli_extras.rs"]
mod main_runtime_cli_extras;
use main_runtime_cli_extras::*;
#[path = "main_runtime_mcp_catalog.rs"]
mod main_runtime_mcp_catalog;
use main_runtime_mcp_catalog::*;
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
pub use rightkit_agent_server_cli::client::*;
pub(crate) use rightkit_agent_server_cli::run::*;
pub(crate) use rightkit_agent_server_supervision::discovery::*;
#[path = "main_runtime_daemon_status.rs"]
mod main_runtime_daemon_status;
use main_runtime_daemon_status::*;
#[path = "main_runtime_server.rs"]
mod main_runtime_server;
pub(crate) use main_runtime_server::*;
