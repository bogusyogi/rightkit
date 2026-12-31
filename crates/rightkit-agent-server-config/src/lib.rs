//! Agent server model selection, provider authentication and governed process launch.

mod auth;
mod availability;
mod launch;
mod redaction;
mod routing;

pub use auth::*;
pub use availability::*;
pub use launch::*;
pub use redaction::*;
use rightkit_agent_server_context::membrane_binding;
use rightkit_agent_server_contract::{host_options, model_policy, store_write};
use rightkit_agent_server_host::{host_identity, open_url};
use rightkit_agent_server_log::observation;
pub use routing::*;
pub mod background_provider;
pub mod inference_runtime;
pub mod provider_auth;
pub mod provider_client;
pub mod skill_loop;
