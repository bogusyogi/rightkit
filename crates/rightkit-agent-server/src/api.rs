//! The daemon HTTP API.
//!
//! Routes:
//!   GET  /health
//!   POST /diagnostics/bundle                          → create a redacted support bundle (RightKit ZIP)
//!   GET  /diagnostics/bundles/{id}                     → download it (base64 ZIP in JSON)
//!   GET  /api/contract                                → machine-readable daemon API contract
//!   GET  /sessions                                     → list sessions
//!   POST /sessions                                     → create session
//!   GET  /sessions/{id}/transcript                      → full transcript
//!   GET  /sessions/{id}/untrusted-content               → untrusted transcript content audit
//!   POST /sessions/{id}/messages                        → send message
//!   GET  /sessions/{id}/events?after=N                  → SSE event stream
//!   POST /sessions/{id}/compact                         → compact context
//!   POST /sessions/{id}/tool-approval                   → resolve pending approval
//!   GET  /tool-schemas                                 → list tool schemas
//!   POST /tool-schemas/validate                        → validate tool arguments
//!   GET  /toolsets                                     → list built-in toolset profiles
//!   GET  /sessions/{id}/tool-invocations                → list normalized tool lifecycle records
//!   GET  /tool-invocations/{id}                         → read one normalized tool lifecycle record
//!   GET  /tool-invocations/{id}/events                  → read lifecycle events for one tool call
//!   GET  /specs?workspaceRoot=X                        → list feature specs
//!   POST /specs                                        → create a feature spec
//!   GET  /specs/{id}                                    → read a feature spec with tasks
//!   PATCH /specs/{id}                                   → patch feature spec metadata
//!   POST /specs/{id}/tasks                              → add feature spec tasks
//!   GET  /specs/{id}/constitution/decisions             → list constitution decisions
//!   POST /specs/{id}/constitution/decisions             → record constitution decision
//!   POST /specs/{id}/analyze                            → run spec coverage analysis
//!   GET  /specs/{id}/trace                              → requirement/task/evidence trace
//!   GET  /sessions/{id}/spec/completion                 → bound spec completion gate
//!   GET  /execution/backends                           → list execution backends
//!   POST /execution/backends/{id}/doctor                → run backend doctor checks
//!   GET  /recipes                                      → list installed recipes
//!   POST /recipes/install                              → install a trusted/inline recipe
//!   POST /recipes/install-file                         → install a trusted local recipe file
//!   POST /recipes/install-url                          → install a GitHub/raw recipe file
//!   POST /recipes/validate                             → validate a recipe document
//!   POST /recipes/render                               → render recipe parameters
//!   POST /recipes/deeplink/parse                       → parse and validate a recipe deeplink
//!   POST /recipes/{id}/run                              → start a local recipe run
//!   POST /recipes/{id}/schedule                         → schedule a recipe run
//!   POST /recipes/{id}/deeplink                         → create a recipe deeplink
//!   GET  /recipes/{id}/runs                             → list recipe run history
//!   GET  /local-models/hardware                        → local hardware/runtime probe
//!   GET  /local-models/catalog                         → local model cookbook catalog
//!   POST /local-models/probe                           → probe OpenAI-compatible local endpoint
//!   POST /local-models/discover                        → probe candidate / usual local-server addresses
//!   POST /local-models/chat-smoke                      → smoke-test local chat completions
//!   POST /local-models/add-provider                    → persist/apply local provider route config
//!   GET  /hooks/status                                 → redacted hook readiness diagnostics
//!   POST /sessions/{id}/interrupt                       → stop a running turn
//!   POST /sessions/{id}/steer                           → inject steering message
//!   POST /sessions/{id}/goal                            → set persistent goal
//!   DELETE /sessions/{id}/goal                          → clear persistent goal
//!   POST /sessions/{id}/rewind                          → rewind to before last user msg
//!   GET  /settings/orchestration?workspaceRoot=X       → load settings
//!   PUT  /settings/orchestration                       → save settings
//!   GET  /commands                                     → list available slash commands
//!   POST /commands/execute                             → execute a slash command
//!   GET  /tasks?sessionId=X                            → task list
//!   GET  /sessions/{id}/runtime/artifacts               → artifacts
//!   GET  /sessions/{id}/runtime/taskgraph               → task graph
//!   GET  /runtime/learning                             → learning proposals
//!   GET  /runtime/benchmarks                           → benchmark reports
//!   GET  /runtime/benchmarks/proof                     → benchmark proof rollup
//!   GET  /runtime/terminal-bench/tasks                 → terminal-bench task catalog
//!   POST /runtime/terminal-bench/run                   → run a terminal-bench task
//!   POST /schedules                                    → create a workspace schedule
//!   PATCH /schedules/{id}                               → patch a workspace schedule
//!   GET  /skills                                       → managed local skill inventory
//!   GET  /skills/{slug}                                 → read a managed local skill
//!   POST /skills/install                               → install a local skill (409 when another has its name)
//!   GET  /plugins/marketplace                          → list/search plugin marketplace catalog
//!   POST /plugins/marketplace/sync                     → trusted checksum-pinned marketplace sync
//!   POST /plugins/marketplace/{id}/install              → trusted checksum-pinned marketplace install
//!   POST /runtime/skills/synthesize                    → CoEvoSkills synthesis loop
//!
//! HTTP Routing (not `#[tauri::command]`):
//! This file defines endpoints via Axum Router (`build_router()`). The Tauri frontend invokes
//! these endpoints via localhost HTTP rather than direct Rust commands. This is intentional:
//! it allows the same engine binary to serve both Tauri and CLI clients. Endpoints are
//! mounted to the HTTP server at startup in `main.rs`.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    middleware,
    response::Json,
    routing::{get, post},
    Router,
};
use rightkit_agent_engine_core::agents::website_designer_system_prompt;
use rightkit_agent_engine_core::Conduit;
use rightkit_agent_engine_protocol::{
    ContentTrust, ProtocolEvent, TranscriptMessage, TrustEnvelope,
};
use rightkit_agent_engine_runtime_middleware::{MiddlewarePhase, RuntimeSpan};
use rightkit_agent_orchestration::coding::registry::AgentRegistry;
use rightkit_agent_orchestration::coding::{
    ClassifierComplexity, ClassifierOutcome, DispatchClassifier, DispatchDecision, DispatchRouter,
    ExecutionStrategy, JudgeSource,
};
use rightkit_agent_recipes::RecipeStore;
use rightkit_agent_skills::{CommandAction, CommandResult, SlashCommand};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::api_benchmarks::benchmark_routes;
use crate::api_clients::client_routes;
use crate::api_command_mcp::command_mcp;
use crate::api_command_renderers::{
    command_benchmarks, command_caps, command_context, command_diff, command_doctor,
    command_instructions, command_plugins, command_schedules, command_skills, command_spec,
    command_status, command_tasks, command_terminal_bench,
};
use crate::api_commands::command_routes;
use crate::api_compaction_archives::compaction_archive_routes;
use crate::api_context_folds::context_fold_routes;
use crate::api_contract::api_contract_routes;
use crate::api_coordination::{coordination_routes, render_messages_command, render_teams_command};
use crate::api_execution::{
    execution_routes, resolve_execution_backend_network_profile,
    resolve_execution_backend_resource_limits,
};
use crate::api_health::health_routes;
use crate::api_local_models::local_model_routes;
use crate::api_lsp::lsp_routes;
use crate::api_mcp::{default_mcp_user_config_path, mcp_routes};
use crate::api_memory::{memory_routes, render_memory_command};
use crate::api_notifications::notification_routes;
use crate::api_permissions::{
    parse_permission_decision, permission_routes, render_permissions_command,
};
use crate::api_plugins::{
    default_plugin_dir, default_plugin_marketplace_path, plugin_manifests_with_roots, plugin_routes,
};
use crate::api_recipes::{load_recipe_store, recipe_routes};
use crate::api_remote::remote_routes;
use crate::api_runtime::runtime_routes;
use crate::api_schedules::schedule_routes;
use crate::api_session_handoff::{
    command_export, command_handoff, command_summary, session_handoff_routes,
};
use crate::api_sessions::sessions_routes;
use crate::api_settings::settings_routes;
use crate::api_side_question::side_question_routes;
use crate::api_skills::{
    default_skills_dirs, skill_runtime_context_with_behavioral, skills_routes,
};
use crate::api_specs::spec_routes;
use crate::api_stores::{
    append_message_history_row, append_permission_denial_row, default_instincts_store_path,
    default_message_store_path, default_permission_denial_store_path,
    default_permission_rule_store_path, default_team_store_path,
    default_workspace_trust_store_path, load_message_history_store, load_permission_denial_store,
    load_permission_rule_store, load_team_store, load_workspace_trust_store, MessageHistoryRow,
    PermissionDenialRow, PersistentPermissionRuleStore, WorkspaceTrustStore,
};
use crate::api_tool_invocations::tool_invocation_routes;
use crate::api_tool_schemas::tool_schema_routes;
use crate::api_toolsets::{
    apply_toolset_profile, resolve_toolset_profile, resolve_toolset_profile_with_config,
    toolset_routes,
};
use crate::api_triggers::trigger_routes;

