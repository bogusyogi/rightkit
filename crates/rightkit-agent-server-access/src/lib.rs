//! Agent server authentication, permission checks and client leases.

use rightkit_agent_server_context::membrane_binding;
use rightkit_agent_server_contract::{host_options, store_write};
use rightkit_agent_server_host::{harness_options, host_identity};
#[cfg(test)]
use rightkit_agent_server_state::scratch_state;
use rightkit_agent_server_state::{daemon_state, session_release};
use rightkit_agent_server_stores::api_stores;
use rightkit_agent_server_supervision::daemon;

pub mod api_browser_consent;
pub mod api_clients;
pub mod api_permissions;
pub mod auth;
pub mod guest_shares;
pub mod idle_eviction;
pub mod inline_host_init;
pub mod web_credentials;

mod api {
    pub(crate) use rightkit_agent_server_state::api::{
        lock_recover, now_iso, now_millis, parse_workspace_trust_label, workspace_trust_key,
        workspace_trust_label, DaemonState, LiveSession,
    };
}

use axum::http::StatusCode;
use rightkit_agent_server_state::api::DaemonState;

#[derive(serde::Deserialize)]
pub struct WorkspaceQuery {
    #[serde(default)]
    #[serde(rename = "workspaceRoot", alias = "workspace_root")]
    pub workspace_root: String,
}

pub fn require_license_feature(state: &DaemonState, feature: &str) -> Result<(), StatusCode> {
    if state.has_license_feature(feature) {
        Ok(())
    } else {
        Err(StatusCode::PAYMENT_REQUIRED)
    }
}

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
