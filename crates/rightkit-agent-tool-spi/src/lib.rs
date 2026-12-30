//! The `Tool` trait, `ToolContext` and the state the coding tools share (workspace file service, sandbox, process records).
//!
//! Part of `rightkit-agent-coding-tools`, which re-exports everything here; use that crate.
// Waived crate-wide by the crate this one was split from; its error types are part of the public API.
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

pub mod async_inbox;
pub mod browser_store;
pub mod capability;
pub mod cloud_config;
pub mod cloud_endpoint;
pub mod context;
pub mod deferred_resolution;
pub mod durable_write;
pub mod effect_receipt_store;
pub mod file_service;
pub mod harness_options;
pub mod host_names;
pub mod http_client;
pub mod lock_recover;
pub mod lsp_notify;
#[cfg(feature = "host")]
pub mod no_window;
pub mod observed_version;
pub mod output_compaction;
pub mod path_access;
#[doc(hidden)]
pub use rightkit_agent_syntax as syntax;
#[cfg(feature = "host")]
pub mod process_resource_authority;
#[cfg(feature = "host")]
pub mod sandbox;
#[cfg(feature = "host")]
pub mod shell_model;
#[cfg(feature = "host")]
pub mod shell_options;
pub mod task_model;
pub mod test_change_flag;
pub mod tool_options;
pub mod tool_trait;
pub mod visible_subagent_window;

pub use context::{
    AdvisorBackend, CredentialPrompt, CredentialRequester, ExecutionResourceLimits,
    MessageDispatch, MessageDispatcher, PlanExit, SecretString, SpawnRuntimeKind,
    SubagentContinuity, SubagentSpawnOptions, SubagentSpawner, SubagentSupervisor,
    SubagentTerminalStatus, SubagentWaitOutcome, SubagentWorktreeOptions, TeamDefinition,
    TeamDirectory, ToolContext, UserQuestioner,
};
pub use file_service::{
    BatchEntryOutcome, BatchEntryReceipt, BatchMutationFailure, BatchMutationReceipt,
    BatchPathState, ExpectedPreimage, FileRevision, FileService, MutationBatchEntry,
    MutationConflict, MutationError, MutationIntent, MutationIntentKind, MutationReceipt,
    ReadReceipt, WorkspaceGenerationRevision, WorkspaceRestoreFailure, WorkspaceRestoreProvenance,
    WorkspaceRestoreReceipt,
};
pub use output_compaction::{command_aware_rules, set_command_aware_rules};
#[cfg(feature = "host")]
pub use rightkit_sandbox::execution::ExecutionBackendRegistry;
pub use tool_trait::{Tool, ToolResult, WorkspaceMutation, WorkspaceMutationKind};
