//! Run-change HTTP routes and OpenAPI schemas. The workspace package owns the inventory.
use crate::api::DaemonState;
use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
pub(crate) use rightkit_agent_server_workspace::changes::{
    register_subagent_parent, shared_run_changes_store, DaemonRunChangesSink,
};
use rightkit_agent_server_workspace::changes::{
    CaptureSnapshotRequest, DiffBodyRequest, HunkDecisionRequest, InventoryRequest,
    ProposalDecisionRequest, RevisionUpdateRequest, RunChangeStore, UndoRequest,
};
use serde_json::{json, Map, Value};
use std::sync::Arc;

// ── Routes ────────────────────────────────────────────────────────────────────

pub fn run_changes_routes() -> Router<DaemonState> {
    Router::new()
        .route("/run-changes/capture", post(post_capture_handler))
        .route("/run-changes/inventory", get(get_inventory_handler))
        .route("/run-changes/summary", get(get_summary_handler))
        .route("/run-changes/undo", post(post_undo_handler))
        .route("/run-changes/proposal", post(post_proposal_handler))
        .route("/run-changes/hunk", post(post_hunk_handler))
        .route("/run-changes/revise", post(post_revise_handler))
        .route("/run-changes/diff-body", post(post_diff_body_handler))
        // Reset is foreground-only: the integration lead gates / exposes it
        // through a privileged route after auth checks.
        .route("/run-changes/reset", post(post_reset_handler))
}

// ── OpenAPI helpers ───────────────────────────────────────────────────────────