#[path = "api_router.rs"]
mod api_router;
#[path = "api_session_bindings.rs"]
mod api_session_bindings;
#[path = "api_session_config.rs"]
mod api_session_config;
#[path = "api_session_context.rs"]
mod api_session_context;
#[path = "api_session_contract.rs"]
mod api_session_contract;
#[path = "api_session_utils.rs"]
mod api_session_utils;
#[path = "api_slash_local_commands.rs"]
mod api_slash_local_commands;
#[path = "api_slash_session_commands.rs"]
mod api_slash_session_commands;
#[path = "api_state.rs"]
mod api_state;
pub(crate) use api_state::native_spawn_route;

/// True while the daemon settles its running turns at shutdown: the partial-reply snapshots are kept so
/// shutdown can store them as interrupted replies (STORE-09).
pub(crate) static SHUTDOWN_SETTLING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub use api_router::build_router;
// The loopback host applies the CORS policy before this router, so the origin list has to leave
// this private module for the host config to read it.
pub(crate) use api_router::allowed_origins;
pub(crate) use api_session_bindings::{
    ensure_bound_spec_can_complete, session_binding_row, session_spec_completion_summary,
    session_workspace_root, update_session_spec_binding, SessionSearchQuery,
};
pub(crate) use api_session_config::{
    api_workspace_root, build_session_tool_registry_for_plugins, compose_agent_persona,
    effective_tool_filter, initial_license_features, load_workspace_config_with_env,
    merge_active_skill_ids, normalize_driver_kind, normalize_effort, normalize_mcp_channel,
    normalize_thinking_budget, parse_workspace_trust_label, require_license_feature,
    resumed_permission_mode, run_dispatched_session_entry, session_row,
    session_runtime_options_from_config, session_title_prompt, should_auto_title_for_workspace,
    spawn_auto_title_task, stored_session_permission_mode, touch_session,
    validate_execution_backend, web_search_config_from_config, workspace_trust_key,
    workspace_trust_label, AfterQuery, AnswerQuestion, Attachment, AutoTitleSession,
    AwaySummaryQuery, BindSessionSpecRequest, CreateSession, LlmDispatchClassifier,
    OrchestrateBody, PatchSession, PostMessage, ResolveApproval, ResolvePlan, SessionQuery,
    SetGoal, WorkspaceQuery,
};
#[cfg(feature = "benchmarks")]
pub(crate) use api_session_context::shipping_prompt_digest;
pub(crate) use api_session_context::{
    apply_brief_default, apply_fable_mode, build_session_environment_snapshot,
    compose_session_system_prompt, decorate_user_payload_with_system_reminder,
    decorate_user_text_with_system_reminder, direct_message_engine_payload,
    discover_instruction_files, dynamic_user_turn_reminder, execute_daemon_command,
    first_told_session_state, forget_session_context, forget_told_session_state,
    get_instructions_handler, goal_state_from_row, instinct_guidance_block,
    instinct_rules_within_cap, load_stored_artifacts, now_iso, now_millis,
    persist_artifacts_snapshot, plugin_prompt_context, push_session_artifact,
    remember_session_context, remote_channel_engine_payload, round_limit, seed_told_session_state,
    session_context_block, session_context_of, session_posture_block, session_state_note,
    session_state_text, told_session_state_at, trust_envelope, user_turn_reminder_with_state_at,
    SessionPromptParts, ToldSessionState, MAX_INSTINCT_BYTES,
};
pub(crate) use api_session_contract::{
    answer_question_request_schema, answer_question_response_schema, clear_goal_response_schema,
    edit_goal_request_schema, edit_goal_response_schema, get_goal_response_schema,
    instruction_status_response_schema, interrupt_session_response_schema,
    orchestrate_session_request_schema, orchestrate_session_response_schema,
    pause_goal_response_schema, resolve_plan_request_schema, resolve_plan_response_schema,
    resume_goal_response_schema, resume_session_response_schema, rewind_session_response_schema,
    session_openapi_components, session_openapi_request_schema, session_openapi_response_schema,
    set_goal_request_schema, set_goal_response_schema, steer_session_request_schema,
    steer_session_response_schema, untrusted_content_item,
};
pub(crate) use api_session_utils::{
    agent_roster_view, await_event_persistence, away_summary_line, kind_matches,
    live_shell_statuses_for_workspace, load_workspace_task_records, model_switch_cache_warning,
    normalize_session_status, publish_agent_roster, record_subagent_transcript_artifact, same_path,
    set_goal_status_field, spawn_event_persister, spawn_latch_cancel,
    spawn_partial_reply_snapshotter, summarize_text, task_node_json, task_record_json,
    transcript_created_at, transcript_for_session, untrusted_policy_action, update_session_effort,
    update_session_model, update_session_route, workspace_tasks_path, EditGoal,
};
pub(crate) use api_slash_local_commands::{
    command_agents, command_clone, command_daemon, command_debug_config, command_experimental,
    command_feedback, command_ps, command_pwd, command_recap, command_reload, command_rename,
    command_rollout, command_skill_doctor, command_statusline, command_warnings, STATUSLINE_ITEMS,
};
pub(crate) use api_slash_session_commands::{command_effort, command_model, command_usage};
pub(crate) use api_state::{
    advance_resume_checkpoint, append_partial_reply_at_shutdown, governed_workspace_worktree_pool,
    open_subagent_worktree_pool, while_no_session_is_created,
};
pub(crate) use api_state::{
    build_subagent_fork, cleanup_finished_subagent_worktree, cleanup_subagent_worktree,
    inherited_child_root, lock_recover, missing_provider_key_message, plain_worktree_refusal,
    prepare_subagent_workspace, record_engine_unavailable_reason, record_subagent_runtime_span,
    worktree_kept_note, BudgetDecision, DaemonSubagentSupervisor, DriverToolRequest,
    RouteOverrides, RunBudgetLedger, RunSubagentBudget, SessionRuntimeOptions, SubagentFork,
    SubagentIdentity, SubagentLifecycleMark, SubagentSpan, SubagentSpanExecution,
    SubagentSpanSubject,
};
pub use api_state::{
    DaemonSettingsStore, DaemonState, EngineConfig, LiveSession, PendingElicitation,
    PendingElicitationCleanup, SharedStorage,
};

