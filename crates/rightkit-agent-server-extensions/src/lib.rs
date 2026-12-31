//! Agent settings, providers, plugins, model and execution routes.

use rightkit_agent_server_config::inference_runtime;
use rightkit_agent_server_contract::{host_options, model_policy, store_write};
use rightkit_agent_server_host::host_identity;

use rightkit_agent_server_contract::api_stores;
#[cfg(test)]
use rightkit_agent_server_state::scratch_state;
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
pub mod ctx;

/// The context over a daemon state, for this crate's tests.
#[cfg(test)]
pub(crate) fn ctx_of(state: &rightkit_agent_server_state::api::DaemonState) -> ctx::ExtensionsCtx {
    ctx::ExtensionsCtx {
        storage: state.storage.clone(),
        sessions: state.sessions.clone(),
        settings: state.settings.clone(),
        plugin_dir: state.plugin_dir.clone(),
        plugin_marketplace_path: state.plugin_marketplace_path.clone(),
        mcp_user_config_path: state.mcp_user_config_path.clone(),
        execution_backends: state.execution_backends.clone(),
        session_plugin_activations: state.session_plugin_activations.clone(),
        provider_extensions: state.provider_extensions.clone(),
        mcp_pool: state.mcp_pool.clone(),
        tool_invocation_cancellations: state.tool_invocation_cancellations.clone(),
        external_observations: state.external_observations.clone(),
        inference_scheduler: state.inference_scheduler.clone(),
        agent_registry: state.agent_registry.clone(),
        runtime_middleware: state.runtime_middleware.clone(),
        license: state.license(),
        control: state.session_control(),
    }
}

mod api_permissions {
    pub(crate) use rightkit_agent_server_state::api::enforce_trusted_source_authority;
}
mod api {
    pub(crate) use crate::ctx::ExtensionsCtx;
    pub(crate) use rightkit_agent_server_contract::WorkspaceQuery;
    #[cfg(test)]
    pub(crate) use rightkit_agent_server_state::api::SharedStorage;
    pub(crate) use rightkit_agent_server_state::api::{
        lock_recover, now_iso, now_millis, plugin_prompt_context, DaemonSettingsStore, LiveSession,
    };
}

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
