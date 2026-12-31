//! Session handoff, teams, peer coordination and workspace collaboration routes.

use rightkit_agent_server_context::membrane_binding;
use rightkit_agent_server_host::host_identity;
use rightkit_agent_server_provider::background_provider;
#[cfg(test)]
use rightkit_agent_server_session::live_commands;
use rightkit_agent_server_session::rehydrate;

#[cfg(test)]
use rightkit_agent_server_state::scratch_state;
use rightkit_agent_server_stores::api_stores;
use rightkit_agent_server_supervision::daemon;

pub mod api_adapt;
pub mod api_browser_workspace;
pub mod api_context_folds;
pub mod api_coordination;
pub mod api_license_status;
pub mod api_membrane_background;
pub mod api_remote;
pub mod api_session_handoff;
pub mod api_side_question;
pub mod api_task_list;
pub mod api_teams;
pub mod hooks;
pub mod learning;
#[cfg(test)]
mod session_reader_tests;

mod api_permissions {
    pub(crate) use rightkit_agent_server_state::api::enforce_trusted_source_authority;
}
mod api {
    pub(crate) use rightkit_agent_server_state::api::{
        lock_recover, now_iso, DaemonState, LiveSession, SharedStorage,
    };
    #[cfg(test)]
    pub(crate) use rightkit_agent_server_state::api::{workspace_trust_key, SessionRuntimeOptions};
}

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
