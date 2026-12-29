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

pub mod read_file;
pub mod edit_file;
pub mod edit_helpers;
pub mod apply_patch;
pub mod write_file;
pub mod multi_edit;
pub mod undo_edit;
#[cfg(feature = "host")]
pub mod shell;
#[cfg(feature = "host")]
pub mod background_shell;
#[cfg(feature = "host")]
pub mod process_launch;
#[cfg(feature = "host")]
pub mod managed_pty;
pub mod exec;
#[cfg(feature = "host")]
pub mod check_runner;
pub mod repository_root;
#[cfg(feature = "host")]
pub mod rich_parser_worker;

pub(crate) use rightkit_agent_tool_spi::{tool_trait, context, effect_receipt_store, deferred_resolution, async_inbox, lock_recover, host_names, observed_version, durable_write, tool_options, output_compaction, http_client, cloud_endpoint, file_service, visible_subagent_window, path_access, task_model, cloud_config, browser_store, capability, lsp_notify};
#[cfg(feature = "host")]
pub(crate) use rightkit_agent_tool_spi::{sandbox, no_window, process_resource_authority, shell_options, shell_model};

