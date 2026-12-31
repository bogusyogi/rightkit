//! Shared JSON stores for daemon permissions, workspace trust, teams, messages and specs.

#[cfg(feature = "state-store-env")]
use rightkit_agent_server_contract::host_options;
use rightkit_agent_server_contract::store_write;

pub mod api_stores;
pub mod skillopt_ctx;
pub mod skills_ctx;
