//! Session and driver request types and the session operations shared by their handlers.
use axum::http::StatusCode;
use rightkit_agent_engine_protocol::{ContentTrust, TranscriptMessage, TrustEnvelope};
use rightkit_agent_orchestration::coding::{
    DispatchClassifier, DispatchDecision, DispatchRouter, ExecutionStrategy, JudgeSource,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};

pub(crate) use crate::ctx::SessionRoutesCtx;
pub(crate) use rightkit_agent_server_session::reminders::{
    direct_message_engine_payload, user_turn_reminder_with_state_at,
};
pub(crate) use rightkit_agent_server_session::{
    events::{goal_state_from_row, now_iso, trust_envelope},
    live_session::session_state_note,
};
pub(crate) use rightkit_agent_server_state::api::{
    inherited_child_root, lock_recover, now_millis, DriverToolRequest, LiveSession,
    SessionRuntimeOptions, SharedStorage,
};

#[path = "api_session_bindings.rs"]
mod api_session_bindings;
#[path = "api_session_config.rs"]
mod api_session_config;
#[path = "api_session_contract_untrusted.rs"]
mod api_session_contract_untrusted;
#[path = "api_session_utils.rs"]
mod api_session_utils;

pub(crate) use api_session_bindings::{
    ensure_bound_spec_can_complete, session_binding_row, session_spec_completion_summary,
    update_session_spec_binding,
};
pub use api_session_bindings::{session_workspace_root, SessionSearchQuery};
pub(crate) use api_session_config::{
    api_workspace_root, normalize_driver_kind, normalize_effort, normalize_mcp_channel,
    normalize_thinking_budget, require_license_feature, run_dispatched_session_entry,
    stored_session_permission_mode, touch_session, Attachment, AwaySummaryQuery, SessionQuery,
    SetGoal,
};
pub use api_session_config::{
    session_row, AfterQuery, AnswerQuestion, BindSessionSpecRequest, CreateSession,
    OrchestrateBody, PatchSession, PostMessage, ResolveApproval, ResolvePlan,
};
pub(crate) use api_session_contract_untrusted::untrusted_content_item;
pub(crate) use api_session_utils::{
    agent_roster_view, await_event_persistence, away_summary_line, kind_matches,
    live_shell_statuses_for_workspace, model_switch_cache_warning, normalize_session_status,
    set_goal_status_field, summarize_text, task_node_json, task_record_json, transcript_created_at,
    transcript_for_session, untrusted_policy_action, update_session_route, EditGoal,
};
pub use api_session_utils::{load_workspace_task_records, same_path, workspace_tasks_path};

pub(crate) async fn persist_artifacts_snapshot(
    state: &SessionRoutesCtx,
    session_id: &str,
    artifacts: &[rightkit_agent_engine_protocol::ArtifactRow],
) {
    let Some(storage) = &state.storage else {
        return;
    };
    let store = storage.lock().await;
    for artifact in artifacts {
        if let Err(e) = store.upsert_artifact(session_id, artifact) {
            tracing::warn!(session_id = %session_id, error = %e, "artifact persist failed");
        }
    }
}

/// `Ok(None)` when the daemon has no store; a failed read is an error, not an empty list.
pub(crate) async fn load_stored_artifacts(
    state: &SessionRoutesCtx,
    session_id: &str,
) -> Result<Option<Vec<rightkit_agent_engine_protocol::ArtifactRow>>, String> {
    let Some(storage) = state.storage.as_ref() else {
        return Ok(None);
    };
    let store = storage.lock().await;
    store
        .list_artifacts(session_id)
        .map(Some)
        .map_err(|error| error.to_string())
}
