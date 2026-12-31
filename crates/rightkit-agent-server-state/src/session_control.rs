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

    #[cfg(feature = "benchmarks")]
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

    pub async fn resume_session_with_ws(
        &self,
        id: &str,
        ws_override: Option<&str>,
    ) -> Option<Arc<LiveSession>> {
        self.0.resume_session_with_ws(id, ws_override).await
    }

    pub async fn resume_session_trusted(&self, id: &str, workspace_root: &str) -> bool {
        self.0.resume_session_trusted(id, workspace_root).await
    }

    pub fn handoff_intake_is_fenced(&self, session_id: &str) -> bool {
        self.0.handoff_intake_is_fenced(session_id)
    }

    pub fn session_workspace_trust(&self, root: &str) -> rightkit_agent_policy::WorkspaceTrust {
        self.0.session_workspace_trust(root)
    }

    pub fn cli_launch_contexts(&self) -> Option<&crate::api::StoredCliLaunchContexts> {
        self.0.cli_launch_contexts()
    }

    pub fn dispatch_classifier(
        &self,
    ) -> Option<Arc<dyn rightkit_agent_orchestration::coding::DispatchClassifier>> {
        self.0.dispatch_classifier()
    }

    pub fn linked_isolation_refusal(
        &self,
        live: &LiveSession,
        mode: rightkit_agent_policy::PermissionMode,
        trust: rightkit_agent_policy::WorkspaceTrust,
    ) -> Option<String> {
        self.0.linked_isolation_refusal(live, mode, trust)
    }

    pub fn sessions(&self) -> &Mutex<HashMap<String, Arc<LiveSession>>> {
        &self.0.sessions
    }

    pub fn storage(&self) -> Option<&SharedStorage> {
        self.0.storage.as_ref()
    }

    pub fn team_directory(&self) -> &dyn rightkit_agent_coding_tools::TeamDirectory {
        &self.0
    }

    pub async fn submit_remote_channel_text_with_nonce(
        &self,
        id: &str,
        channel_id: &str,
        text: &str,
        labels: (Option<&str>, Option<&str>),
        nonce: Option<String>,
    ) -> Result<i64, String> {
        let (source, target) = labels;
        self.0
            .submit_remote_channel_text_with_nonce(id, channel_id, text, source, target, nonce)
            .await
    }
}

mod sealed {
    pub trait Daemon {
        fn daemon(&self) -> &super::DaemonState;
    }
}

/// The daemon state or a handle over it, for the functions of this crate that take either.
pub trait DaemonHandle: sealed::Daemon {}
impl sealed::Daemon for DaemonState {
    fn daemon(&self) -> &DaemonState {
        self
    }
}
impl sealed::Daemon for SessionControl {
    fn daemon(&self) -> &DaemonState {
        &self.0
    }
}
impl DaemonHandle for DaemonState {}
impl DaemonHandle for SessionControl {}
pub(crate) use sealed::Daemon;
