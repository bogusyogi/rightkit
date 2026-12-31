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
pub mod ctx;
pub mod hooks;
pub mod learning;
#[cfg(test)]
mod session_reader_tests;

/// The context over a daemon state, for this crate's tests.
#[cfg(test)]
pub(crate) fn ctx_of(
    state: &rightkit_agent_server_state::api::DaemonState,
) -> ctx::CollaborationCtx {
    ctx::CollaborationCtx {
        storage: state.storage.clone(),
        sessions: state.sessions.clone(),
        database_path: state.database_path.clone(),
        live_teams: state.live_teams.clone(),
        team_store_path: state.team_store_path.clone(),
        message_history: state.message_history.clone(),
        message_store_path: state.message_store_path.clone(),
        telegram_status: state.telegram_status.clone(),
        license_gate: state.license_gate.clone(),
        license_enforced: state.license_enforced,
        engine_cfg: state.engine_cfg.clone(),
        token: state.token.clone(),
        bound_port: state.bound_port,
        runtime_middleware: state.runtime_middleware.clone(),
        learning: state.learning.clone(),
        memory_consolidation_status: state.memory_consolidation_status.clone(),
        workspace_trust_store: state.workspace_trust_store.clone(),
        license: state.license(),
        control: state.session_control(),
    }
}

mod api_permissions {
    pub(crate) use rightkit_agent_server_state::api::enforce_trusted_source_authority;
}
mod api {
    pub(crate) use crate::ctx::CollaborationCtx;
    #[cfg(test)]
    pub(crate) use rightkit_agent_server_state::api::DaemonState;
    pub(crate) use rightkit_agent_server_state::api::{
        lock_recover, now_iso, LiveSession, SharedStorage,
    };
    #[cfg(test)]
    pub(crate) use rightkit_agent_server_state::api::{workspace_trust_key, SessionRuntimeOptions};
}

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
