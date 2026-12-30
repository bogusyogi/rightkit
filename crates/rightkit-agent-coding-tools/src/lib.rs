//! `host_tools` — every capability the agent can invoke.
#![allow(
    clippy::await_holding_lock,
    clippy::derivable_impls,
    clippy::identity_op,
    clippy::inherent_to_string,
    clippy::manual_range_contains,
    clippy::map_identity,
    clippy::needless_borrow,
    clippy::needless_borrows_for_generic_args,
    clippy::needless_range_loop,
    clippy::nonminimal_bool,
    clippy::ptr_arg,
    clippy::to_string_in_format_args,
    clippy::too_many_arguments,
    clippy::unnecessary_cast,
    clippy::unnecessary_to_owned,
    clippy::bool_assert_comparison,
    clippy::result_large_err,
    clippy::type_complexity
)]
// Without `host` the host-only tools are not registered, so the readers and helpers only they call
// are compiled but unused (the mobile runtime builds this way).
#![cfg_attr(not(feature = "host"), allow(dead_code, unused_imports))]
//!
//! All tools implement [`tool_trait::Tool`] and are registered in [`registry::ToolRegistry`].

#[cfg(feature = "host")]
pub mod background_shell;
#[cfg(feature = "code-mode")]
pub mod code_mode;
#[cfg(test)]
mod cross_crate_tests;
pub mod registry;
#[cfg(feature = "host")]
pub mod repl_tool;
#[cfg(feature = "host")]
pub mod shell;

pub use rightkit_agent_tool_spi::harness_options;
pub(crate) use rightkit_agent_tool_spi::host_names;
pub use rightkit_agent_tools_fs::{syntax, test_change_flag};

/// File operations and the tool that applies them.
pub mod file_service {
    pub use rightkit_agent_tool_spi::file_service::*;
    pub use rightkit_agent_tools_fs::file_lifecycle::FileLifecycleTool;
}
pub use rightkit_agent_tools_vcs::symbol_index;
pub mod session_memory;
pub use rightkit_agent_tool_spi::{
    async_inbox, browser_store, capability, cloud_config, cloud_endpoint, context,
    deferred_resolution, effect_receipt_store, lock_recover, observed_version, output_compaction,
    path_access, task_model, tool_options, tool_trait, visible_subagent_window,
};
#[cfg(feature = "host")]
pub use rightkit_agent_tool_spi::{
    no_window, process_resource_authority, sandbox, shell_model, shell_options,
};
pub use rightkit_agent_tools_fs_exec::{
    apply_patch, edit_file, edit_helpers, exec, multi_edit, read_file, repository_root, undo_edit,
    write_file,
};
#[cfg(feature = "host")]
pub use rightkit_agent_tools_fs_exec::{
    check_runner, edited_format, managed_pty, process_launch, rich_parser_worker,
};
pub use rightkit_agent_tools_runtime_ext::{
    advisor_tool, artifact_crud, ask_user, attach_verdict, brief_tool, computer_use, config_tool,
    exit_plan_mode, finalize_artifact, handoff, image_generate, mcp_tools, notebook_tool,
    research_report, send_message, sequential_thinking, skill_tool, sleep_tool, spawn_subagent,
    synthetic_output_tool, task_tools, team_tools, time, todo_write, tool_search, tool_statement,
    wasm_compute,
};
#[cfg(feature = "host")]
pub use rightkit_agent_tools_runtime_ext::{
    lsp_tool, media_tools, plugin_tool, schedule_cron_tool,
};
pub use rightkit_agent_tools_vcs::{
    file_version_guard, git_clone, git_diff, git_fetch, git_history_ops, git_lfs,
    git_lfs_batch_client, git_merge, git_read, git_write, github, list_files, search, view_image,
    workspace_checkpoint,
};
#[cfg(feature = "host")]
pub use rightkit_agent_tools_vcs::{worktree_pool, worktree_tools};
#[cfg(feature = "host")]
pub use rightkit_agent_tools_web_cloud::{browser, browser_consent};
pub use rightkit_agent_tools_web_cloud::{
    browser_fetch, cloud_workspace, cloudflare, context7, dev_tunnel_proxy, flyio,
    recursive_fetch_tool, tinyfish, tunnel, web_search,
};

pub use cloudflare::CloudflareConfig;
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
pub use registry::{
    default_tool_capabilities, default_tool_render_classes, render_tool_capabilities_markdown,
    tool_render_class, CapabilityDescriptor, MobileToolCapabilities, ModelToolInterface,
    ToolCapability, ToolRegistry, ToolRenderClass,
};
#[cfg(feature = "host")]
pub use rightkit_sandbox::execution::ExecutionBackendRegistry;
pub use spawn_subagent::{
    role_tool_profile, set_role_tool_profiles, set_spawn_subagent_returns_child_id,
    spawn_subagent_returns_child_id, RoleToolProfile,
};
pub use tool_trait::{Tool, ToolResult, WorkspaceMutation, WorkspaceMutationKind};
pub use web_search::WebSearchConfig;
