//! The stdio MCP server, built on `rightkit-mcp`'s `ServerHost`.
//!
//! The host is configured to be strict: frames are validated, batches are refused, one frame is
//! bounded, and an admission hook lets through only the pinned tool names. The tools themselves are
//! [`VaultToolProvider`]'s.

use std::sync::Arc;

use crate::engine::EngineLink;
use crate::error::VaultMcpError;
use crate::provider::VaultToolProvider;
use crate::schema::TOOL_NAMES;
use crate::types::SessionDeclaration;
use rightkit_mcp::{
    Admission, AdmissionHook, AdmissionRequest, BatchPolicy, RequestValidation, ServerHost,
    ServerOptions, ToolDescriptor,
};

/// One request frame, at most. Tool arguments are small; a frame this large is not a tool call.
pub const MAX_FRAME_BYTES: usize = 256 * 1024;

const INSTRUCTIONS: &str = "This vault lets you use a credential. It never lets you read one. \
Ask for access with auth_request, poll it with auth_status, then run a typed action with \
service_call. No tool returns a password, token, key or cookie, and there is no tool that \
searches the vault, sends arbitrary HTTP, runs a process or approves a request. The owner \
approves on a trusted device. A denial is final for that request: do not retry it. If \
auth_request answers confirmed_per_call, there is nothing to approve ahead: call service_call, \
and the owner confirms that exact request. An unknown_outcome may already have reached the \
service: do not repeat the call. A halted answer means the owner stopped agent access: stop.";

/// What the server needs: the app's MCP server name, the engine link and the principal this session declares.
pub struct AgentServerConfig {
    server_name: String,
    engine: Arc<dyn EngineLink>,
    declaration: SessionDeclaration,
}

impl AgentServerConfig {
    pub fn new(
        server_name: impl Into<String>,
        engine: Arc<dyn EngineLink>,
        declaration: SessionDeclaration,
    ) -> Self {
        AgentServerConfig {
            server_name: server_name.into(),
            engine,
            declaration,
        }
    }
}

/// Lets through the pinned tools and nothing else, whatever the provider would do with a name.
struct PinnedTools;

impl AdmissionHook for PinnedTools {
    fn admit(&self, request: &AdmissionRequest) -> Admission {
        if TOOL_NAMES.contains(&request.tool) {
            Admission::Allow
        } else {
            Admission::Deny("not a tool of this server".to_string())
        }
    }

    fn expose(&self, tool: &ToolDescriptor) -> bool {
        TOOL_NAMES.contains(&tool.name.as_str())
    }
}

/// The configured host, ready to serve. [`serve_stdio`] is the usual way to run it; a host that
/// wants to drive frames itself (an offline proof) serves it over any reader and writer.
pub fn build_host(config: AgentServerConfig) -> Result<ServerHost, VaultMcpError> {
    let provider = VaultToolProvider::new(config.engine, config.declaration)?;
    let options = ServerOptions {
        batch_policy: BatchPolicy::Reject,
        ..ServerOptions::default()
    };
    Ok(ServerHost::new(
        &config.server_name,
        env!("CARGO_PKG_VERSION"),
        Arc::new(provider),
    )
    .with_admission(Arc::new(PinnedTools))
    .with_request_validation(RequestValidation::Strict)
    .with_options(options)
    .with_max_stdio_frame_bytes(MAX_FRAME_BYTES)
    .with_instructions(INSTRUCTIONS))
}

/// Serve MCP over the process's stdin and stdout until the client closes stdin.
pub fn serve_stdio(config: AgentServerConfig) -> Result<(), VaultMcpError> {
    build_host(config)?
        .serve_stdio()
        .map_err(|_| VaultMcpError::Serve)
}
