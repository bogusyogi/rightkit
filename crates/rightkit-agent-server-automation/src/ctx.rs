//! What the automation routes, the scheduler and the workflow dispatcher hold in place of the
//! whole daemon state.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use rightkit_agent_recipes::RecipeStore;
use rightkit_agent_server_host::license_handle::License;
use rightkit_agent_server_log::audit::AuditLog;
use rightkit_agent_server_log::SharedStorage;
use rightkit_agent_server_state::api::{LiveSession, SessionRuntimeOptions};
use rightkit_agent_server_state::session_control::SessionControl;
use rightkit_agent_server_workflow::workflow::state::WorkflowApiState;
use rightkit_workflow::control_plane::prelude::FeatureGate;

#[derive(Clone)]
pub struct AutomationCtx {
    pub recipes: Arc<Mutex<RecipeStore>>,
    pub recipe_store_path: Option<PathBuf>,
    pub workflows_feature: FeatureGate,
    pub workflow_api_state: Option<Arc<WorkflowApiState>>,
    pub audit: AuditLog,
    pub database_path: String,
    pub storage: Option<SharedStorage>,
    pub runtime_middleware:
        Arc<Mutex<rightkit_agent_engine_runtime_middleware::RuntimeMiddlewareRegistry>>,
    pub license: License,
    pub control: SessionControl,
}

impl AutomationCtx {
    pub fn get_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.control.get_session(id)
    }

    pub fn list_sessions(&self) -> Vec<Arc<LiveSession>> {
        self.control.list_sessions()
    }

    pub fn create_session_with_options(
        &self,
        id: &str,
        role: Option<&str>,
        workspace_root: &str,
        title: &str,
        parent_session_id: Option<&str>,
        options: SessionRuntimeOptions,
    ) -> Arc<LiveSession> {
        self.control.create_session_with_options(
            id,
            role,
            workspace_root,
            title,
            parent_session_id,
            options,
        )
    }

    pub fn interrupt_live_children_of(&self, parent_id: &str) -> usize {
        self.control.interrupt_live_children_of(parent_id)
    }

    pub fn has_license_feature(&self, feature: &str) -> bool {
        self.license.has_license_feature(feature)
    }
}

/// 402 or 403 when the licence does not cover `feature`.
pub(crate) fn require_license_feature(
    state: &AutomationCtx,
    feature: &str,
) -> Result<(), StatusCode> {
    state.license.require_license_feature(feature)
}
