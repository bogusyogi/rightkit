//! Keep runtime middleware synchronized with the discovered plugins.

use crate::api::DaemonState;

pub fn sync_runtime_middleware_from_plugins(state: &DaemonState) -> usize {
    sync_plugin_middleware(&state.plugin_dir, &state.runtime_middleware)
}

pub use rightkit_agent_server_session::plugin_middleware::sync_plugin_middleware;
