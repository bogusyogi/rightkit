//! The coding tools for reading, editing and patching files and for running processes (shell, background shells, PTY).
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

pub mod apply_patch;
#[cfg(feature = "host")]
pub mod background_shell;
#[cfg(feature = "host")]
pub mod check_runner;
pub mod edit_file;
pub mod edit_helpers;
pub mod exec;
#[cfg(feature = "host")]
pub mod managed_pty;
pub mod multi_edit;
#[cfg(feature = "host")]
pub mod process_launch;
pub mod read_file;
pub mod repository_root;
#[cfg(feature = "host")]
pub mod rich_parser_worker;
#[cfg(feature = "host")]
pub mod shell;
pub mod undo_edit;
pub mod write_file;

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
