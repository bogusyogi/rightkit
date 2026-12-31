//! Agent settings, providers, plugins, model and execution routes.

use rightkit_agent_server_contract::{host_options, model_policy, store_write};
use rightkit_agent_server_host::host_identity;
use rightkit_agent_server_provider::inference_runtime;

#[cfg(test)]
use rightkit_agent_server_state::scratch_state;
use rightkit_agent_server_stores::api_stores;
use rightkit_agent_server_supervision::daemon;

pub mod api_accounts;
pub mod api_compaction_archives;
pub mod api_execution;
pub mod api_external_observations;
pub mod api_local_models;
pub mod api_lsp;
pub mod api_mcp;
pub mod api_memory;
pub mod api_plugins;
pub mod api_provider_auth;
pub mod api_settings;
pub mod api_tool_invocations;
pub mod api_tool_schemas;

mod api_permissions {
    pub(crate) use rightkit_agent_server_state::api::enforce_trusted_source_authority;
}
mod api {
    pub(crate) use rightkit_agent_server_contract::WorkspaceQuery;
    pub(crate) use rightkit_agent_server_state::api::require_license_feature;
    #[cfg(test)]
    pub(crate) use rightkit_agent_server_state::api::SharedStorage;
    pub(crate) use rightkit_agent_server_state::api::{
        lock_recover, now_iso, now_millis, plugin_prompt_context, DaemonSettingsStore, DaemonState,
        LiveSession,
    };
}

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
