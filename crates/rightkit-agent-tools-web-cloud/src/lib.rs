//! The coding tools for the browser, web fetch and search, cloud providers and tunnels.
//!
//! Part of `rightkit-agent-coding-tools`, which re-exports everything here; use that crate.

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

pub(crate) use rightkit_agent_tool_spi::{
    async_inbox, browser_store, capability, cloud_config, cloud_endpoint, context,
    deferred_resolution, durable_write, effect_receipt_store, file_service, host_names,
    http_client, lock_recover, lsp_notify, observed_version, output_compaction, path_access,
    task_model, tool_options, tool_trait, visible_subagent_window,
};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tool_spi::{
    no_window, process_resource_authority, sandbox, shell_model, shell_options,
};
pub(crate) use rightkit_agent_tools_fs_exec::{
    apply_patch, edit_file, edit_helpers, exec, multi_edit, read_file, repository_root, undo_edit,
    write_file,
};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_fs_exec::{
    background_shell, check_runner, managed_pty, process_launch, rich_parser_worker, shell,
};
pub(crate) use rightkit_agent_tools_vcs::{
    file_version_guard, git_clone, git_diff, git_fetch, git_history_ops, git_lfs,
    git_lfs_batch_client, git_merge, git_read, git_write, github, list_files, search, view_image,
    workspace_checkpoint,
};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_vcs::{worktree_pool, worktree_tools};

pub use cloudflare::CloudflareConfig;
pub use web_search::WebSearchConfig;
