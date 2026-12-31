//! What the extension routes hold in place of the whole daemon state.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rightkit_agent_daemon::DaemonSettingsStore;
use rightkit_agent_orchestration::coding::AgentRegistry;
use rightkit_agent_server_host::license_handle::License;
use rightkit_agent_server_provider::inference_runtime::InferenceScheduler;
use rightkit_agent_server_session::invocations::ToolInvocationCancellation;
use rightkit_agent_server_state::api::{LiveSession, SharedStorage};
use rightkit_agent_server_state::session_control::SessionControl;
use rightkit_agent_server_supervision::daemon::external_observations::ExternalObservationLoop;

type Sessions = Arc<Mutex<HashMap<String, Arc<LiveSession>>>>;

#[derive(Clone)]
pub struct ExtensionsCtx {
    pub storage: Option<SharedStorage>,
    pub sessions: Sessions,
    pub settings: Arc<Mutex<DaemonSettingsStore>>,
    pub plugin_dir: PathBuf,
    pub plugin_marketplace_path: PathBuf,
    pub mcp_user_config_path: PathBuf,
    pub execution_backends: Arc<Mutex<rightkit_sandbox::execution::ExecutionBackendRegistry>>,
    pub session_plugin_activations: Arc<Mutex<rightkit_agent_plugins::SessionPluginActivations>>,
    pub provider_extensions: Arc<Mutex<rightkit_llm::agent_providers::ExtensionProviderRegistry>>,
    pub mcp_pool: Arc<rightkit_mcp::agent_mcp::McpTransportPool>,
    pub tool_invocation_cancellations: Arc<Mutex<Vec<ToolInvocationCancellation>>>,
    pub external_observations: Arc<Mutex<ExternalObservationLoop>>,
    pub inference_scheduler: InferenceScheduler,
    pub agent_registry: Arc<AgentRegistry>,
    pub runtime_middleware:
        Arc<Mutex<rightkit_agent_engine_runtime_middleware::RuntimeMiddlewareRegistry>>,
    pub license: License,
    pub control: SessionControl,
}

impl ExtensionsCtx {
    pub fn get_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.control.get_session(id)
    }

    pub fn list_sessions(&self) -> Vec<Arc<LiveSession>> {
        self.control.list_sessions()
    }

    pub fn has_license_feature(&self, feature: &str) -> bool {
        self.license.has_license_feature(feature)
    }
}
