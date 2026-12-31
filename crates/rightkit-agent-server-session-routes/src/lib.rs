//! Session lifecycle, messages, approvals and driver routes.

use rightkit_agent_server_config::inference_runtime;
use rightkit_agent_server_contract::{host_options, store_write};
use rightkit_agent_server_driver::driver_host_runtime;
use rightkit_agent_server_host::{host_identity, refused, startup};
use rightkit_agent_server_log::{native_transcript_exporter, user_rules};
use rightkit_agent_server_session::{plan_exit, rehydrate, resume_refusal};
#[cfg(test)]
use rightkit_agent_server_state::scratch_state;

/// The context over a daemon state, for this crate's tests.
#[cfg(test)]
pub(crate) fn ctx_of(
    state: &rightkit_agent_server_state::api::DaemonState,
) -> ctx::SessionRoutesCtx {
    ctx::SessionRoutesCtx {
        storage: state.storage.clone(),
        sessions: state.sessions.clone(),
        deleted_session_ids: state.deleted_session_ids.clone(),
        bound_port: state.bound_port,
        database_path: state.database_path.clone(),
        storage_open_failure: state.storage_open_failure.clone(),
        cli_registry: state.cli_registry.clone(),
        driver_host: state.driver_host.clone(),
        driver_authority_lock: state.driver_authority_lock.clone(),
        cli_executor: state.cli_executor.clone(),
        qualification_bindings: state.qualification_bindings.clone(),
        cli_recovery_live_generations: state.cli_recovery_live_generations.clone(),
        cli_bridge: state.cli_bridge.clone(),
        cli_delegation_policies: state.cli_delegation_policies.clone(),
        cli_delegation_policy: state.cli_delegation_policy.clone(),
        specs: state.specs.clone(),
        spec_store_path: state.spec_store_path.clone(),
        memory_backend: state.memory_backend.clone(),
        permission_rule_store: state.permission_rule_store.clone(),
        permission_rule_store_path: state.permission_rule_store_path.clone(),
        transcript_exporter: state.transcript_exporter.clone(),
        execution_backends: state.execution_backends.clone(),
        license: state.license(),
        trust: rightkit_agent_server_contract::skills_ctx::WorkspaceTrustRecords::new(
            state.workspace_trust_store.clone(),
            state.workspace_trust_store_path.clone(),
        ),
        control: state.session_control(),
    }
}
use rightkit_agent_server_contract::api_stores;
use rightkit_agent_server_state::{daemon_state, session_release};
use rightkit_agent_server_tools::approval_binding;

pub mod api_cloud_workspaces;
pub mod api_drivers;
pub mod api_sessions;
pub mod ctx;

#[path = "session_api.rs"]
pub mod api;

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
