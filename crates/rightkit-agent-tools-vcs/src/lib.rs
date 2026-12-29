//! The coding tools for git, GitHub, worktrees, workspace checkpoints and workspace search.
//!
//! Part of `rightkit-agent-coding-tools`, which re-exports everything here; use that crate.

pub mod file_version_guard;
pub mod git_clone;
pub mod git_diff;
pub mod git_fetch;
pub mod git_history_ops;
pub mod git_lfs;
pub mod git_lfs_batch_client;
pub mod git_merge;
pub mod git_read;
pub mod git_write;
pub mod github;
pub mod list_files;
pub mod search;
pub mod view_image;
pub mod workspace_checkpoint;
#[cfg(feature = "host")]
pub mod worktree_pool;
#[cfg(feature = "host")]
pub mod worktree_tools;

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
