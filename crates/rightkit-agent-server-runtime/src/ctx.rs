//! What each family of runtime routes holds in place of the whole daemon state: health,
//! runtime (learning, observability, context, resources) and benchmarks.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use rightkit_agent_daemon::{DaemonSettingsStore, EngineConfig};
use rightkit_agent_orchestration::coding::{AgentRegistry, BlindComparison};
use rightkit_agent_server_config::inference_runtime::InferenceScheduler;
use rightkit_agent_server_contract::api_stores::PersistentPermissionRuleStore;
use rightkit_agent_server_host::license_handle::License;
use rightkit_agent_server_log::audit::AuditLog;
use rightkit_agent_server_log::observation::ObservationStore;
use rightkit_agent_server_log::rollout_store::RolloutStore;
use rightkit_agent_server_log::trajectory::TrajectoryStore;
use rightkit_agent_server_log::SharedStorage;
use rightkit_agent_server_services::lessons::LearningHarness;
use rightkit_agent_server_state::api::{LiveSession, SessionRuntimeOptions, TelegramRemoteStatus};
use rightkit_agent_server_state::session_control::SessionControl;

type Sessions = Arc<Mutex<HashMap<String, Arc<LiveSession>>>>;

/// The health, readiness and diagnostics routes.
#[derive(Clone)]
pub struct HealthCtx {
    pub bound_port: u16,
    pub database_path: String,
    pub denial_tracker: Arc<Mutex<rightkit_agent_policy::DenialTracker>>,
    pub permission_rule_store: Arc<Mutex<PersistentPermissionRuleStore>>,
    pub permission_rule_store_path: PathBuf,
    pub storage: Option<SharedStorage>,
    pub engine_cfg: Option<EngineConfig>,
    pub execution_backends: Arc<Mutex<rightkit_sandbox::execution::ExecutionBackendRegistry>>,
    pub license: License,
    pub license_enforced: bool,
    pub mcp_user_config_path: PathBuf,
    pub telegram_status: TelegramRemoteStatus,
    pub settings: Arc<Mutex<DaemonSettingsStore>>,
}

impl HealthCtx {
    pub fn current_license_features(&self) -> HashSet<String> {
        self.license.current_license_features()
    }

    pub fn has_license_feature(&self, feature: &str) -> bool {
        self.license.has_license_feature(feature)
    }
}

/// The learning, observability, context and resource routes, and the resource sampler.
#[derive(Clone)]
pub struct RuntimeCtx {
    pub membrane: Arc<dyn rightkit_memory_client::membrane::MembraneBackend + Send + Sync>,
    pub context_degraded: Option<String>,
    pub learning: LearningHarness,
    pub instincts: Arc<Mutex<rightkit_agent_learning::InstinctStore>>,
    pub observations: ObservationStore,
    pub rollouts: RolloutStore,
    pub audit: AuditLog,
    pub plugin_dir: PathBuf,
    pub runtime_middleware:
        Arc<Mutex<rightkit_agent_engine_runtime_middleware::RuntimeMiddlewareRegistry>>,
    pub trajectories: TrajectoryStore,
    pub inference_scheduler: InferenceScheduler,
    pub mcp_pool: Arc<rightkit_mcp::agent_mcp::McpTransportPool>,
    pub sessions: Sessions,
    pub storage: Option<SharedStorage>,
    pub engine_cfg: Option<EngineConfig>,
    pub license: License,
}

impl RuntimeCtx {
    pub fn get_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        crate::api::lock_recover(&self.sessions, "sessions")
            .get(id)
            .cloned()
    }

    pub fn context_degraded_reason(&self) -> Option<&str> {
        self.context_degraded.as_deref()
    }

    pub fn active_instinct_rules(&self) -> Vec<String> {
        crate::api::lock_recover(&self.instincts, "instincts")
            .active()
            .iter()
            .map(|instinct| instinct.rule.clone())
            .collect()
    }
}

/// 402 or 403 when the licence does not cover `feature`.
pub(crate) fn require_license_feature(state: &RuntimeCtx, feature: &str) -> Result<(), StatusCode> {
    state.license.require_license_feature(feature)
}

/// The benchmark, soak and skill-benchmark routes.
#[derive(Clone)]
pub struct BenchmarksCtx {
    pub audit: AuditLog,
    pub comparisons: Arc<Mutex<HashMap<String, BlindComparison>>>,
    pub storage: Option<SharedStorage>,
    pub agent_registry: Arc<AgentRegistry>,
    pub database_path: String,
    pub deleted_session_ids: Arc<Mutex<HashSet<String>>>,
    pub engine_cfg: Option<EngineConfig>,
    pub sessions: Sessions,
    pub settings: Arc<Mutex<DaemonSettingsStore>>,
    pub token: String,
    pub skill_dirs: Vec<PathBuf>,
    pub runtime: RuntimeCtx,
    pub control: SessionControl,
}

impl BenchmarksCtx {
    pub fn get_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.control.get_session(id)
    }

    pub fn list_sessions(&self) -> Vec<Arc<LiveSession>> {
        self.control.list_sessions()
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
}

/// The SkillOpt routes.
#[derive(Clone)]
pub struct SkillOptCtx {
    pub skillopt_runs: Arc<Mutex<rightkit_agent_learning::SkillOptimizationStore>>,
    pub skillopt_store_path: Option<PathBuf>,
    pub license: License,
}
