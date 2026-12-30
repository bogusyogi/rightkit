//! The coding tools for the browser, web fetch and search, cloud providers and tunnels.
//!
//! Part of `rightkit-agent-coding-tools`, which re-exports everything here; use that crate.
// Waived crate-wide by the crate this one was split from.
#![allow(clippy::result_large_err)]

#[cfg(feature = "host")]
pub mod browser;
#[cfg(feature = "host")]
pub mod browser_consent;
pub mod browser_fetch;
pub mod cloud_workspace;
pub mod cloudflare;
pub mod context7;
pub mod dev_tunnel_proxy;
pub mod flyio;
pub mod recursive_fetch_tool;
pub mod tinyfish;
pub mod tunnel;
pub mod web_search;

#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tool_spi::process_resource_authority;
pub(crate) use rightkit_agent_tool_spi::{
    browser_store, cloud_config, cloud_endpoint, context, host_names, http_client,
    output_compaction, tool_options, tool_trait,
};
pub(crate) use rightkit_agent_tools_fs_exec::read_file;
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_fs_exec::shell;

pub use cloudflare::CloudflareConfig;
pub use web_search::WebSearchConfig;
