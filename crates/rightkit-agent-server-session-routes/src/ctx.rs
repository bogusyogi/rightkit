//! What the session and driver routes hold in place of the whole daemon state.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use rightkit_agent_server_contract::api_stores::PersistentPermissionRuleStore;
use rightkit_agent_server_contract::skills_ctx::WorkspaceTrustRecords;
use rightkit_agent_server_driver::cli_recovery_runtime::LiveGenerationTable;
use rightkit_agent_server_driver::driver_host_runtime::{DaemonCliDriverBridge, DriverHostRuntime};
use rightkit_agent_server_host::license_handle::License;
use rightkit_agent_server_log::native_transcript_exporter::NativeTranscriptExporter;
use rightkit_agent_server_log::SharedStorage;
use rightkit_agent_server_state::api::{LiveSession, SessionRuntimeOptions};
use rightkit_agent_server_state::session_control::SessionControl;
use rightkit_agents::driver_host::cli_runtime;

type Sessions = Arc<Mutex<HashMap<String, Arc<LiveSession>>>>;

#[derive(Clone)]
pub struct SessionRoutesCtx {
    pub storage: Option<SharedStorage>,
    pub sessions: Sessions,
    pub deleted_session_ids: Arc<Mutex<HashSet<String>>>,
    pub bound_port: u16,
    pub database_path: String,
    pub storage_open_failure: Option<String>,
    pub cli_registry: Arc<cli_runtime::CliAdapterRegistry>,
    pub driver_host: DriverHostRuntime,
    pub driver_authority_lock: Arc<tokio::sync::Mutex<()>>,
    pub cli_executor: Option<Arc<cli_runtime::AuthenticatedCliExecutor>>,
    pub qualification_bindings: Arc<std::sync::RwLock<HashSet<String>>>,
    pub cli_recovery_live_generations: Arc<LiveGenerationTable>,
    pub cli_bridge: Option<Arc<DaemonCliDriverBridge>>,
    pub cli_delegation_policies: Arc<Mutex<HashMap<String, cli_runtime::CliDelegationPolicy>>>,
    pub cli_delegation_policy: cli_runtime::CliDelegationPolicy,
    pub specs: Arc<Mutex<rightkit_evidence::SpecStore>>,
    pub spec_store_path: Option<PathBuf>,
    pub memory_backend: Arc<dyn rightkit_memory_client::backend::MemoryBackend>,
    pub permission_rule_store: Arc<Mutex<PersistentPermissionRuleStore>>,
    pub permission_rule_store_path: PathBuf,
    pub transcript_exporter: Option<Arc<NativeTranscriptExporter>>,
    pub execution_backends: Arc<Mutex<rightkit_sandbox::execution::ExecutionBackendRegistry>>,
    pub license: License,
    pub trust: WorkspaceTrustRecords,
    pub control: SessionControl,
}

impl SessionRoutesCtx {
    pub fn get_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.control.get_session(id)
    }

    pub fn list_sessions(&self) -> Vec<Arc<LiveSession>> {
        self.control.list_sessions()
    }

    pub async fn resume_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.control.resume_session(id).await
    }

    pub async fn resume_session_with_ws(
        &self,
        id: &str,
        ws_override: Option<&str>,
    ) -> Option<Arc<LiveSession>> {
        self.control.resume_session_with_ws(id, ws_override).await
    }

    pub async fn resume_session_trusted(&self, id: &str, workspace_root: &str) -> bool {
        self.control
            .resume_session_trusted(id, workspace_root)
            .await
    }

    pub fn create_session(
        &self,
        id: &str,
        role: Option<&str>,
        workspace_root: &str,
        title: &str,
        parent_session_id: Option<&str>,
    ) -> Arc<LiveSession> {
        self.control
            .create_session(id, role, workspace_root, title, parent_session_id)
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

    pub async fn spawn(
        &self,
        role: &str,
        task: &str,
        parent_session_id: &str,
        options: rightkit_agent_coding_tools::SubagentSpawnOptions,
    ) -> Result<String, String> {
        self.control
            .spawn(role, task, parent_session_id, options)
            .await
    }

    pub async fn run_conductor(
        &self,
        session_id: &str,
        goal: &str,
        dry_run: bool,
    ) -> Result<rightkit_agent_orchestration::coding::orchestrator::RunOutcome, String> {
        self.control.run_conductor(session_id, goal, dry_run).await
    }

    pub fn interrupt_live_children_of(&self, parent_id: &str) -> usize {
        self.control.interrupt_live_children_of(parent_id)
    }

    pub fn cli_launch_contexts(
        &self,
    ) -> Option<&rightkit_agent_server_state::api::StoredCliLaunchContexts> {
        self.control.cli_launch_contexts()
    }

    pub fn dispatch_classifier(
        &self,
    ) -> Option<Arc<dyn rightkit_agent_orchestration::coding::DispatchClassifier>> {
        self.control.dispatch_classifier()
    }

    pub fn handoff_intake_is_fenced(&self, session_id: &str) -> bool {
        self.control.handoff_intake_is_fenced(session_id)
    }

    pub fn workspace_trust_for(
        &self,
        workspace_root: &str,
    ) -> rightkit_agent_policy::WorkspaceTrust {
        self.trust.trust_for(workspace_root)
    }

    pub fn session_workspace_trust(
        &self,
        workspace_root: &str,
    ) -> rightkit_agent_policy::WorkspaceTrust {
        self.control.session_workspace_trust(workspace_root)
    }
}

/// 402 or 403 when the licence does not cover `feature`.
pub fn require_license_feature(state: &SessionRoutesCtx, feature: &str) -> Result<(), StatusCode> {
    state.license.require_license_feature(feature)
}