pub(crate) fn run_changes_openapi_components() -> Map<String, Value> {
    let mut schemas = Map::new();
    schemas.insert(
        "ChangeEntry".to_string(),
        json!({
            "type": "object",
            "required": ["mutation_id", "workspace_root", "path", "original_path", "classification", "outcome", "stage", "additions", "deletions", "diff", "truncated", "anchor_status", "anchor_offset", "captured_at", "fingerprint", "size_bytes", "modified_at", "undo", "last_error"],
            "properties": {
                "mutation_id": {"type": "string"},
                "workspace_root": {"type": "string"},
                "path": {"type": "string"},
                "original_path": {"type": ["string", "null"]},
                "classification": {"$ref": "#/components/schemas/ChangeClassification"},
                "outcome": {"$ref": "#/components/schemas/ChangeOutcome"},
                "stage": {"$ref": "#/components/schemas/ChangeStage"},
                "additions": {"type": "integer"},
                "deletions": {"type": "integer"},
                "diff": {"type": "string"},
                "truncated": {"type": "boolean"},
                "anchor_status": {"$ref": "#/components/schemas/AnchorStatus"},
                "anchor_offset": {"type": "integer"},
                "captured_at": {"type": "string"},
                "fingerprint": {"type": "string"},
                "size_bytes": {"type": "integer", "format": "int64"},
                "modified_at": {"type": ["string", "null"]},
                "undo": {"type": ["object", "null"], "required": ["fingerprint", "body", "note"], "properties": {"fingerprint": {"type": "string"}, "body": {"type": "string"}, "note": {"type": "string"}}},
                "last_error": {"type": ["string", "null"]},
                "proposal": {"type": ["object", "null"], "required": ["for_session", "by_session", "by_role", "state", "applied", "source_root", "decided_at"], "properties": {"for_session": {"type": "string"}, "by_session": {"type": "string"}, "by_role": {"type": ["string", "null"]}, "state": {"type": "string", "enum": ["proposed", "kept", "discarded"]}, "applied": {"type": "boolean"}, "source_root": {"type": ["string", "null"]}, "decided_at": {"type": ["string", "null"]}}}
            }
        }),
    );
    schemas.insert(
        "ChangeClassification".to_string(),
        json!({
            "type": "string",
            "enum": [
                "tracked", "untracked", "renamed", "deleted",
                "binary", "generated", "secret", "too_large",
                "conflict", "complete", "partial"
            ]
        }),
    );
    schemas.insert(
        "ChangeStage".to_string(),
        json!({"type": "string", "enum": ["unstaged", "staged", "reverted"]}),
    );
    schemas.insert(
        "ChangeOutcome".to_string(),
        json!({"type": "string", "enum": ["complete", "partial"]}),
    );
    schemas.insert(
        "AnchorStatus".to_string(),
        json!({"type": "string", "enum": ["live", "stale", "vanished"]}),
    );
    schemas.insert(
        "CommentKind".to_string(),
        json!({"type": "string", "enum": ["inline", "revision", "suggestion", "question", "resolution"]}),
    );
    schemas.insert(
        "CaptureSnapshotRequest".to_string(),
        json!({
            "type": "object",
            "required": ["run_id", "workspace_root", "entries"],
            "properties": {
                "run_id": {"type": "string"},
                "workspace_root": {"type": "string"},
                "entries": {"type": "array", "items": {"$ref": "#/components/schemas/ChangeEntry"}},
                "expected_index_fingerprint": {"type": ["string", "null"]}
            }
        }),
    );
    schemas.insert(
        "CaptureSnapshotResponse".to_string(),
        json!({
            "type": "object",
            "required": ["run_id", "stored", "truncated", "git"],
            "properties": {
                "run_id": {"type": "string"},
                "stored": {"type": "integer"},
                "truncated": {"type": "boolean"},
                "git": {"$ref": "#/components/schemas/GitBaselineSummary"}
            }
        }),
    );
    schemas.insert(
        "InventoryRequest".to_string(),
        json!({
            "type": "object",
            "required": ["run_id", "workspace_root"],
            "properties": {
                "run_id": {"type": "string"},
                "workspace_root": {"type": "string"},
                "path": {"type": ["string", "null"]},
                "max_diff_bytes": {"type": ["integer", "null"]}
            }
        }),
    );
    schemas.insert(
        "RunChangesInventory".to_string(),
        json!({
            "type": "object",
            "required": ["run_id", "workspace_root", "entries", "truncated", "git", "last_capture_at"],
            "properties": {
                "run_id": {"type": "string"},
                "workspace_root": {"type": "string"},
                "entries": {"type": "array", "items": {"$ref": "#/components/schemas/ChangeEntry"}},
                "truncated": {"type": "boolean"},
                "git": {"$ref": "#/components/schemas/GitBaselineSummary"},
                "last_capture_at": {"type": "string"}
            }
        }),
    );
    schemas.insert(
        "RunChangesSummary".to_string(),
        json!({
            "type": "object",
            "required": ["run_id", "workspace_root", "entry_count", "truncated", "counts_by_classification", "first_paths", "last_capture_at"],
            "properties": {
                "run_id": {"type": "string"},
                "workspace_root": {"type": "string"},
                "entry_count": {"type": "integer"},
                "truncated": {"type": "boolean"},
                "counts_by_classification": {"type": "object", "additionalProperties": {"type": "integer"}},
                "first_paths": {"type": "array", "items": {"type": "string"}},
                "last_capture_at": {"type": "string"},
                "git": {"$ref": "#/components/schemas/GitBaselineSummary"}
            }
        }),
    );
    schemas.insert(
        "GitBaselineSummary".to_string(),
        json!({
            "type": "object",
            "required": ["present", "head_sha", "branch", "index_fingerprint", "untracked_count"],
            "properties": {
                "present": {"type": "boolean"},
                "head_sha": {"type": ["string", "null"]},
                "branch": {"type": ["string", "null"]},
                "index_fingerprint": {"type": ["string", "null"]},
                "untracked_count": {"type": "integer"}
            }
        }),
    );
    schemas.insert(
        "UndoRequest".to_string(),
        json!({
            "type": "object",
            "required": ["run_id", "workspace_root", "mutation_id", "observed_fingerprint"],
            "properties": {
                "run_id": {"type": "string"},
                "workspace_root": {"type": "string"},
                "mutation_id": {"type": "string"},
                "observed_fingerprint": {"type": "string"}
            }
        }),
    );
    schemas.insert(
        "UndoResponse".to_string(),
        json!({
            "type": "object",
            "required": ["mutation_id", "path", "applied", "new_fingerprint", "conflict_reason"],
            "properties": {
                "mutation_id": {"type": "string"},
                "path": {"type": "string"},
                "applied": {"type": "boolean"},
                "new_fingerprint": {"type": "string"},
                "conflict_reason": {"type": ["string", "null"]}
            }
        }),
    );
    schemas.insert(
        "RevisionUpdateRequest".to_string(),
        json!({
            "type": "object",
            "required": ["run_id", "workspace_root", "mutation_id", "path", "anchor_offset", "kind", "body", "author"],
            "properties": {
                "run_id": {"type": "string"},
                "workspace_root": {"type": "string"},
                "mutation_id": {"type": "string"},
                "path": {"type": "string"},
                "anchor_offset": {"type": "integer"},
                "kind": {"$ref": "#/components/schemas/CommentKind"},
                "body": {"type": "string"},
                "author": {"type": "string"}
            }
        }),
    );
    schemas.insert(
        "RevisionUpdateResponse".to_string(),
        json!({
            "type": "object",
            "required": ["comment_id", "anchor_status", "stale"],
            "properties": {
                "comment_id": {"type": "string"},
                "anchor_status": {"$ref": "#/components/schemas/AnchorStatus"},
                "stale": {"type": "boolean"}
            }
        }),
    );
    schemas.insert(
        "DiffBodyRequest".to_string(),
        json!({
            "type": "object",
            "required": ["run_id", "workspace_root", "path", "split"],
            "properties": {
                "run_id": {"type": "string"},
                "workspace_root": {"type": "string"},
                "path": {"type": "string"},
                "split": {"type": "boolean"},
                "cursor": {"type": ["string", "null"]},
                "window": {"type": ["integer", "null"]},
                "search": {"type": ["string", "null"]}
            }
        }),
    );
    schemas.insert(
        "DiffBodyResponse".to_string(),
        json!({
            "type": "object",
            "required": ["path", "rows", "truncated", "next_cursor", "hunk_decisions", "hunks", "search"],
            "properties": {
                "path": {"type": "string"},
                "rows": {"type": "array", "items": {"$ref": "#/components/schemas/DiffRow"}},
                "truncated": {"type": "boolean"},
                "next_cursor": {"type": ["string", "null"]},
                "hunk_decisions": {"type": "array", "items": {"$ref": "#/components/schemas/HunkDecision"}},
                "hunks": {"type": "array", "items": {"$ref": "#/components/schemas/DiffHunkInfo"}},
                "search": {"type": ["object", "null"], "required": ["matches", "cursor", "term"], "properties": {"matches": {"type": "integer"}, "cursor": {"type": ["string", "null"]}, "term": {"type": "string"}}}
            }
        }),
    );
    schemas.insert(
        "DiffRow".to_string(),
        json!({
            "type": "object",
            "required": ["kind", "text", "old_line", "new_line"],
            "properties": {
                "kind": {"type": "string", "enum": ["file", "hunk", "add", "del", "ctx"]},
                "text": {"type": "string"},
                "old_line": {"type": ["integer", "null"]},
                "new_line": {"type": ["integer", "null"]}
            }
        }),
    );
    schemas.insert(
        "DiffHunkInfo".to_string(),
        json!({
            "type": "object",
            "required": ["hunk_id", "index", "old_start", "old_lines", "new_start", "new_lines", "additions", "deletions"],
            "properties": {
                "hunk_id": {"type": "string"},
                "index": {"type": "integer"},
                "old_start": {"type": "integer"},
                "old_lines": {"type": "integer"},
                "new_start": {"type": "integer"},
                "new_lines": {"type": "integer"},
                "additions": {"type": "integer"},
                "deletions": {"type": "integer"}
            }
        }),
    );
    schemas.insert(
        "HunkDecision".to_string(),
        json!({
            "type": "object",
            "required": ["hunk_id", "file_path", "hunk_index", "anchor_offset", "decision"],
            "properties": {
                "hunk_id": {"type": "string"},
                "file_path": {"type": "string"},
                "hunk_index": {"type": "integer"},
                "anchor_offset": {"type": "integer"},
                "decision": {"type": "string", "enum": ["approve", "reject", "pending"]}
            }
        }),
    );
    schemas
}

