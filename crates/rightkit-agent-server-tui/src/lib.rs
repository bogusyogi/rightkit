//! Terminal UI host of `rightkit-agent-server`, which re-exports what its callers use. Nothing
//! here depends on the server's routes or runtime: the server hands those in as a [`ServerHost`].

mod server_host;
#[doc(hidden)]
pub mod tui_host;
#[doc(hidden)]
pub mod tui_image_input;
mod tui_inspection;
mod tui_panes;
#[doc(hidden)]
pub mod tui_projects;

pub use server_host::ServerHost;
use server_host::{
    api_sessions, cli, cli_log, custom_commands, git_workspace, github_signin, host_identity,
    main_runtime, session_seen,
};

use rightkit_agent_server_contract::{tui_plugin_slots, tui_status_script};
