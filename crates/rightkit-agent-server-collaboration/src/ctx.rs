//! What the collaboration routes and the daily analyzer hold in place of the whole daemon state.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rightkit_agent_daemon::EngineConfig;
use rightkit_agent_server_contract::api_stores::{MessageHistoryRow, WorkspaceTrustStore};
use rightkit_agent_server_host::license::LicenseGate;
use rightkit_agent_server_host::license_handle::License;
use rightkit_agent_server_services::lessons::LearningHarness;
use rightkit_agent_server_session::session_reader::SessionReader;
use rightkit_agent_server_state::api::{
    LiveSession, SessionRuntimeOptions, SharedStorage, TelegramRemoteStatus,
};
use rightkit_agent_server_state::session_control::SessionControl;

type Sessions = Arc<Mutex<HashMap<String, Arc<LiveSession>>>>;

#[derive(Clone)]
pub struct CollaborationCtx {
    pub storage: Option<SharedStorage>,
    pub sessions: Sessions,
    pub database_path: String,
    pub live_teams: Arc<Mutex<HashMap<String, rightkit_agent_coding_tools::TeamDefinition>>>,
    pub team_store_path: PathBuf,
    pub message_history: Arc<Mutex<Vec<MessageHistoryRow>>>,
    pub message_store_path: PathBuf,
    pub telegram_status: TelegramRemoteStatus,
    pub license_gate: Option<Arc<LicenseGate>>,
    pub license_enforced: bool,
    pub engine_cfg: Option<EngineConfig>,
    pub token: String,
    pub bound_port: u16,
    pub runtime_middleware:
        Arc<Mutex<rightkit_agent_engine_runtime_middleware::RuntimeMiddlewareRegistry>>,
    pub learning: LearningHarness,
    pub memory_consolidation_status:
        rightkit_memory_client::consolidation_status::ConsolidationStatusState,
    pub workspace_trust_store: Arc<Mutex<WorkspaceTrustStore>>,
    pub license: License,
    pub control: SessionControl,
}

impl CollaborationCtx {
    pub fn get_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.control.get_session(id)
    }

    pub fn session_reader(&self) -> SessionReader {
        SessionReader::new(
            self.sessions.clone(),
            self.storage.clone(),
            self.database_path.clone(),
        )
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

    pub fn handoff_intake_is_fenced(&self, session_id: &str) -> bool {
        self.control.handoff_intake_is_fenced(session_id)
    }

    pub fn has_license_feature(&self, feature: &str) -> bool {
        self.license.has_license_feature(feature)
    }
}
