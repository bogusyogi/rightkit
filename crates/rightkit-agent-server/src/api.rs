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
    extract::State,
    http::StatusCode,
    middleware,
    routing::{get, post},
    Router,
};
pub(crate) use rightkit_agent_server_commands::api::STATUSLINE_ITEMS;
use rightkit_agent_server_commands::api::{
    get_capability_discovery_handler, get_instructions_handler,
};
pub(crate) use rightkit_agent_server_contract::Attachment;
pub(crate) use rightkit_agent_server_launch::prompt::{
    compose_session_system_prompt, plugin_prompt_context, session_context_block, SessionPromptParts,
};
pub(crate) use rightkit_agent_server_launch::session_config::{
    normalize_effort, workspace_trust_key,
};
pub(crate) use rightkit_agent_server_live::events::now_iso;
pub(crate) use rightkit_agent_server_live::events::SHUTDOWN_SETTLING;
pub(crate) use rightkit_agent_server_session::reminders::{
    build_session_environment_snapshot, round_limit, session_posture_block,
};
pub(crate) use rightkit_agent_server_session_routes::api::{
    same_path, session_row, AfterQuery, AnswerQuestion, CreateSession, PostMessage, ResolvePlan,
    SessionSearchQuery,
};
use serde_json::{json, Map, Value};

use crate::api_benchmarks::benchmark_routes;
use crate::api_compaction_archives::compaction_archive_routes;
use crate::api_context_folds::context_fold_routes;
use crate::api_contract::api_contract_routes;
use crate::api_coordination::coordination_routes;
use crate::api_execution::execution_routes;
use crate::api_local_models::local_model_routes;
use crate::api_lsp::lsp_routes;
use crate::api_mcp::mcp_routes;
use crate::api_memory::memory_routes;
use crate::api_notifications::notification_routes;
use crate::api_permissions::permission_routes;
use crate::api_plugins::plugin_routes;
use crate::api_recipes::recipe_routes;
use crate::api_remote::remote_routes;
use crate::api_runtime::runtime_routes;
use crate::api_session_handoff::session_handoff_routes;
use crate::api_settings::settings_routes;
use crate::api_side_question::side_question_routes;
use crate::api_skills::skills_routes;
use crate::api_specs::spec_routes;
use crate::api_tool_invocations::tool_invocation_routes;
use crate::api_tool_schemas::tool_schema_routes;
use crate::api_toolsets::toolset_routes;
use crate::api_triggers::trigger_routes;

#[path = "api_router.rs"]
mod api_router;
#[path = "api_session_contract.rs"]
mod api_session_contract;
use rightkit_agent_server_state::api::api_state;

#[cfg(test)]
#[path = "state_integration.rs"]
mod state_integration;

pub use api_router::build_router;
// The loopback host applies the CORS policy before this router, so the origin list has to leave
// this private module for the host config to read it.
pub(crate) use api_router::allowed_origins;
pub(crate) use api_session_contract::{
    answer_question_request_schema, answer_question_response_schema, clear_goal_response_schema,
    edit_goal_request_schema, edit_goal_response_schema, get_goal_response_schema,
    instruction_status_response_schema, interrupt_session_response_schema,
    orchestrate_session_request_schema, orchestrate_session_response_schema,
    pause_goal_response_schema, resolve_plan_request_schema, resolve_plan_response_schema,
    resume_goal_response_schema, resume_session_response_schema, rewind_session_response_schema,
    session_openapi_components, session_openapi_request_schema, session_openapi_response_schema,
    set_goal_request_schema, set_goal_response_schema, steer_session_request_schema,
    steer_session_response_schema,
};
pub(crate) use api_state::{
    append_partial_reply_at_shutdown, governed_workspace_worktree_pool, open_subagent_worktree_pool,
};
pub(crate) use api_state::{
    lock_recover, record_engine_unavailable_reason, DriverToolRequest, SessionRuntimeOptions,
};
pub use api_state::{DaemonSettingsStore, DaemonState, LiveSession, SharedStorage};
