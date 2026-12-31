//! Headless run contract and terminal output shared by inline and daemon hosts.

use cli::{InputFormat, OutputFormat};
use rightkit_agent_engine_protocol::TrustEnvelope;
use rightkit_agent_server_cli::cli;
use rightkit_agent_server_host::{harness_options, host_identity};
use rightkit_agent_server_tools::profiles;
use rightkit_bot_messaging::daemon::event_seq;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};

pub mod cli_gate;
mod run_types;
pub use run_types::*;
mod input;
pub use input::*;
mod output_schema;
pub use output_schema::*;
mod exit_code;
pub use exit_code::*;
mod output;
pub use output::*;
