//! `rightkit-vault-mcp`: the vault agent surface (work order W4-04).
//!
//! An agent uses a credential and never reads it. This crate is the facade that lets an MCP-capable
//! agent, CodeRight or Prana ask for that, and nothing more:
//!
//! - [`serve_stdio`], [`build_host`]: a stdio MCP server with exactly the tools of the pack's
//!   `schemas/mcp-tools.json`: `list_services`, `auth_request`, `auth_status`, `service_call`,
//!   `cancel_request`, `receipt_get` and the grant tools `grant_request`, `grant_list`, `grant_show`,
//!   `grant_proxy`, `grant_token`, `grant_run` and `grant_fill`. No vault search, no generic HTTP, no process, no clipboard,
//!   no approval tool; the set of names is pinned and a data file cannot add one, and each definition
//!   is pinned by hash ([`ToolCatalog::load`], [`TOOL_PINS`]).
//! - [`AgentServer`]: MCP `2026-07-28` (stateless requests, `server/discover`) and, through
//!   `rightkit-mcp`, the earlier `initialize` revisions. No answer asks the user for anything: there
//!   is no elicitation and no form.
//! - [`VaultToolProvider`]: the tools. `service_call` is one engine call, `vault.agent.call`: the
//!   engine runs the connector gateway in its own process, so `policy::authorize` decides on the
//!   planned host, method and canonical path there, the credential is read and used there, and only
//!   the redacted result comes back. This crate holds no credential and has no method to ask for one.
//!   Everything an agent gets back is a [`ToolOutcome`]: redacted connector output, a receipt view or
//!   a status.
//! - [`EngineLink`], [`DaemonEngine`]: the link to the engine, the process that holds the keys, the
//!   grants, the connector gateway and the owner's approval queue. It connects only to the expected
//!   executable and can speak only [`AGENT_METHODS`], none of which approves anything or releases a
//!   credential.
//! - [`AgentClient`]: the thin SDK, the same tools called from a program over stdio.
//!
//! The session declares one principal ([`SessionDeclaration`]). It is a claim: the engine binds it
//! to the connection's OS peer and the capability token (or agent signing key) of
//! that pairing, or refuses. No tool takes a principal, so an agent cannot name
//! another, and an agent can never approve its own request. With an agent key (`--key`), every
//! request after `hello` carries that agent's signature (`rightkit_vault_agent::wire`).

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod engine;
pub mod error;
pub mod program;
pub mod provider;
pub mod schema;
pub mod sdk;
pub mod server;
pub mod types;

pub use engine::{
    DaemonEngine, EngineFailure, EngineLink, EngineOptions, AGENT_METHODS, DEFAULT_DEADLINE,
};
pub use error::VaultMcpError;
pub use program::{run_program, Program};
pub use provider::VaultToolProvider;
pub use schema::{
    definition_hash, pinned_hash, validate_args, ToolCatalog, DEFINITION_HASH_KEY, TOOL_NAMES,
    TOOL_PINS,
};
pub use sdk::{AgentClient, AuthRequest, ServiceCall};
pub use server::{
    build_host, serve_stdio, AgentServer, AgentServerConfig, MAX_FRAME_BYTES, MODERN_VERSION,
};
pub use types::{
    GrantInfo, ReceiptView, ServiceInfo, SessionDeclaration, ToolOutcome, ToolStatus, TOKEN_ENV,
};