/// Canonical composition-root ingress for durable event writes.
///
/// Stored events carry the schema version they were written under as a trailing `"v"` field. A row
/// from an older build has none and reads as version 1, the shape written today, so no row needs
/// rewriting; a later change to an event's shape bumps the number and branches on it.
///
/// The stamp is a storage-shape convention of the host: it is written only when the host option
/// `stamp_event_schema_version` is on, and every other host keeps the payload byte for byte.
pub(crate) fn stamp_event_schema_version(payload: &str) -> String {
    // Both writers of an event's row come through here, so both store the same text.
    let payload = rightkit_agent_engine_core::secret_redaction::mask_for_log(payload);
    let payload = payload.as_ref();
    if !crate::host_options::stamp_event_schema_version() {
        return payload.to_string();
    }
    let trimmed = payload.trim_end();
    match trimmed.strip_suffix('}') {
        Some(body) if trimmed.starts_with('{') && !body.trim_end().ends_with('{') => format!(
            "{body},\"v\":{}}}",
            rightkit_agent_engine_protocol::event::EVENT_ENVELOPE_SCHEMA_V1
        ),
        _ => payload.to_string(),
    }
}

/// API projections provide event data, but they do not select or call a
/// storage writer directly. Keeping sequence assignment/replay handling here
/// makes the host-composed `SharedStorage` writer the sole durable authority.
pub(crate) fn append_event_via_storage_authority(
    storage: &mut rightkit_agent_engine_storage::Storage,
    session_id: &str,
    seq: i64,
    kind: &str,
    payload: &str,
) -> Result<(), String> {
    let payload = stamp_event_schema_version(payload);
    let payload = payload.as_str();
    if seq >= 1 {
        storage
            .append_event_at_seq(session_id, seq, kind, payload)
            .map_err(|error| error.to_string())
    } else {
        storage
            .append_event(session_id, kind, payload)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}
