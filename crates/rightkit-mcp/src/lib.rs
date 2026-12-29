//! Shared MCP client and server host for Right Suite apps. See API.md.
//!
//! This crate is the facade: the client, server host and trust gate live in `rightkit-mcp-core`,
//! and the agent client layer (feature `agent_mcp`) lives in `rightkit-agent-mcp`.

#[cfg(feature = "agent_mcp")]
pub use rightkit_agent_mcp as agent_mcp;
pub use rightkit_mcp_core::*;
