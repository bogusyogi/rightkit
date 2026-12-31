//! Agent server host identity, startup, licensing, logging and launch integrations.

/// Server release used by host identity and by the resume-format compatibility check.
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

use rightkit_agent_server_contract::host_options;

pub mod cli_journal;
pub mod cli_log;
pub mod github_api;
pub mod github_signin;
pub mod guest_share_store;
pub mod harness_options;
pub mod host_identity;
pub mod license;
pub mod license_handle;
pub mod license_ipc;
pub mod listener_guard;
pub mod open_url;
pub mod owner_auth;
pub mod refused;
pub mod startup;

/// Whether this host serves a browser client at all.
pub fn web_client_enabled() -> bool {
    !crate::host_options::web_client_assets().is_empty()
}
