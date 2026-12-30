//! The coding tools for MCP, LSP, notebooks, media, tasks, sub-agents and the other runtime extensions.
//!
//! Part of `rightkit-agent-coding-tools`, which re-exports everything here; use that crate.
// Waived crate-wide by the crate this one was split from.
#![allow(clippy::result_large_err)]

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
#[cfg(feature = "host")]
mod command_leftovers;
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
mod output_diagnostics;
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

pub(crate) use rightkit_agent_tool_spi::{
    capability, cloud_endpoint, context, durable_write, file_service, host_names, lock_recover,
    lsp_notify, observed_version, output_compaction, task_model, tool_options, tool_trait,
    visible_subagent_window,
};
#[cfg(all(test, unix))]
pub(crate) use rightkit_agent_tools_fs_exec::process_launch;
pub(crate) use rightkit_agent_tools_fs_exec::{apply_patch, read_file, repository_root};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tools_fs_exec::{background_shell, shell};
pub(crate) use rightkit_agent_tools_vcs::file_version_guard;
pub(crate) use rightkit_agent_tools_web_cloud::browser_fetch;

pub(crate) use context::ToolContext;
pub use spawn_subagent::{
    role_tool_profile, set_role_tool_profiles, set_spawn_subagent_returns_child_id,
    spawn_subagent_returns_child_id, RoleToolProfile,
};
pub(crate) use tool_trait::{Tool, ToolResult};
