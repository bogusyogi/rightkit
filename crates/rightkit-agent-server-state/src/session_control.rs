use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use crate::api::{DaemonState, LiveSession, SharedStorage};

#[derive(Clone)]
pub struct SessionControl(DaemonState);

impl DaemonState {
    pub fn session_control(&self) -> SessionControl {
        SessionControl(self.clone())
    }
}

impl SessionControl {
    pub fn get_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.0.get_session(id)
    }

    pub async fn resume_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.0.resume_session(id).await
    }

    pub fn create_session(
        &self,
        id: &str,
        role: Option<&str>,
        workspace_root: &str,
        title: &str,
        parent_session_id: Option<&str>,
    ) -> Arc<LiveSession> {
        self.0
            .create_session(id, role, workspace_root, title, parent_session_id)
    }

    pub async fn submit_text_with_trust(
        &self,
        id: &str,
        text: &str,
        trust_level: rightkit_agent_engine_protocol::ContentTrust,
        source: &str,
    ) -> Result<i64, String> {
        self.0
            .submit_text_with_trust(id, text, trust_level, source)
            .await
    }

    pub fn list_sessions(&self) -> Vec<Arc<LiveSession>> {
        self.0.list_sessions()
    }

    pub fn create_session_with_options(
        &self,
        id: &str,
        role: Option<&str>,
        workspace_root: &str,
        title: &str,
        parent_session_id: Option<&str>,
        options: crate::api::SessionRuntimeOptions,
    ) -> Arc<LiveSession> {
        self.0.create_session_with_options(
            id,
            role,
            workspace_root,
            title,
            parent_session_id,
            options,
        )
    }

    pub fn interrupt_live_children_of(&self, parent_id: &str) -> usize {
        self.0.interrupt_live_children_of(parent_id)
    }

    pub async fn run_conductor(
        &self,
        session_id: &str,
        goal: &str,
        dry_run: bool,
    ) -> Result<rightkit_agent_orchestration::coding::orchestrator::RunOutcome, String> {
        self.0.run_conductor(session_id, goal, dry_run).await
    }

    pub async fn spawn(
        &self,
        role: &str,
        task: &str,
        parent_session_id: &str,
        options: rightkit_agent_coding_tools::SubagentSpawnOptions,
    ) -> Result<String, String> {
        use rightkit_agent_coding_tools::SubagentSpawner;
        self.0.spawn(role, task, parent_session_id, options).await
    }

    pub fn create_recipe_session_with_toolset_policy(
        &self,
        id: &str,
        workspace_root: &str,
        title: &str,
        toolset_id: Option<&str>,
        active_skills: Vec<String>,
        execution_backend: Option<String>,
    ) -> Result<Arc<LiveSession>, axum::http::StatusCode> {
        self.0.create_recipe_session_with_toolset_policy(
            id,
            workspace_root,
            title,
            toolset_id,
            active_skills,
            execution_backend,
        )
    }

    pub async fn submit_text_with_trust_delivery(
        &self,
        id: &str,
        text: &str,
        trust_level: rightkit_agent_engine_protocol::ContentTrust,
        source: &str,
    ) -> Result<(i64, bool), String> {
        self.0
            .submit_text_with_trust_delivery(id, text, trust_level, source)
            .await
    }

    pub async fn benchmark_role(
        &self,
        role: &str,
        model_id: &str,
        goal: &str,
        repeats: u32,
        session_id: &str,
    ) -> rightkit_agent_orchestration::coding::BenchmarkReport {
        self.0
            .benchmark_role(role, model_id, goal, repeats, session_id)
            .await
    }

    pub async fn run_promotion(
        &self,
        role: &str,
        challenger_model: &str,
        goal: &str,
        repeats: u32,
        session_id: &str,
    ) -> rightkit_agent_orchestration::coding::PromotionDecision {
        self.0
            .run_promotion(role, challenger_model, goal, repeats, session_id)
            .await
    }

    pub fn message_dispatcher(&self) -> &dyn rightkit_agent_coding_tools::MessageDispatcher {
        &self.0
    }

    pub fn sessions(&self) -> &Mutex<HashMap<String, Arc<LiveSession>>> {
        &self.0.sessions
    }

    pub fn storage(&self) -> Option<&SharedStorage> {
        self.0.storage.as_ref()
    }
}
