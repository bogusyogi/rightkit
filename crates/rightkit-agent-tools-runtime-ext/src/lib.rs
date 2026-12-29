//! The coding tools for MCP, LSP, notebooks, media, tasks, sub-agents and the other runtime extensions.
//!
//! Part of `rightkit-agent-coding-tools`, which re-exports everything here; use that crate.

// Once-per-process host options (see `shell/host_options.rs` and `tool_options.rs`): a bool that is
// `false` until the host sets it, set at most once, the first call winning.
macro_rules! host_option {
    ($(#[$doc:meta])* $once:ident, $setter:ident, $getter:ident) => {
        static $once: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

        $(#[$doc])*
        pub fn $setter(enabled: bool) -> bool {
            $once.set(enabled).is_ok()
        }

        /// Whether the option of the same name is on (see its setter).
        pub fn $getter() -> bool {
            $once.get().copied().unwrap_or(false)
        }
    };
}

pub mod advisor_tool;
pub mod artifact_crud;
pub mod ask_user;
pub mod attach_verdict;
pub mod brief_tool;
pub mod computer_use;
pub mod config_tool;
pub mod exit_plan_mode;
pub mod finalize_artifact;
pub mod handoff;
pub mod image_generate;
#[cfg(feature = "host")]
pub mod lsp_tool;
pub mod mcp_tools;
#[cfg(feature = "host")]
pub mod media_tools;
pub mod notebook_tool;
#[cfg(feature = "host")]
pub mod plugin_tool;
#[cfg(feature = "host")]
pub mod repl_tool;
pub mod research_report;
#[cfg(feature = "host")]
pub mod schedule_cron_tool;
pub mod send_message;
pub mod sequential_thinking;
pub mod skill_tool;
pub mod sleep_tool;
pub mod spawn_subagent;
pub mod synthetic_output_tool;
pub mod task_tools;
pub mod team_tools;
pub mod time;
pub mod todo_write;
pub mod tool_search;
pub mod tool_statement;
pub mod wasm_compute;

pub(crate) use rightkit_agent_tool_spi::{tool_trait, context, effect_receipt_store, deferred_resolution, async_inbox, lock_recover, host_names, observed_version, durable_write, tool_options, output_compaction, http_client, cloud_endpoint, file_service, visible_subagent_window, path_access, task_model, cloud_config, browser_store, capability, lsp_notify};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tool_spi::{sandbox, no_window, process_resource_authority, shell_options, shell_model};
pub(crate) use rightkit_agent_tools_fs_exec::{read_file, edit_file, edit_helpers, apply_patch, write_file, multi_edit, undo_edit, exec, repository_root};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_fs_exec::{shell, background_shell, process_launch, managed_pty, check_runner, rich_parser_worker};
pub(crate) use rightkit_agent_tools_vcs::{git_clone, git_diff, git_fetch, git_history_ops, git_lfs, git_lfs_batch_client, git_merge, git_read, git_write, github, workspace_checkpoint, search, list_files, view_image, file_version_guard};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_vcs::{worktree_pool, worktree_tools};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_web_cloud::{browser, browser_consent};
pub(crate) use rightkit_agent_tools_web_cloud::{browser_fetch, context7, cloudflare, flyio, cloud_workspace, dev_tunnel_proxy, tunnel, web_search, tinyfish, recursive_fetch_tool};

pub use spawn_subagent::{
    role_tool_profile, set_role_tool_profiles, set_spawn_subagent_returns_child_id,
    spawn_subagent_returns_child_id, RoleToolProfile,
};
pub(crate) use context::{ToolContext};
pub(crate) use tool_trait::{Tool, ToolResult};
