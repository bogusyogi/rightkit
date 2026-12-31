//! Workspace files, specifications, worktrees, environments and delivery routes.

#[cfg(test)]
use rightkit_agent_server_access::inline_host_init;
use rightkit_agent_server_contract::store_write;
use rightkit_agent_server_host::{github_signin, host_identity};

#[cfg(test)]
use rightkit_agent_server_state::scratch_state;
use rightkit_agent_server_stores::api_stores;

pub mod api_cloud_forge;
pub mod api_delivery;
pub mod api_environments;
pub mod api_fs_watch;
pub mod api_run_changes;
pub mod api_specs;
pub mod api_workspace;
pub mod api_worktree_pool;

mod api_permissions {
    pub(crate) use rightkit_agent_server_state::api::enforce_trusted_source_authority;
    pub(crate) use rightkit_agent_server_stores::api_stores::strip_verbatim_prefix;
}
mod api {
    #[cfg(test)]
    pub(crate) use rightkit_agent_server_state::api::workspace_trust_key;
    pub(crate) use rightkit_agent_server_state::api::{
        governed_workspace_worktree_pool, lock_recover, now_iso, now_millis,
        open_subagent_worktree_pool, DaemonState, LiveSession,
    };
}

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