pub(crate) fn run_changes_openapi_request_schema(method: &str, path: &str) -> Option<Value> {
    match (method, path) {
        ("post", "/run-changes/capture") => {
            Some(json!({"$ref": "#/components/schemas/CaptureSnapshotRequest"}))
        }
        ("get", "/run-changes/inventory") | ("get", "/run-changes/summary") => None,
        ("post", "/run-changes/undo") => Some(json!({"$ref": "#/components/schemas/UndoRequest"})),
        ("post", "/run-changes/revise") => {
            Some(json!({"$ref": "#/components/schemas/RevisionUpdateRequest"}))
        }
        ("post", "/run-changes/diff-body") => {
            Some(json!({"$ref": "#/components/schemas/DiffBodyRequest"}))
        }
        ("post", "/run-changes/reset") => {
            Some(json!({"$ref": "#/components/schemas/InventoryRequest"}))
        }
        _ => None,
    }
}

pub(crate) fn run_changes_openapi_response_schema(method: &str, path: &str) -> Option<Value> {
    match (method, path) {
        ("post", "/run-changes/capture") => {
            Some(json!({"$ref": "#/components/schemas/CaptureSnapshotResponse"}))
        }
        ("get", "/run-changes/inventory") => {
            Some(json!({"$ref": "#/components/schemas/RunChangesInventory"}))
        }
        ("get", "/run-changes/summary") => {
            Some(json!({"$ref": "#/components/schemas/RunChangesSummary"}))
        }
        ("post", "/run-changes/undo") => Some(json!({"$ref": "#/components/schemas/UndoResponse"})),
        ("post", "/run-changes/revise") => {
            Some(json!({"$ref": "#/components/schemas/RevisionUpdateResponse"}))
        }
        ("post", "/run-changes/diff-body") => {
            Some(json!({"$ref": "#/components/schemas/DiffBodyResponse"}))
        }
        ("post", "/run-changes/reset") => Some(json!({"type": "object"})),
        _ => None,
    }
}

