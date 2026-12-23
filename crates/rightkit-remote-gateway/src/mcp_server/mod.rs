//! The gateway as an MCP server on stdio, for ChatGPT through OpenAI's Secure MCP Tunnel. It
//! opens no network port. Every call runs through [`execute`](crate::execute) with
//! [`Origin::Gateway`](crate::Origin), so it holds no policy of its own. stdout carries protocol
//! frames and nothing else; a log line goes to stderr and holds no path, search, message or
//! content. It offers only the tools of [`tools::TABLE`] that the manifest names for the gateway.

pub mod args;
mod provider;
pub mod tools;

use rightkit_agent_tools::ToolSpec;
use rightkit_mcp::{BatchPolicy, RequestValidation, ServerHost, ServerOptions};
use std::process::ExitCode;
use std::sync::Arc;

const MAX_REQUEST_BYTES: usize = 1024 * 1024;

const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// What a host says about its gateway program.
#[derive(Clone, Copy)]
pub struct Server {
    /// The program's name: the MCP server name, the log prefix and the approval label.
    pub name: &'static str,
    pub version: &'static str,
    /// The app's name as the owner knows it.
    pub app_name: &'static str,
    /// The app's command-line program.
    pub cli_name: &'static str,
    /// The MCP `instructions` text.
    pub instructions: &'static str,
    /// The host's own utility tools; only those its exposure table offers the gateway are listed.
    pub utility_tools: fn() -> Vec<ToolSpec>,
}

/// Serves until stdin closes (exit 0) or serving fails (exit 1, after one line on stderr). The
/// host installs its configuration before calling this.
pub fn serve(server: Server) -> ExitCode {
    let name = server.name;
    std::panic::set_hook(Box::new(move |info| match info.location() {
        Some(at) => eprintln!(
            "{name}: internal error at {}:{}",
            at.file(),
            at.line()
        ),
        None => eprintln!("{name}: internal error"),
    }));
    let version = server.version;
    let host = ServerHost::new(name, version, Arc::new(provider::Gateway { server }))
        .with_options(ServerOptions {
            batch_policy: BatchPolicy::Reject,
            ..ServerOptions::default()
        })
        .with_request_validation(RequestValidation::Strict)
        .with_batch_policy_for_version("2025-06-18", BatchPolicy::Reject)
        .with_batch_policy_for_version("2025-03-26", BatchPolicy::Reject)
        .with_protocol_versions(
            PROTOCOL_VERSIONS
                .iter()
                .map(|version| version.to_string())
                .collect(),
        )
        .with_max_stdio_frame_bytes(MAX_REQUEST_BYTES)
        .with_instructions(server.instructions);
    eprintln!("{name} {version}: serving MCP on stdio");
    crate::approvals::set_engine_label(name);
    crate::gptchat::register_presence();
    let outcome = host.serve_stdio_io();
    crate::gptchat::forget_presence();
    match outcome {
        Ok(()) => {
            eprintln!("{name}: input closed, stopping");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{name}: stopped: {}", error.kind());
            ExitCode::from(1)
        }
    }
}
