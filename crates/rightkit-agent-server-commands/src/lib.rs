//! Command execution, slash command rendering and instruction discovery.

use rightkit_agent_server_access::{api_browser_consent, api_permissions};
use rightkit_agent_server_automation::api_schedules;
use rightkit_agent_server_cli::cli;
use rightkit_agent_server_context::context_status;
use rightkit_agent_server_contract::host_options;
use rightkit_agent_server_extensions::{api_mcp, api_plugins, api_settings};
use rightkit_agent_server_host::host_identity;
use rightkit_agent_server_projects::api_specs;
use rightkit_agent_server_provider::provider_client;
use rightkit_agent_server_runtime::{api_benchmarks, api_skills, doctor};
use rightkit_agent_server_session_routes::api_sessions;

#[cfg(test)]
use rightkit_agent_server_state::scratch_state;
use rightkit_agent_server_stores::api_stores;
use rightkit_agent_server_tools::inline_shell_runner;

mod api_command_mcp;
mod api_command_renderers;
pub mod api_commands;
pub mod composition;
pub mod custom_commands;

#[path = "command_api.rs"]
pub mod api;

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
