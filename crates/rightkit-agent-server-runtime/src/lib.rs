//! Daemon health, diagnostics, skills and optional evaluation routes.

use rightkit_agent_server_context::{context_status, membrane_binding};
use rightkit_agent_server_contract::{host_options, store_write};
use rightkit_agent_server_host::{cli_log, host_identity, refused};
use rightkit_agent_server_log::audit;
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
    pub(crate) use rightkit_agent_server_state::api::{
        lock_recover, now_iso, now_millis, require_license_feature, DaemonState, DriverToolRequest,
        LiveSession, SessionRuntimeOptions,
    };
}

mod api_clients {
    #[cfg(feature = "benchmarks")]
    pub(crate) use crate::api_benchmarks::teardown::{
        stop_live_sessions, terminate_sessions, terminate_sessions_with,
    };
    pub(crate) use rightkit_agent_server_supervision::idle_fence::idle_resource_metrics;
}
mod api_mcp {
    pub(crate) use rightkit_agent_server_tools::mcp_config::read_mcp_config_file;
}
mod api_permissions {
    pub(crate) use rightkit_agent_server_state::api::enforce_trusted_source_authority;
}
mod api_plugins {
    pub(crate) use rightkit_agent_server_state::plugins::sync_runtime_middleware_from_plugins;
}
mod api_schedules {
    pub(crate) use rightkit_agent_server_stores::api_stores::{
        schedule_store, schedules_store_path,
    };
}
mod api_workspace {
    pub(crate) use rightkit_agent_server_workspace::file_policy::resolve_workspace_file;
}
mod inline_host_init {
    pub(crate) use rightkit_agent_server_stores::api_stores::workspace_trust_for;
}
mod scheduler {
    pub(crate) use rightkit_scheduler::model::{DeliveryTarget, ScheduleEntry};
    pub(crate) use rightkit_scheduler::time::{
        current_epoch_minute, next_due_epoch_minute_in_time_zone, normalize_time_zone,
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
