//! The coding tools for the browser, web fetch and search, cloud providers and tunnels.
//!
//! Part of `rightkit-agent-coding-tools`, which re-exports everything here; use that crate.

#[cfg(feature = "host")]
pub mod browser;
#[cfg(feature = "host")]
pub mod browser_consent;
pub mod browser_fetch;
pub mod context7;
pub mod cloudflare;
pub mod flyio;
pub mod cloud_workspace;
pub mod dev_tunnel_proxy;
pub mod tunnel;
pub mod web_search;
pub mod tinyfish;
pub mod recursive_fetch_tool;

pub(crate) use rightkit_agent_tool_spi::{tool_trait, context, effect_receipt_store, deferred_resolution, async_inbox, lock_recover, host_names, observed_version, durable_write, tool_options, output_compaction, http_client, cloud_endpoint, file_service, visible_subagent_window, path_access, task_model, cloud_config, browser_store, capability, lsp_notify};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tool_spi::{sandbox, no_window, process_resource_authority, shell_options, shell_model};
pub(crate) use rightkit_agent_tools_fs_exec::{read_file, edit_file, edit_helpers, apply_patch, write_file, multi_edit, undo_edit, exec, repository_root};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_fs_exec::{shell, background_shell, process_launch, managed_pty, check_runner, rich_parser_worker};
pub(crate) use rightkit_agent_tools_vcs::{git_clone, git_diff, git_fetch, git_history_ops, git_lfs, git_lfs_batch_client, git_merge, git_read, git_write, github, workspace_checkpoint, search, list_files, view_image, file_version_guard};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_vcs::{worktree_pool, worktree_tools};

pub use cloudflare::CloudflareConfig;
pub use web_search::WebSearchConfig;
