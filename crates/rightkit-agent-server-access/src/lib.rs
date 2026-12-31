//! Agent server authentication, permission checks and client leases.

use rightkit_agent_server_context::membrane_binding;
use rightkit_agent_server_contract::{host_options, store_write};
use rightkit_agent_server_host::{harness_options, host_identity};
#[cfg(test)]
use rightkit_agent_server_state::scratch_state;

/// The context over a daemon state, for this crate's tests.
#[cfg(test)]
pub(crate) fn ctx_of(state: &rightkit_agent_server_state::api::DaemonState) -> ctx::AccessCtx {
    ctx::AccessCtx {
        sessions: state.sessions.clone(),
        presence: state.presence.clone(),
        permission_rule_store: state.permission_rule_store.clone(),
        permission_rule_store_path: state.permission_rule_store_path.clone(),
        permission_denials: state.permission_denials.clone(),
        permission_denial_store_path: state.permission_denial_store_path.clone(),
        workspace_trust_store: state.workspace_trust_store.clone(),
        workspace_trust_store_path: state.workspace_trust_store_path.clone(),
        license: state.license(),
        control: state.session_control(),
    }
}
use rightkit_agent_server_contract::api_stores;
use rightkit_agent_server_state::{daemon_state, session_release};
use rightkit_agent_server_supervision::daemon;

pub mod api_browser_consent;
pub mod api_clients;
pub mod api_permissions;
pub mod auth;
pub mod ctx;
pub mod guest_shares;
pub mod idle_eviction;
pub mod inline_host_init;
pub mod web_credentials;

mod api {
    pub(crate) use crate::ctx::AccessCtx;
    pub(crate) use rightkit_agent_server_state::api::{
        lock_recover, now_iso, now_millis, parse_workspace_trust_label, workspace_trust_key,
        workspace_trust_label, DaemonState, LiveSession,
    };
}

pub use rightkit_agent_server_contract::WorkspaceQuery;
pub use rightkit_agent_server_state::api::require_license_feature;

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
