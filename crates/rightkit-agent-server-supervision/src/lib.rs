//! Agent daemon discovery, process ownership, lifecycle and client presence.

use rightkit_agent_server_contract::host_options;
use rightkit_agent_server_host::host_identity;

pub mod cli_presence;
pub mod daemon;
pub mod discovery;
pub mod idle_fence;
