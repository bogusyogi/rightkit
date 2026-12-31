use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json},
    routing::{get, post},
    Router,
};
use rightkit_agent_engine_protocol::{ProtocolEvent, TaskState, TranscriptMessage};
use rightkit_evidence::{
    analyze_spec_with_constitution_decisions, build_trace_with_evidence,
    spec_has_placeholder_heavy_content, AcceptanceScenario, AnalysisStatus, ConstitutionDecision,
    ConstitutionDecisionVerdict, ConstitutionSource, FeatureSpec, FeatureTask, Requirement,
    SpecEvidence, SpecStatus, SuccessCriterion, TaskStatus, UserStory,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};

use crate::api::{lock_recover, now_iso, now_millis};
use rightkit_agent_server_state::session_control::SessionControl;

/// What the spec routes hold: the spec store and its file, and the handle that starts the
/// session implementing a spec.
#[derive(Clone)]
pub struct SpecsCtx {
    pub specs: std::sync::Arc<std::sync::Mutex<rightkit_evidence::SpecStore>>,
    pub spec_store_path: Option<std::path::PathBuf>,
    pub control: SessionControl,
}
use crate::api_permissions::enforce_trusted_source_authority;
pub use crate::api_stores::{load_spec_store, write_spec_store};

pub fn spec_routes() -> Router<SpecsCtx> {
    Router::new()
        .route("/specs", get(list_specs_handler).post(create_spec_handler))
        .route(
            "/specs/{id}",
            get(get_spec_handler).patch(patch_spec_handler),
        )
        .route("/specs/{id}/clarify", post(clarify_spec_handler))
        .route("/specs/{id}/plan", post(plan_spec_handler))
        .route("/specs/{id}/tasks", post(add_spec_tasks_handler))
        .route(
            "/specs/{id}/constitution/decisions",
            get(list_constitution_decisions_handler).post(record_constitution_decision_handler),
        )
        .route("/specs/{id}/checklist", post(checklist_spec_handler))
        .route("/specs/{id}/analyze", post(analyze_spec_handler))
        .route("/specs/{id}/implement", post(implement_spec_handler))
        .route("/specs/{id}/trace", get(get_spec_trace_handler))
}

pub(crate) fn persist_spec_store(
    state: &SpecsCtx,
    store: &rightkit_evidence::SpecStore,
) -> Result<(), SpecError> {
    let Some(path) = state.spec_store_path.as_deref() else {
        return Ok(());
    };
    write_spec_store(path, store).map_err(SpecError::internal_error)
}

pub fn build_basic_spec(
    workspace_root: &str,
    title: Option<&str>,
    description: &str,
    branch: Option<&str>,
) -> Result<FeatureSpec, String> {
    let description = description.trim();
    if description.is_empty() {
        return Err("description cannot be empty".to_string());
    }
    let now = now_iso();
    let resolved_title = title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| first_sentence(description));
    let spec = FeatureSpec {
        id: format!("spec-{}", now_millis()),
        workspace_root: workspace_root.to_string(),
        branch: branch.map(str::to_string),
        title: resolved_title,
        status: SpecStatus::Draft,
        source_prompt_hash: rightkit_fs::digest::sha256_bytes(description.as_bytes()),
        user_stories: vec![UserStory {
            id: "US1".to_string(),
            priority: 1,
            title: first_sentence(description),
            narrative: description.to_string(),
            independent_test: format!("Verify that {description}"),
            acceptance_scenarios: Vec::new(),
        }],
        functional_requirements: vec![Requirement {
            id: "FR-001".to_string(),
            text: description.to_string(),
            source_story_id: Some("US1".to_string()),
            needs_clarification: false,
        }],
        success_criteria: vec![SuccessCriterion {
            id: "SC-001".to_string(),
            text: "A focused verification run passes and is attached as evidence.".to_string(),
            buildable: true,
        }],
        assumptions: Vec::new(),
        edge_cases: Vec::new(),
        constitution_sources: load_constitution_sources(workspace_root),
        created_at: now.clone(),
        updated_at: now,
    };
    if spec_has_placeholder_heavy_content(&spec) {
        return Err(
            "spec contains too much placeholder content to govern implementation".to_string(),
        );
    }
    Ok(spec)
}

#[path = "api_specs/types.rs"]
mod types;
use types::*;

#[path = "api_specs/openapi_components.rs"]
mod openapi_components;
pub use openapi_components::*;

#[path = "api_specs/schema_helpers.rs"]
mod schema_helpers;
use schema_helpers::*;

#[path = "api_specs/handlers_core.rs"]
mod handlers_core;
use handlers_core::*;

#[path = "api_specs/handlers_review.rs"]
mod handlers_review;
use handlers_review::*;

#[path = "api_specs/planning.rs"]
mod planning;
use planning::*;

#[path = "api_specs/evidence_live.rs"]
mod evidence_live;
use evidence_live::*;

#[path = "api_specs/evidence_tool_calls.rs"]
mod evidence_tool_calls;
use evidence_tool_calls::*;

#[path = "api_specs/evidence_tool_approvals.rs"]
mod evidence_tool_approvals;
use evidence_tool_approvals::*;

#[path = "api_specs/evidence_protocol.rs"]
mod evidence_protocol;
use evidence_protocol::*;

#[path = "api_specs/utilities.rs"]
mod utilities;
use utilities::*;

#[path = "api_specs/error.rs"]
mod error;
use error::*;
