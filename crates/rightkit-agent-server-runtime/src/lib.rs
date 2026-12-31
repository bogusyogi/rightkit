//! Daemon health, diagnostics, skills and optional evaluation routes.

use rightkit_agent_server_access::{api_clients, api_permissions, inline_host_init};
use rightkit_agent_server_automation::{api_schedules, scheduler};
use rightkit_agent_server_context::{context_status, membrane_binding};
use rightkit_agent_server_contract::{host_options, store_write};
use rightkit_agent_server_extensions::{api_mcp, api_plugins};
use rightkit_agent_server_host::{cli_log, host_identity, refused};
use rightkit_agent_server_log::audit;
use rightkit_agent_server_projects::api_workspace;
use rightkit_agent_server_provider::skill_loop;
use rightkit_agent_server_state::daemon_state;
#[cfg(test)]
use rightkit_agent_server_state::scratch_state;
use rightkit_agent_server_stores::api_stores;

pub mod api_health;
pub mod api_runtime;
pub mod api_skills;
pub mod doctor;
pub mod harness_radar_feed;

mod api {
    pub(crate) use rightkit_agent_server_access::require_license_feature;
    pub(crate) use rightkit_agent_server_state::api::{
        lock_recover, now_iso, now_millis, DaemonState, DriverToolRequest, LiveSession,
        SessionRuntimeOptions,
    };
}

#[cfg(feature = "benchmarks")]
pub mod api_benchmarks;
#[cfg(not(feature = "benchmarks"))]
#[path = "api_benchmarks_off.rs"]
pub mod api_benchmarks;

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
