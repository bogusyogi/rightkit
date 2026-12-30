//! The coding tools for git, GitHub, worktrees, workspace checkpoints and workspace search.
//!
//! Part of `rightkit-agent-coding-tools`, which re-exports everything here; use that crate.
// Waived crate-wide by the crate this one was split from.
#![allow(clippy::result_large_err)]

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
pub mod view_image;
pub mod workspace_checkpoint;
#[cfg(feature = "host")]
pub mod worktree_pool;
#[cfg(feature = "host")]
pub mod worktree_tools;

pub(crate) use rightkit_agent_tool_spi::{
    context, effect_receipt_store, file_service, host_names, http_client, lsp_notify,
    observed_version, output_compaction, tool_options, tool_trait,
};
#[cfg(test)]
pub(crate) use rightkit_agent_tools_fs_exec::undo_edit;
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_fs_exec::{process_launch, shell};
pub(crate) use rightkit_agent_tools_fs_exec::{read_file, repository_root};
pub use rightkit_agent_tools_search::{list_files, search, symbol_index, symbol_lookup};
