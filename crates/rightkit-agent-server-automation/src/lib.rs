//! Workflow scheduling, triggers, recipes, toolsets and notifications.

use rightkit_agent_server_contract::{host_options, store_write};
use rightkit_agent_server_host::host_identity;
use rightkit_agent_server_live::presence as api_clients;
use rightkit_agent_server_session::plan_exit;

#[cfg(test)]
use rightkit_agent_server_state::scratch_state;

/// A context over a scratch daemon, for this crate's tests.
#[cfg(test)]
pub(crate) fn scratch_ctx() -> ctx::AutomationCtx {
    let state = scratch_state::scratch_daemon();
    ctx::AutomationCtx {
        recipes: state.recipes.clone(),
        recipe_store_path: state.recipe_store_path.clone(),
        workflows_feature: state.workflows_feature.clone(),
        workflow_api_state: state.workflow_api_state.clone(),
        audit: state.audit.clone(),
        database_path: state.database_path.clone(),
        storage: state.storage.clone(),
        runtime_middleware: state.runtime_middleware.clone(),
        license: state.license(),
        control: state.session_control(),
    }
}
use rightkit_agent_server_stores::api_stores;
use rightkit_agent_server_tools::session_tool_catalog;
use rightkit_agent_server_workflow::workflow;

pub mod api_notifications;
pub mod api_recipes;
pub mod api_schedules;
pub mod api_toolsets;
pub mod api_triggers;
pub mod api_workflows;
pub mod ctx;
pub mod scheduler;
pub mod unattended_guard;
pub mod workflow_dispatcher;

mod api_permissions {
    pub(crate) use rightkit_agent_server_state::api::enforce_trusted_source_authority;
}
mod api {
    pub(crate) use crate::ctx::{require_license_feature, AutomationCtx};
    pub(crate) use rightkit_agent_server_state::api::{
        lock_recover, now_iso, now_millis, push_session_artifact, trust_envelope, LiveSession,
        SessionRuntimeOptions,
    };
}

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
