//! Session preparation, skill discovery, execution defaults and system prompts.

use rightkit_agent_server_contract::{host_options, store_write};
use rightkit_agent_server_host::{harness_options, host_identity};
use rightkit_agent_server_provider::provider_client;
use rightkit_agent_server_tools::session_tool_catalog;

pub mod accounts;
pub mod defaults;
pub mod execution;
pub mod plugin_middleware;
pub mod prompt;
pub mod session_config;
pub mod skills;
