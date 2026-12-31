//! What the access routes and the client supervisor hold in place of the whole daemon state.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rightkit_agent_server_contract::api_stores::{
    PermissionDenialRow, PersistentPermissionRuleStore, WorkspaceTrustRecord, WorkspaceTrustStore,
};
use rightkit_agent_server_contract::skills_ctx::WorkspaceTrustRecords;
use rightkit_agent_server_host::license_handle::License;
use rightkit_agent_server_state::api::LiveSession;
use rightkit_agent_server_state::session_control::SessionControl;

type Sessions = Arc<Mutex<std::collections::HashMap<String, Arc<LiveSession>>>>;

#[derive(Clone)]
pub struct AccessCtx {
    pub sessions: Sessions,
    pub presence: Arc<rightkit_daemon::loopback::Presence>,
    pub permission_rule_store: Arc<Mutex<PersistentPermissionRuleStore>>,
    pub permission_rule_store_path: PathBuf,
    pub permission_denials: Arc<Mutex<Vec<PermissionDenialRow>>>,
    pub permission_denial_store_path: PathBuf,
    pub workspace_trust_store: Arc<Mutex<WorkspaceTrustStore>>,
    pub workspace_trust_store_path: PathBuf,
    pub license: License,
    pub control: SessionControl,
}

impl AccessCtx {
    pub fn get_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.control.get_session(id)
    }

    pub async fn resume_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.control.resume_session(id).await
    }

    pub fn session_workspace_trust(
        &self,
        workspace_root: &str,
    ) -> rightkit_agent_policy::WorkspaceTrust {
        self.control.session_workspace_trust(workspace_root)
    }

    pub fn linked_isolation_refusal(
        &self,
        live: &LiveSession,
        mode: rightkit_agent_policy::PermissionMode,
        trust: rightkit_agent_policy::WorkspaceTrust,
    ) -> Option<String> {
        self.control.linked_isolation_refusal(live, mode, trust)
    }

    pub fn workspace_trust_record(&self, workspace_root: &str) -> Option<WorkspaceTrustRecord> {
        WorkspaceTrustRecords::new(
            self.workspace_trust_store.clone(),
            self.workspace_trust_store_path.clone(),
        )
        .record(workspace_root)
    }

    pub fn has_license_feature(&self, feature: &str) -> bool {
        self.license.has_license_feature(feature)
    }
}
