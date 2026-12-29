//! The integration tests, one binary.

#[path = "../support/mod.rs"]
mod support;

mod advanced_http;
mod agent_mcp_transport_hardening;
mod async_server;
mod client_features;
mod e2e;
mod example_server_token;
mod lifecycle;
mod progress_cancel_hooks;
mod raw_json;
mod server_options;
mod session_status;
mod strict_batch_version;
mod trust_fingerprint;
mod unauthorized_listing;
