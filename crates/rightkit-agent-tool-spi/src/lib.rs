//! The `Tool` trait, `ToolContext` and the state the coding tools share (workspace file service, sandbox, process records).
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

pub mod tool_trait;
pub mod context;
#[cfg(feature = "host")]
pub mod sandbox;
pub mod effect_receipt_store;
pub mod deferred_resolution;
pub mod async_inbox;
pub mod lock_recover;
pub mod host_names;
#[cfg(feature = "host")]
pub mod no_window;
pub mod observed_version;
pub mod durable_write;
pub mod tool_options;
pub mod output_compaction;
#[cfg(feature = "host")]
pub mod process_resource_authority;
pub mod http_client;
pub mod cloud_endpoint;
pub mod file_service;
pub mod visible_subagent_window;
#[cfg(feature = "host")]
pub mod shell_options;
pub mod path_access;
#[cfg(feature = "host")]
pub mod shell_model;
pub mod task_model;
pub mod cloud_config;
pub mod browser_store;
pub mod capability;
pub mod lsp_notify;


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
pub use tool_trait::{Tool, ToolResult, WorkspaceMutation, WorkspaceMutationKind};
#[cfg(feature = "host")]
pub use rightkit_sandbox::execution::ExecutionBackendRegistry;
