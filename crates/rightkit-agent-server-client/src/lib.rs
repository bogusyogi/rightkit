//! HTTP and replay clients for agent daemon sessions and management commands.

use futures_util::{Stream, StreamExt};
use rightkit_agent_server_cli::cli::{LearningCommand, SessionCommand};
use rightkit_agent_server_host::{host_identity, open_url};
use rightkit_agent_server_run::{
    cli_gate, daemon_error_exit, final_assistant_content, host_unreachable_exit,
    is_auditor_transcript_artifact, no_daemon_message, output_schema_value, RunArgs,
};
use rightkit_agent_server_supervision::{cli_presence, daemon};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::pin::Pin;
#[cfg(test)]
use std::sync::Arc;

mod actions;
pub use actions::*;
mod exports;
pub use exports::*;
mod sessions;
pub use sessions::*;
mod streams;
pub use streams::*;
mod session_client;
pub use session_client::*;
mod learning_commands;
pub use learning_commands::*;

pub fn default_cli_workspace() -> String {
    std::env::current_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
        .display()
        .to_string()
}

pub fn print_json_value(value: serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(&value).unwrap_or_default()
    );
}

/// What the person reads when a side question was refused with `status`.
pub fn side_question_refusal(status: u16) -> String {
    match status {
        404 => "the chat is not open here yet; send a message first".to_string(),
        409 => "a turn is running; ask when it finishes".to_string(),
        408 => "the model did not answer in time".to_string(),
        422 => "the model gave no answer".to_string(),
        400 => "the question is empty or too long".to_string(),
        other => format!("HTTP {other}"),
    }
}
