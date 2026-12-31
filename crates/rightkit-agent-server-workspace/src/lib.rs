//! Run-scoped change inventory, sandboxed workspace operations, Git and completion checks.

use rightkit_agent_server_contract::api_stores;

pub mod changes;
pub mod completion_tests;
pub mod file_policy;
pub mod git_workspace;
pub mod hooks;
pub mod managed;
pub mod watch;
