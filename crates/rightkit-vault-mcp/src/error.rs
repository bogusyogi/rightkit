//! One error type. Every message is fixed text: nothing an agent sent, nothing the engine answered
//! and no secret is ever copied into an error.

use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum VaultMcpError {
    /// The tool definitions do not match the pinned set of tools.
    #[error("the tool definitions are not the expected set")]
    ToolDefinitions,
    /// The session declaration or the launch arguments are malformed.
    #[error("the session declaration is not valid")]
    Declaration,
    /// The stdio loop ended with an I/O failure.
    #[error("the MCP server stopped on an I/O failure")]
    Serve,
    /// The agent server could not be started or reached.
    #[error("the agent server is not reachable")]
    Server,
    /// The agent server refused the call before running it.
    #[error("the agent server refused the call")]
    Rejected,
    /// The agent server answered something that is not the tool contract.
    #[error("the agent server answered outside the tool contract")]
    Protocol,
}