// ── Handlers ──────────────────────────────────────────────────────────────────

async fn post_capture_handler(
    State(state): State<DaemonState>,
    Json(body): Json<CaptureSnapshotRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let run_id = body.run_id.clone();
    // Capture shells out to git (sandboxed launches) and does synchronous
    // file IO; keep it off the async runtime workers.
    let result = tokio::task::spawn_blocking(move || store.record_checked(&run_id, body))
        .await
        .unwrap_or_else(|error| Err(format!("capture task failed: {error}")));
    match result {
        Ok(response) => (StatusCode::OK, Json(json!(response))),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_run_change_capture", "message": error})),
        ),
    }
}

async fn get_inventory_handler(
    State(state): State<DaemonState>,
    Query(query): Query<InventoryRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let run_id = query.run_id.clone();
    match store.inventory(&run_id, query) {
        Some(payload) => (StatusCode::OK, Json(json!(payload))),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "run_not_found"})),
        ),
    }
}

async fn get_summary_handler(
    State(state): State<DaemonState>,
    Query(query): Query<InventoryRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    match store.summary(&query.run_id, &query.workspace_root) {
        Some(payload) => (StatusCode::OK, Json(json!(payload))),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "run_not_found"})),
        ),
    }
}

async fn post_undo_handler(
    State(state): State<DaemonState>,
    Json(body): Json<UndoRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let run_id = body.run_id.clone();
    // Undo reads the live file and hashes it; keep that off the async runtime workers.
    match tokio::task::spawn_blocking(move || store.undo(&run_id, body)).await {
        Ok(response) => (StatusCode::OK, Json(json!(response))),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "run_changes_task_failed", "message": error.to_string()})),
        ),
    }
}

async fn post_proposal_handler(
    State(state): State<DaemonState>,
    Json(body): Json<ProposalDecisionRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let response = store.decide_proposal(body);
    (StatusCode::OK, Json(response))
}

async fn post_hunk_handler(
    State(state): State<DaemonState>,
    Json(body): Json<HunkDecisionRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    // Applying a hunk reads and hashes the live file; keep that off the async runtime workers.
    match tokio::task::spawn_blocking(move || store.decide_hunk(body)).await {
        Ok((status, response)) => (status, Json(json!(response))),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "run_changes_task_failed", "message": error.to_string()})),
        ),
    }
}

async fn post_revise_handler(
    State(state): State<DaemonState>,
    Json(body): Json<RevisionUpdateRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let run_id = body.run_id.clone();
    // Revision reads the anchored file; keep that off the async runtime workers.
    match tokio::task::spawn_blocking(move || store.revise(&run_id, body)).await {
        Ok(response) => (StatusCode::OK, Json(json!(response))),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "run_changes_task_failed", "message": error.to_string()})),
        ),
    }
}

async fn post_diff_body_handler(
    State(state): State<DaemonState>,
    Json(body): Json<DiffBodyRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    match store.diff_body_checked(body) {
        Ok(response) => (StatusCode::OK, Json(json!(response))),
        Err((status, code, message)) => (status, Json(json!({"error": code, "message": message}))),
    }
}

async fn post_reset_handler(
    State(state): State<DaemonState>,
    Json(body): Json<InventoryRequest>,
) -> impl IntoResponse {
    let store = run_changes_store(&state);
    let removed = store.reset(&body.run_id, &body.workspace_root);
    (StatusCode::OK, Json(json!({"removed": removed})))
}

fn run_changes_store(_state: &DaemonState) -> Arc<RunChangeStore> {
    shared_run_changes_store()
}
