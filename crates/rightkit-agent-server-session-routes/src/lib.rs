//! Session lifecycle, messages, approvals and driver routes.

use rightkit_agent_server_access::{api_clients, api_permissions, auth, guest_shares};
use rightkit_agent_server_automation::api_toolsets;
use rightkit_agent_server_collaboration::{api_browser_workspace, api_session_handoff};
use rightkit_agent_server_contract::{host_options, store_write};
use rightkit_agent_server_driver::driver_host_runtime;
use rightkit_agent_server_extensions::{api_accounts, api_execution};
use rightkit_agent_server_host::{host_identity, refused, startup};
use rightkit_agent_server_log::{native_transcript_exporter, user_rules};
use rightkit_agent_server_projects::{api_cloud_forge, api_run_changes, api_specs};
use rightkit_agent_server_provider::inference_runtime;
use rightkit_agent_server_session::{plan_exit, rehydrate, resume_refusal};
#[cfg(test)]
use rightkit_agent_server_state::scratch_state;
use rightkit_agent_server_state::{daemon_state, session_release};
use rightkit_agent_server_stores::api_stores;
use rightkit_agent_server_tools::approval_binding;

pub mod api_cloud_workspaces;
pub mod api_drivers;
pub mod api_sessions;

#[path = "session_api.rs"]
pub mod api;

/// Rust sources for the server's route coverage check. Enabled by its tests only.
#[cfg(feature = "route-sources")]
#[doc(hidden)]
pub const ROUTE_SOURCE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
