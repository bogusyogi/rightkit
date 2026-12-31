//! Local CLI settings, persistent model selection and provider setup.

use rightkit_agent_server_cli::cli::{cli_provider_ids, ConfigCommand};
use rightkit_agent_server_config::*;
use rightkit_agent_server_contract::host_options;
use rightkit_agent_server_extensions::api_provider_auth;
use rightkit_agent_server_host::{cli_log, host_identity};
use rightkit_agent_server_provider::provider_client;

mod config_cmd;
mod model_switch;
pub mod onboarding;
mod profile;
pub mod provider_setup;

pub use config_cmd::*;
pub use model_switch::*;
pub use profile::*;

// The runtime `/model` and `/providers` surfaces consume this list. It is the
// catalog-backed subset of the `/providers` screen (OpenAI, OpenCode Go,
// Command Code, OpenRouter); minimax/opencode/custom are hidden here and in
// the screen without deleting their code or stored keys. Vendor CLIs
// (Claude Code, Antigravity) are layered on by `provider_setup`.
pub fn runtime_route_picker() -> Vec<onboarding::RouteChoice> {
    provider_setup::screen_route_choices()
}
