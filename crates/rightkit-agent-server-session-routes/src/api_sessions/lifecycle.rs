use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Json,
};
use serde::Deserialize;
use std::collections::HashSet;
use std::path::Path as FsPath;
use std::sync::Arc;

use rightkit_agent_engine_protocol::{uuid_v7, ProtocolEvent, TranscriptMessage};

use crate::api::{
    away_summary_line, ensure_bound_spec_can_complete, lock_recover, normalize_driver_kind,
    normalize_effort, normalize_mcp_channel, normalize_session_status, normalize_thinking_budget,
    now_iso, require_license_feature, same_path, session_row, touch_session, transcript_created_at,
    transcript_for_session, untrusted_content_item, update_session_route, AwaySummaryQuery,
    CreateSession, LiveSession, PatchSession, SessionRoutesCtx, SessionRuntimeOptions,
    SessionSearchQuery,
};
use rightkit_agent_daemon::enforce_trusted_source_authority;
use rightkit_agent_server_session::defaults::{
    resolve_toolset_profile, resolve_toolset_profile_with_config,
};
use rightkit_agent_server_session::execution::{
    resolve_execution_backend_for_workspace, resolve_execution_workspace_id_for_session,
    resolve_execution_workspace_path_for_session,
};
use rightkit_agent_server_tools::profiles::apply_toolset_profile;

#[path = "lifecycle/fork_session_request.rs"]
mod fork_session_request;
pub use fork_session_request::*;

#[path = "lifecycle/apply_live_session_status.rs"]
mod apply_live_session_status;
pub(super) use apply_live_session_status::*;
