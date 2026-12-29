//! The coding tools for git, GitHub, worktrees, workspace checkpoints and workspace search.
//!
//! Part of `rightkit-agent-coding-tools`, which re-exports everything here; use that crate.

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
#[cfg(feature = "host")]
pub mod worktree_pool;
#[cfg(feature = "host")]
pub mod worktree_tools;
pub mod workspace_checkpoint;
pub mod search;
pub mod list_files;
pub mod view_image;
pub mod file_version_guard;

pub(crate) use rightkit_agent_tool_spi::{tool_trait, context, effect_receipt_store, deferred_resolution, async_inbox, lock_recover, host_names, observed_version, durable_write, tool_options, output_compaction, http_client, cloud_endpoint, file_service, visible_subagent_window, path_access, task_model, cloud_config, browser_store, capability, lsp_notify};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tool_spi::{sandbox, no_window, process_resource_authority, shell_options, shell_model};
pub(crate) use rightkit_agent_tools_fs_exec::{read_file, edit_file, edit_helpers, apply_patch, write_file, multi_edit, undo_edit, exec, repository_root};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_fs_exec::{shell, background_shell, process_launch, managed_pty, check_runner, rich_parser_worker};

