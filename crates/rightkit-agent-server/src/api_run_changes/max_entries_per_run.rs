// ── Bounds ────────────────────────────────────────────────────────────────────

use super::*;

/// Hard cap on entries per run. Stops a runaway loop from spilling the
/// durable store; the UI gets a `truncated` flag and a stable count.
pub const MAX_ENTRIES_PER_RUN: usize = 4_096;

/// Hard cap on the diff body retained per entry. Matches the diff tool's
/// 100 KiB cap so the on-disk store stays bounded.
pub const MAX_DIFF_BYTES: usize = 100 * 1024;

/// Hard cap on file contents retained for Undo. Anything larger switches
/// the entry to `ReplayOnly` (the UI can still revert via git ops).
pub const MAX_UNDO_BYTES: u64 = 512 * 1024;

// ── Classification ────────────────────────────────────────────────────────────

/// One classified outcome for an entry. Stays explicit so the UI can
/// render badges without re-deriving intent from booleans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeClassification {
    /// File existed before and is staged or unstaged in git.
    Tracked,
    /// File appeared in the workspace during the run; not tracked yet.
    Untracked,
    /// Tracked file was renamed. `original_path` carries the prior name.
    Renamed,
    /// Tracked file disappeared during the run.
    Deleted,
    /// Binary payload (null-byte hit in the first 4 KiB).
    Binary,
    /// Generated artifact (matching a generator marker heuristic).
    Generated,
    /// Secret/key match — read/write surfaces are masked.
    Secret,
    /// Larger than `MAX_UNDO_BYTES`; only the diff body is retained.
    TooLarge,
    /// Merge conflict marker or partial-failure residue.
    Conflict,
    /// Synthesized successfully; no follow-up action needed.
    Complete,
    /// Mutation stopped partway through (tool error, timeout, cancel).
    Partial,
}

/// Whether the mutation finished cleanly. This is deliberately separate from
/// [`ChangeClassification`]: the UI still needs to know whether a successful
/// mutation created, modified, deleted, or renamed a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeOutcome {
    #[default]
    Complete,
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeStage {
    /// Mutated; not yet staged.
    Unstaged,
    /// Staged in the index; revert goes through `git restore --staged`.
    Staged,
    /// Reverted at last user action; inert.
    Reverted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorStatus {
    /// Line content still matches the captured snapshot.
    Live,
    /// Captured file content has drifted; UI must surface the stale anchor.
    Stale,
    /// Snapshot file no longer exists.
    Vanished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentKind {
    Inline,
    Revision,
    Suggestion,
    Question,
    Resolution,
}

// ── Core row ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeEntry {
    pub mutation_id: String,
    pub workspace_root: String,
    pub path: String,
    pub original_path: Option<String>,
    pub classification: ChangeClassification,
    #[serde(default)]
    pub outcome: ChangeOutcome,
    pub stage: ChangeStage,
    pub additions: i64,
    pub deletions: i64,
    pub diff: String,
    pub truncated: bool,
    pub anchor_status: AnchorStatus,
    pub anchor_offset: u32,
    pub captured_at: String,
    pub fingerprint: String,
    pub size_bytes: u64,
    pub modified_at: Option<String>,
    pub undo: Option<UndoBody>,
    pub last_error: Option<String>,
    /// Set on a change made by a sub-agent: it is the parent chat's to keep or discard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<Proposal>,
}

/// Where a sub-agent's change stands with the person reviewing the parent chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalState {
    /// Waiting for a decision.
    Proposed,
    Kept,
    Discarded,
}

/// A sub-agent's change, offered to the chat that started it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proposal {
    /// The top-level chat this change is offered to.
    pub for_session: String,
    /// The sub-agent session that made it, and its role.
    pub by_session: String,
    pub by_role: Option<String>,
    pub state: ProposalState,
    /// `true`: the change is already in the project's files (the sub-agent worked in the
    /// project folder). `false`: it is held in the sub-agent's own worktree and reaches the
    /// project only when kept.
    pub applied: bool,
    /// The sub-agent's worktree, when the change is held there.
    pub source_root: Option<String>,
    pub decided_at: Option<String>,
    /// How many hunks of a held change were kept one by one so far.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub kept_hunks: u32,
}

pub(super) fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoBody {
    /// SHA-256 of the captured bytes; checked against the live file before
    /// the inverse write fires.
    pub fingerprint: String,
    /// Either the captured pre-image (textual) or a marker for git paths.
    pub body: String,
    /// Free-text note for the UI ("initial state at run start").
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevisionComment {
    pub comment_id: String,
    pub mutation_id: String,
    pub path: String,
    pub anchor_offset: u32,
    pub anchor_status: AnchorStatus,
    pub kind: CommentKind,
    pub body: String,
    pub author: String,
    pub created_at: String,
    pub resolved_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunChangesSummary {
    pub run_id: String,
    pub workspace_root: String,
    pub entry_count: usize,
    pub truncated: bool,
    pub counts_by_classification: BTreeMap<String, usize>,
    pub first_paths: Vec<String>,
    pub last_capture_at: String,
    pub git: GitBaselineSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct GitBaselineSummary {
    pub present: bool,
    pub head_sha: Option<String>,
    pub branch: Option<String>,
    pub index_fingerprint: Option<String>,
    pub untracked_count: usize,
}

/// Full inventory dump for the ReviewPane. Same data the card renders.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunChangesInventory {
    pub run_id: String,
    pub workspace_root: String,
    pub entries: Vec<ChangeEntry>,
    pub truncated: bool,
    pub git: GitBaselineSummary,
    pub last_capture_at: String,
}

// ── Capture / apply primitives ────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureSnapshotRequest {
    pub run_id: String,
    pub workspace_root: String,
    pub entries: Vec<ChangeEntry>,
    /// Caller-asserted git inventory hash; the store verifies it matches
    /// the freshly computed baseline and rejects on drift.
    pub expected_index_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureSnapshotResponse {
    pub run_id: String,
    pub stored: usize,
    pub truncated: bool,
    pub git: GitBaselineSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InventoryRequest {
    pub run_id: String,
    pub workspace_root: String,
    /// Optional query for a single path; returns just that entry.
    pub path: Option<String>,
    /// Soft cap on the body returned (defaults to `MAX_DIFF_BYTES`).
    pub max_diff_bytes: Option<usize>,
}

/// `POST /run-changes/proposal`: keep or discard a sub-agent's change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProposalDecisionRequest {
    /// The parent chat's session id (or one of its run ids).
    pub run_id: String,
    pub workspace_root: String,
    pub mutation_id: String,
    /// `keep` or `discard`.
    pub action: String,
    /// The fingerprint the client last saw for the file, as for undo. Needed to discard a
    /// change that is already in the project's files.
    #[serde(default)]
    pub observed_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProposalDecisionResponse {
    pub mutation_id: String,
    pub path: String,
    /// `proposed`, `kept` or `discarded` after this call.
    pub state: ProposalState,
    /// Whether the change is in the project's files after this call.
    pub applied: bool,
    /// Why nothing was done, in plain words; `null` on success.
    pub conflict_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoRequest {
    pub run_id: String,
    pub workspace_root: String,
    pub mutation_id: String,
    /// Fingerprint the client observed in the inventory; matches the
    /// live file before the inverse write fires.
    pub observed_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoResponse {
    pub mutation_id: String,
    pub path: String,
    pub applied: bool,
    pub new_fingerprint: String,
    pub conflict_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevisionUpdateRequest {
    pub run_id: String,
    pub workspace_root: String,
    pub mutation_id: String,
    pub path: String,
    pub anchor_offset: u32,
    pub kind: CommentKind,
    pub body: String,
    pub author: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevisionUpdateResponse {
    pub comment_id: String,
    pub anchor_status: AnchorStatus,
    pub stale: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffBodyRequest {
    pub run_id: String,
    pub workspace_root: String,
    pub path: String,
    pub split: bool,
    pub cursor: Option<String>,
    pub window: Option<u32>,
    pub search: Option<String>,
    /// Which entry, when two entries share a path (a sub-agent's proposal beside the chat's
    /// own change). Optional; without it the chat's own entry for the path wins.
    #[serde(default)]
    pub mutation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffBodyResponse {
    pub path: String,
    pub rows: Vec<DiffRow>,
    pub truncated: bool,
    pub next_cursor: Option<String>,
    pub hunk_decisions: Vec<HunkDecision>,
    /// The file change's hunks, in diff order (the k-th `hunk` row is `hunks[k]`).
    #[serde(default)]
    pub hunks: Vec<DiffHunkInfo>,
    pub search: Option<DiffSearchStats>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffRow {
    pub kind: String,
    pub text: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HunkDecision {
    pub hunk_id: String,
    pub file_path: String,
    pub hunk_index: u32,
    pub anchor_offset: u32,
    pub decision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffSearchStats {
    pub matches: usize,
    pub cursor: Option<String>,
    pub term: String,
}

/// One hunk of a file change, listed with the diff body so a client can keep or undo it alone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffHunkInfo {
    /// `<index>-<hash of the hunk's lines>`; the hash does not move when other hunks go.
    pub hunk_id: String,
    pub index: u32,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub additions: u32,
    pub deletions: u32,
}

/// `POST /run-changes/hunk`: keep or undo one hunk of a change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HunkDecisionRequest {
    /// The chat's session id (or one of its run ids), as for undo.
    pub run_id: String,
    pub workspace_root: String,
    pub path: String,
    #[serde(default)]
    pub mutation_id: Option<String>,
    pub hunk_id: String,
    /// `undo` or `keep`.
    pub action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HunkDecisionResponse {
    pub mutation_id: String,
    pub path: String,
    pub hunk_id: String,
    pub action: String,
    /// Whether this call changed the project's file.
    pub applied: bool,
    /// Hunks of this change still listed after the call.
    pub remaining_hunks: usize,
    /// For a sub-agent's change: where it stands now.
    pub state: Option<ProposalState>,
    pub new_fingerprint: String,
    /// Why nothing was done, in plain words; `null` on success.
    pub conflict_reason: Option<String>,
}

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

// ── Durable store ─────────────────────────────────────────────────────────────

/// Persistent inventory keyed by `(run_id, mutation_id)`. The integration
/// lead attaches this to `DaemonState::run_changes`; I1 only owns the
/// store itself so it can be unit-tested in isolation.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct RunChangeRecord {
    pub entries: BTreeMap<String, ChangeEntry>,
    pub truncated: bool,
    pub git_baseline: GitBaselineSummary,
    pub last_capture_at: String,
    pub comments: Vec<RevisionComment>,
}

pub struct RunChangeStore {
    pub(super) root: PathBuf,
    inner: RwLock<Records>,
    pub(super) file_service: RwLock<Option<Arc<rightkit_agent_coding_tools::FileService>>>,
}

impl RunChangeStore {
    /// Bind exact engine-owned authority. First binding wins for process-wide
    /// routes; later engines adopt this same authority before execution.
    pub(crate) fn bind_file_service(
        &self,
        candidate: Arc<rightkit_agent_coding_tools::FileService>,
    ) -> Arc<rightkit_agent_coding_tools::FileService> {
        let mut bound = self.file_service.write().unwrap_or_else(|e| e.into_inner());
        bound.get_or_insert(candidate).clone()
    }
}

/// Who started each sub-agent, so a sub-agent's changes can be offered to the chat that
/// started it. Filled when a sub-agent session is created; the facts a review needs later are
/// copied onto each entry, so nothing here has to survive a restart.
pub(super) struct SubagentParent {
    pub(super) for_session: String,
    pub(super) role: String,
    pub(super) parent_workspace: String,
}

pub(super) fn subagent_parents() -> &'static std::sync::Mutex<HashMap<String, SubagentParent>> {
    static PARENTS: OnceLock<std::sync::Mutex<HashMap<String, SubagentParent>>> = OnceLock::new();
    PARENTS.get_or_init(Default::default)
}

/// Record that `child` is a sub-agent started (directly or through other sub-agents) by
/// `parent`, which works in `parent_workspace`. A nested sub-agent's changes are offered to
/// the top-level chat, the one a person reviews.
pub(crate) fn register_subagent_parent(
    child: &str,
    parent: &str,
    role: &str,
    parent_workspace: &str,
) {
    let mut parents = subagent_parents().lock().unwrap_or_else(|e| e.into_inner());
    let (for_session, parent_workspace) = match parents.get(parent) {
        Some(above) => (above.for_session.clone(), above.parent_workspace.clone()),
        None => (parent.to_string(), parent_workspace.to_string()),
    };
    parents.insert(
        child.to_string(),
        SubagentParent {
            for_session,
            role: role.to_string(),
            parent_workspace,
        },
    );
}

/// The proposal tag for a change made by `session_id` in `workspace_root`, or `None` when the
/// session is not a sub-agent.
pub(super) fn proposal_for(session_id: &str, workspace_root: &str) -> Option<Proposal> {
    let parents = subagent_parents().lock().unwrap_or_else(|e| e.into_inner());
    let parent = parents.get(session_id)?;
    Some(new_proposal(
        &parent.for_session,
        session_id,
        &parent.role,
        &parent.parent_workspace,
        workspace_root,
    ))
}

pub(super) fn new_proposal(
    for_session: &str,
    by_session: &str,
    role: &str,
    parent_workspace: &str,
    workspace_root: &str,
) -> Proposal {
    let same_folder = match (
        canonical_workspace_root(parent_workspace),
        canonical_workspace_root(workspace_root),
    ) {
        (Ok(parent), Ok(own)) => parent == own,
        _ => parent_workspace == workspace_root,
    };
    Proposal {
        for_session: for_session.to_string(),
        by_session: by_session.to_string(),
        by_role: (!role.is_empty()).then(|| role.to_string()),
        state: ProposalState::Proposed,
        applied: same_folder,
        source_root: (!same_folder).then(|| workspace_root.to_string()),
        decided_at: None,
        kept_hunks: 0,
    }
}

/// The session a run key or session id names.
pub(super) fn session_of(
    run_or_session: &str,
    records: &BTreeMap<String, RunChangeRecord>,
) -> String {
    if records.contains_key(run_or_session) {
        if let Some((session, _)) = run_or_session.rsplit_once("--") {
            return session.to_string();
        }
    }
    run_or_session.to_string()
}

/// Sub-agent changes offered to `session`, with the record each lives in. Reverted ones are
/// left out, as elsewhere.
pub(super) fn proposals_for_session(
    records: &BTreeMap<String, RunChangeRecord>,
    session: &str,
) -> Vec<(String, ChangeEntry)> {
    let mut out: Vec<(String, ChangeEntry)> = records
        .iter()
        .flat_map(|(key, record)| {
            record
                .entries
                .values()
                .filter(|entry| {
                    entry
                        .proposal
                        .as_ref()
                        .is_some_and(|proposal| proposal.for_session == session)
                })
                .map(move |entry| (key.clone(), entry.clone()))
        })
        .collect();
    out.sort_by(|a, b| a.1.captured_at.cmp(&b.1.captured_at));
    out
}

/// One entry by mutation id: in the session's own latest run, or among the sub-agent changes
/// offered to it. Returns the record key it lives under.
pub(super) fn find_entry(
    records: &BTreeMap<String, RunChangeRecord>,
    run_or_session: &str,
    mutation_id: &str,
) -> Option<(String, ChangeEntry)> {
    if let Some(key) = resolve_run_key(records, run_or_session) {
        if let Some(entry) = records.get(&key).and_then(|r| r.entries.get(mutation_id)) {
            return Some((key, entry.clone()));
        }
    }
    let session = session_of(run_or_session, records);
    proposals_for_session(records, &session)
        .into_iter()
        .find(|(_, entry)| entry.mutation_id == mutation_id)
}

/// Whether a record key (`<session>--<n>`) belongs to `session_id`. A plain prefix test also
/// matched the runs of any session whose id merely starts with `<session_id>--`, so one
/// session's review, undo and deletion could reach another's changes.
pub(super) fn run_key_is_of_session(key: &str, session_id: &str) -> bool {
    key.rsplit_once("--")
        .is_some_and(|(session, _)| session == session_id)
}

/// Whether `incoming` is a later edit of the file `existing` already records. Renames are
/// left alone: their entry is about two paths.
pub(super) fn is_repeat_edit(existing: &ChangeEntry, incoming: &ChangeEntry) -> bool {
    existing.mutation_id != incoming.mutation_id
        && existing.path == incoming.path
        && existing.workspace_root == incoming.workspace_root
        && existing.classification != ChangeClassification::Renamed
        && incoming.classification != ChangeClassification::Renamed
}

/// One entry for a file edited more than once in a run: the newest observed state (diff, counts,
/// fingerprint, size) under the first edit's identity. The first edit's undo body is the file
/// as it was before the run touched it, so undo restores that, not the state between two edits;
/// its expected fingerprint moves to the file's current state so the undo is not refused as a
/// conflict. A file the run created stays "created" however often it was edited afterwards.
pub(super) fn merge_repeat_edit(existing: &ChangeEntry, incoming: ChangeEntry) -> ChangeEntry {
    let mut merged = incoming;
    merged.mutation_id = existing.mutation_id.clone();
    if existing.stage != ChangeStage::Reverted {
        merged.stage = existing.stage;
    }
    merged.anchor_offset = existing.anchor_offset;
    if existing.classification == ChangeClassification::Untracked
        && merged.classification == ChangeClassification::Tracked
    {
        merged.classification = ChangeClassification::Untracked;
    }
    merged.undo = existing.undo.clone().map(|mut undo| {
        if let Some(latest) = merged.undo.as_ref() {
            undo.fingerprint = latest.fingerprint.clone();
        }
        undo
    });
    merged
}

/// The record key a client's `run_id` names: the exact key when it exists, otherwise the latest
/// run of the session it names (runs are keyed `<session>--<n>`, and the desktop asks with the
/// session id). Inventory and summary always resolved this way; diff-body, undo and revise looked
/// the id up exactly, so the review pane listed a changed file and then showed no diff for it.
pub(super) fn resolve_run_key(
    records: &BTreeMap<String, RunChangeRecord>,
    run_id: &str,
) -> Option<String> {
    if records.contains_key(run_id) {
        return Some(run_id.to_string());
    }
    records
        .iter()
        .filter(|(key, _)| run_key_is_of_session(key, run_id))
        .max_by_key(|(_, value)| (&value.last_capture_at, value.entries.len()))
        .map(|(key, _)| key.clone())
}

impl RunChangeStore {
    pub fn open(root: impl Into<PathBuf>) -> std::io::Result<Arc<Self>> {
        let root = root.into();
        rightkit_fs::ensure_private_dir(&root).map_err(std::io::Error::other)?;
        let mut loaded = Records::default();
        for entry in std::fs::read_dir(&root)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("bin") {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                loaded.name(stem.to_string());
            }
        }
        Ok(Arc::new(Self {
            root,
            inner: RwLock::new(loaded),
            file_service: RwLock::new(None),
        }))
    }

    /// The records, those `run_or_session` names (a run, or every run of a session) read in.
    fn known(&self, run_or_session: &str) -> RwLockWriteGuard<'_, Records> {
        let mut records = self.inner.write().expect("run_changes lock poisoned");
        records.read_named(&self.root, |key| {
            key == run_or_session || run_key_is_of_session(key, run_or_session)
        });
        records
    }

    /// The records with the bodies of everything `run_or_session` names in memory: its run, and
    /// with `proposals` the runs of its sub-agents that offer it changes.
    fn loaded(&self, run_or_session: &str, proposals: bool) -> RwLockWriteGuard<'_, Records> {
        let mut records = self.known(run_or_session);
        let mut wanted: Vec<String> = resolve_run_key(&records, run_or_session)
            .into_iter()
            .collect();
        if proposals {
            // Any run may be a sub-agent's that offers this session changes.
            records.read_named(&self.root, |_| true);
            let session = session_of(run_or_session, &records);
            for (key, record) in records.iter() {
                let offers = record.entries.values().any(|entry| {
                    entry
                        .proposal
                        .as_ref()
                        .is_some_and(|proposal| proposal.for_session == session)
                });
                if offers && !wanted.contains(key) {
                    wanted.push(key.clone());
                }
            }
        }
        records.load(&self.root, &wanted);
        records
    }

    pub fn record_checked(
        &self,
        run_id: &str,
        capture: CaptureSnapshotRequest,
    ) -> Result<CaptureSnapshotResponse, String> {
        self.record_inner(run_id, capture, false)
    }

    /// Capture the immutable pre-effect baseline for a run. This is separate
    /// from post-effect entry recording so the first mutation cannot taint the
    /// baseline it is later compared against.
    pub fn begin_run(
        &self,
        run_id: &str,
        workspace_root: &str,
    ) -> std::io::Result<GitBaselineSummary> {
        validate_storage_id(run_id).map_err(std::io::Error::other)?;
        let canonical_root =
            canonical_workspace_root(workspace_root).map_err(std::io::Error::other)?;
        let workspace_root = canonical_root.to_string_lossy();
        let baseline = git_baseline(&workspace_root);
        let mut records = self.loaded(run_id, false);
        let mut next = records.get(run_id).cloned().unwrap_or_default();
        if next.last_capture_at.is_empty() {
            next.git_baseline = baseline.clone();
            next.last_capture_at = now_iso();
        }
        let captured = next.git_baseline.clone();
        records.insert(run_id.to_string(), next);
        records.save(&self.root, run_id)?;
        Ok(captured)
    }

    pub(super) fn record_after_begin(
        &self,
        run_id: &str,
        capture: CaptureSnapshotRequest,
    ) -> Result<CaptureSnapshotResponse, String> {
        self.record_inner(run_id, capture, true)
    }

    pub(super) fn record_inner(
        &self,
        run_id: &str,
        mut capture: CaptureSnapshotRequest,
        preserve_pre_effect_baseline: bool,
    ) -> Result<CaptureSnapshotResponse, String> {
        validate_storage_id(run_id)?;
        if capture.run_id.is_empty() {
            capture.run_id = run_id.to_string();
        }
        if capture.run_id != run_id {
            return Err("capture run id does not match route/store key".to_string());
        }
        let canonical_root = canonical_workspace_root(&capture.workspace_root)?;
        for incoming in &capture.entries {
            validate_capture_entry(&canonical_root, incoming)?;
        }
        let workspace_root = canonical_root.to_string_lossy().into_owned();
        // Three git processes, so only for a capture that uses it: an edit inside a run keeps the
        // baseline the run began with.
        let begun = preserve_pre_effect_baseline
            && self
                .known(run_id)
                .get(run_id)
                .is_some_and(|run| !run.last_capture_at.is_empty());
        let baseline = if begun && capture.expected_index_fingerprint.is_none() {
            GitBaselineSummary::default()
        } else {
            git_baseline(&workspace_root)
        };
        if let Some(expected) = capture.expected_index_fingerprint.as_ref() {
            if baseline
                .index_fingerprint
                .as_ref()
                .is_none_or(|actual| expected != actual)
            {
                return Ok(CaptureSnapshotResponse {
                    run_id: run_id.to_string(),
                    stored: 0,
                    truncated: false,
                    git: baseline,
                });
            }
        }

        let mut record = self.loaded(run_id, false);
        let mut entry = record.get(run_id).cloned().unwrap_or_default();
        let mut truncated = entry.truncated;
        let mut stored = 0;
        for incoming in capture.entries {
            if entry.entries.len() >= MAX_ENTRIES_PER_RUN {
                truncated = true;
                break;
            }
            let classified = ensure_classification(&workspace_root, &incoming);
            // A second edit of a file in the same run updates that file's entry; it does not
            // add another. The captured diff is the file's whole diff at that moment, so two
            // entries for one path listed the file twice, counted its lines twice, and the
            // review pane (which asks by path) showed the older diff.
            let earlier = entry
                .entries
                .iter()
                .find(|(_, existing)| is_repeat_edit(existing, &classified))
                .map(|(key, _)| key.clone());
            match earlier {
                Some(key) => {
                    if let Some(existing) = entry.entries.get_mut(&key) {
                        *existing = merge_repeat_edit(existing, classified);
                    }
                }
                None => {
                    entry
                        .entries
                        .insert(incoming.mutation_id.clone(), classified);
                }
            }
            stored += 1;
        }
        entry.truncated = truncated;
        if !preserve_pre_effect_baseline {
            entry.git_baseline = baseline;
        } else if entry.last_capture_at.is_empty() {
            // Unless the run was forgotten since it was looked up, `baseline` was read above.
            entry.git_baseline = if begun {
                git_baseline(&workspace_root)
            } else {
                baseline
            };
        }
        entry.last_capture_at = now_iso();
        let captured_baseline = entry.git_baseline.clone();
        record.insert(run_id.to_string(), entry);
        record
            .save(&self.root, run_id)
            .map_err(|error| error.to_string())?;
        Ok(CaptureSnapshotResponse {
            run_id: run_id.to_string(),
            stored,
            truncated,
            git: captured_baseline,
        })
    }

    pub fn inventory(
        &self,
        run_id: &str,
        request: InventoryRequest,
    ) -> Option<RunChangesInventory> {
        let record = self.loaded(run_id, true);
        let own = record.get_key_value(run_id).or_else(|| {
            record
                .iter()
                .filter(|(key, _)| run_key_is_of_session(key, run_id))
                .max_by_key(|(_, value)| (&value.last_capture_at, value.entries.len()))
        });
        // Changes its sub-agents made are part of what this chat has to review. They live in
        // the sub-agents' own run records and carry a `proposal` tag. A chat that only
        // delegated has no record of its own and still has a review list.
        let session = match own {
            Some((key, _)) => session_of(key, &record),
            None => run_id.to_string(),
        };
        let proposals = proposals_for_session(&record, &session);
        if own.is_none() && proposals.is_empty() {
            return None;
        }
        let empty = RunChangeRecord::default();
        let (resolved_run_id, rec) = match own {
            Some((key, rec)) => (key.clone(), rec),
            None => (run_id.to_string(), &empty),
        };
        let mut entries: Vec<ChangeEntry> = match request.path.as_ref() {
            Some(p) => rec
                .entries
                .values()
                .filter(|e| &e.path == p)
                .cloned()
                .collect(),
            None => rec.entries.values().cloned().collect(),
        };
        for (_, proposed) in proposals {
            let wanted = request.path.as_ref().is_none_or(|p| &proposed.path == p);
            if wanted
                && !entries
                    .iter()
                    .any(|e| e.mutation_id == proposed.mutation_id)
            {
                entries.push(proposed);
            }
        }
        let max = request.max_diff_bytes.unwrap_or(MAX_DIFF_BYTES);
        let clipped: Vec<ChangeEntry> = entries
            .into_iter()
            .map(|mut e| {
                if truncate_diff_to_cap(&mut e.diff, max) {
                    e.truncated = true;
                }
                e
            })
            .collect();
        Some(RunChangesInventory {
            run_id: resolved_run_id,
            workspace_root: request.workspace_root,
            entries: clipped,
            truncated: rec.truncated,
            git: rec.git_baseline.clone(),
            last_capture_at: rec.last_capture_at.clone(),
        })
    }

    pub fn summary(&self, run_id: &str, workspace_root: &str) -> Option<RunChangesSummary> {
        let record = self.known(run_id);
        let (resolved_run_id, rec) = record.get_key_value(run_id).or_else(|| {
            record
                .iter()
                .filter(|(key, _)| run_key_is_of_session(key, run_id))
                .max_by_key(|(_, value)| (&value.last_capture_at, value.entries.len()))
        })?;
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for entry in rec.entries.values() {
            let key = format!("{:?}", entry.classification).to_snake_case();
            *counts.entry(key).or_default() += 1;
        }
        let mut sorted_paths: Vec<String> = rec.entries.values().map(|e| e.path.clone()).collect();
        sorted_paths.sort();
        let first_paths = sorted_paths.into_iter().take(8).collect();
        Some(RunChangesSummary {
            run_id: resolved_run_id.clone(),
            workspace_root: workspace_root.to_string(),
            entry_count: rec.entries.len(),
            truncated: rec.truncated,
            counts_by_classification: counts,
            first_paths,
            last_capture_at: rec.last_capture_at.clone(),
            git: rec.git_baseline.clone(),
        })
    }

    /// Delete every run record captured by `session_id` (runs are named `<session>--<n>`), in
    /// memory and on disk. Returns how many run records were removed. Deleting a session removes
    /// its files (storage rule 35).
    pub(crate) fn forget_session(&self, session_id: &str) -> usize {
        let mut records = self.known(session_id);
        let doomed: Vec<String> = records
            .keys()
            .filter(|run_id| run_key_is_of_session(run_id, session_id))
            .cloned()
            .collect();
        for run_id in &doomed {
            records.forget(run_id);
            let path = self.root.join(format!("{run_id}.bin"));
            if let Err(error) = std::fs::remove_file(&path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(file = %path.display(), %error, "run-change record of a deleted session could not be removed");
                }
            }
        }
        drop(records);
        subagent_parents()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|child, parent| child != session_id && parent.for_session != session_id);
        doomed.len()
    }

    /// Not-yet-reverted entries captured by `session_id`'s runs at or after
    /// `since` (an ISO timestamp), newest first, as `(run_id, entry)`. This is
    /// the rewind-to-message input: each entry is then undone through
    /// [`Self::undo`] so EFF-008 fingerprint guards still refuse to overwrite
    /// newer bytes. The entries of older runs come without their diff and undo body.
    pub fn session_entries_since(
        &self,
        session_id: &str,
        since: &str,
    ) -> Vec<(String, ChangeEntry)> {
        let record = self.known(session_id);
        let mut out: Vec<(String, ChangeEntry)> = record
            .iter()
            .filter(|(run_id, _)| run_key_is_of_session(run_id, session_id))
            .flat_map(|(run_id, rec)| {
                rec.entries
                    .values()
                    .filter(|entry| {
                        entry.stage != ChangeStage::Reverted && entry.captured_at.as_str() >= since
                    })
                    .map(move |entry| (run_id.clone(), entry.clone()))
            })
            .collect();
        out.sort_by(|a, b| b.1.captured_at.cmp(&a.1.captured_at));
        out
    }

    pub fn undo(&self, _run_id: &str, request: UndoRequest) -> UndoResponse {
        let record = self.loaded(&request.run_id, true);
        let (run_key, entry) = match find_entry(&record, &request.run_id, &request.mutation_id) {
            Some(found) => found,
            None => {
                return UndoResponse {
                    mutation_id: request.mutation_id,
                    path: String::new(),
                    applied: false,
                    new_fingerprint: String::new(),
                    conflict_reason: Some("unknown mutation id".to_string()),
                };
            }
        };
        drop(record);

        let stored_root = match canonical_workspace_root(&entry.workspace_root) {
            Ok(root) => root,
            Err(reason) => return undo_conflict(&entry, reason),
        };
        let requested_root = match canonical_workspace_root(&request.workspace_root) {
            Ok(root) => root,
            Err(reason) => return undo_conflict(&entry, reason),
        };
        if requested_root != stored_root {
            return undo_conflict(
                &entry,
                "undo workspace does not match the captured workspace".to_string(),
            );
        }
        let live_path = match resolve_relative_within(&stored_root, &entry.path) {
            Ok(path) => path,
            Err(reason) => return undo_conflict(&entry, reason),
        };
        let live_fingerprint = fingerprint_path(&live_path);
        match live_fingerprint {
            Some(actual) if actual != request.observed_fingerprint => {
                return UndoResponse {
                    mutation_id: entry.mutation_id.clone(),
                    path: entry.path.clone(),
                    applied: false,
                    new_fingerprint: String::new(),
                    conflict_reason: Some(format!(
                        "fingerprint mismatch: client observed {} but live file is {}",
                        short_hex(&request.observed_fingerprint),
                        short_hex(&actual),
                    )),
                };
            }
            _ => {}
        }
        let undo = match entry.undo.as_ref() {
            Some(u) => u,
            None => {
                return UndoResponse {
                    mutation_id: entry.mutation_id.clone(),
                    path: entry.path.clone(),
                    applied: false,
                    new_fingerprint: String::new(),
                    conflict_reason: Some("entry has no undo body".to_string()),
                };
            }
        };

        let files = self
            .file_service
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let outcome = match files {
            Some(files) => apply_undo_with_service(files.as_ref(), &stored_root, &entry, undo),
            None => Err("undo mutation authority is not bound to host engine".to_string()),
        };
        if let Err(reason) = outcome {
            return UndoResponse {
                mutation_id: entry.mutation_id.clone(),
                path: entry.path.clone(),
                applied: false,
                new_fingerprint: String::new(),
                conflict_reason: Some(reason),
            };
        }
        let new_fingerprint = fingerprint_path(&live_path).unwrap_or_default();
        let mut record = self.loaded(&run_key, false);
        if let Some(rec) = record.get_mut(&run_key) {
            if let Some(e) = rec.entries.get_mut(&entry.mutation_id) {
                e.stage = ChangeStage::Reverted;
            }
            if let Err(error) = record.save(&self.root, &run_key) {
                tracing::error!(run_id = %run_key, %error, "persisting reverted run-change state failed");
            }
        }
        UndoResponse {
            mutation_id: entry.mutation_id.clone(),
            path: entry.path.clone(),
            applied: true,
            new_fingerprint,
            conflict_reason: None,
        }
    }

    /// Keep or discard a sub-agent's change.
    ///
    /// - Keep, change already in the project's files: it is marked kept.
    /// - Keep, change held in the sub-agent's worktree: the file is brought into the project
    ///   through the file service, unless the project's copy changed since the sub-agent
    ///   branched; an undo body is recorded so it can still be taken back.
    /// - Discard, change already in the project's files: it is undone (same checks as undo).
    /// - Discard, change held in the worktree: it is marked discarded; the project was never
    ///   touched.
    pub fn decide_proposal(&self, request: ProposalDecisionRequest) -> ProposalDecisionResponse {
        let found = {
            let record = self.loaded(&request.run_id, true);
            find_entry(&record, &request.run_id, &request.mutation_id)
        };
        let refuse = |entry: Option<&ChangeEntry>, reason: &str| ProposalDecisionResponse {
            mutation_id: request.mutation_id.clone(),
            path: entry.map(|e| e.path.clone()).unwrap_or_default(),
            state: entry
                .and_then(|e| e.proposal.as_ref())
                .map(|p| p.state)
                .unwrap_or(ProposalState::Proposed),
            applied: entry
                .and_then(|e| e.proposal.as_ref())
                .is_some_and(|p| p.applied),
            conflict_reason: Some(reason.to_string()),
        };
        let Some((record_key, entry)) = found else {
            return refuse(None, "That change is not in this chat's review list.");
        };
        let Some(proposal) = entry.proposal.clone() else {
            return refuse(
                Some(&entry),
                "That change was made by this chat itself, not proposed by a sub-agent.",
            );
        };
        if proposal.state != ProposalState::Proposed {
            return refuse(Some(&entry), "That change has already been decided.");
        }
        let keep = match request.action.as_str() {
            "keep" => true,
            "discard" => false,
            _ => return refuse(Some(&entry), "The action must be keep or discard."),
        };

        let mut updated = entry.clone();
        let mut next = proposal.clone();
        next.decided_at = Some(now_iso());
        match (keep, proposal.applied) {
            (true, true) => next.state = ProposalState::Kept,
            (false, false) => next.state = ProposalState::Discarded,
            (false, true) => {
                let Some(observed) = request.observed_fingerprint.clone() else {
                    return refuse(Some(&entry), "Send the file's fingerprint to discard a change that is already in the project.");
                };
                let undone = self.undo(
                    &request.run_id,
                    UndoRequest {
                        run_id: request.run_id.clone(),
                        workspace_root: request.workspace_root.clone(),
                        mutation_id: request.mutation_id.clone(),
                        observed_fingerprint: observed,
                    },
                );
                if !undone.applied {
                    let reason = undone
                        .conflict_reason
                        .unwrap_or_else(|| "The change could not be undone.".to_string());
                    return refuse(Some(&entry), &reason);
                }
                updated.stage = ChangeStage::Reverted;
                next.state = ProposalState::Discarded;
                next.applied = false;
            }
            (true, false) => {
                let project_root = match canonical_workspace_root(&request.workspace_root) {
                    Ok(root) => root,
                    Err(reason) => return refuse(Some(&entry), &reason),
                };
                let Some(source_root) = proposal.source_root.as_deref() else {
                    return refuse(
                        Some(&entry),
                        "The sub-agent's copy of this change is not recorded.",
                    );
                };
                let source_root = match canonical_workspace_root(source_root) {
                    Ok(root) => root,
                    Err(_) => {
                        return refuse(Some(&entry), "The sub-agent's worktree no longer exists, so its change cannot be brought in.")
                    }
                };
                let files = self
                    .file_service
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let Some(files) = files else {
                    return refuse(
                        Some(&entry),
                        "The engine that owns this project's files is not running.",
                    );
                };
                match apply_held_change(files.as_ref(), &project_root, &source_root, &entry) {
                    Ok(applied) => {
                        updated.workspace_root = project_root.to_string_lossy().into_owned();
                        updated.undo = applied.undo;
                        updated.fingerprint = applied.fingerprint;
                        updated.stage = ChangeStage::Unstaged;
                        next.state = ProposalState::Kept;
                        next.applied = true;
                    }
                    Err(reason) => return refuse(Some(&entry), &reason),
                }
            }
        }
        updated.proposal = Some(next.clone());

        let mut record = self.loaded(&record_key, false);
        if let Some(rec) = record.get_mut(&record_key) {
            rec.entries
                .insert(updated.mutation_id.clone(), updated.clone());
            if let Err(error) = record.save(&self.root, &record_key) {
                tracing::error!(run_id = %record_key, %error, "persisting a proposal decision failed");
            }
        }
        ProposalDecisionResponse {
            mutation_id: updated.mutation_id,
            path: updated.path,
            state: next.state,
            applied: next.applied,
            conflict_reason: None,
        }
    }

    /// Keep or undo one hunk of a file change.
    ///
    /// - Undo, change in the project's files: just that hunk is taken out of the working file,
    ///   through the file service, when the file still has the hunk's lines as the change left
    ///   them (anywhere else in the file is free to differ). Otherwise 409 and nothing is written.
    /// - Keep, change held in a sub-agent's worktree: just that hunk is applied to the project's
    ///   file, when the file has the lines the hunk starts from. The other hunks stay proposed;
    ///   the change is decided when none are left (kept if any hunk was kept).
    /// - Undo, change held in a worktree: the hunk is dropped; the project is never touched.
    /// - Keep, change already in the project's files: nothing to do.
    pub fn decide_hunk(&self, request: HunkDecisionRequest) -> (StatusCode, HunkDecisionResponse) {
        use rightkit_agent_coding_tools::file_service::{ExpectedPreimage, MutationIntent};

        let found = {
            let record = self.loaded(&request.run_id, true);
            request
                .mutation_id
                .as_deref()
                .and_then(|id| find_entry(&record, &request.run_id, id))
                .or_else(|| {
                    if request.mutation_id.is_some() {
                        return None;
                    }
                    resolve_run_key(&record, &request.run_id)
                        .and_then(|key| {
                            record
                                .get(&key)
                                .and_then(|r| r.entries.values().find(|e| e.path == request.path))
                                .map(|entry| (key, entry.clone()))
                        })
                        .or_else(|| {
                            let session = session_of(&request.run_id, &record);
                            proposals_for_session(&record, &session)
                                .into_iter()
                                .find(|(_, e)| e.path == request.path)
                        })
                })
        };
        let reply = |status: StatusCode,
                     entry: Option<&ChangeEntry>,
                     applied: bool,
                     remaining: usize,
                     fingerprint: String,
                     reason: Option<&str>| {
            (
                status,
                HunkDecisionResponse {
                    mutation_id: entry
                        .map(|e| e.mutation_id.clone())
                        .or_else(|| request.mutation_id.clone())
                        .unwrap_or_default(),
                    path: entry
                        .map(|e| e.path.clone())
                        .unwrap_or_else(|| request.path.clone()),
                    hunk_id: request.hunk_id.clone(),
                    action: request.action.clone(),
                    applied,
                    remaining_hunks: remaining,
                    state: entry.and_then(|e| e.proposal.as_ref()).map(|p| p.state),
                    new_fingerprint: fingerprint,
                    conflict_reason: reason.map(str::to_string),
                },
            )
        };
        let refuse = |status: StatusCode, entry: Option<&ChangeEntry>, reason: &str| {
            let remaining = entry.map(|e| split_hunks(&e.diff).1.len()).unwrap_or(0);
            reply(status, entry, false, remaining, String::new(), Some(reason))
        };

        let keep = match request.action.as_str() {
            "keep" => true,
            "undo" => false,
            _ => {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    None,
                    "The action must be keep or undo.",
                )
            }
        };
        let Some((record_key, entry)) = found else {
            return refuse(
                StatusCode::NOT_FOUND,
                None,
                "That change is not in this chat's review list.",
            );
        };
        if entry.path != request.path {
            return refuse(
                StatusCode::NOT_FOUND,
                Some(&entry),
                "That change is for a different file.",
            );
        }
        if entry.classification != ChangeClassification::Tracked {
            return refuse(StatusCode::CONFLICT, Some(&entry), "Single parts can be kept or undone in an edited file; use the whole-file action for this change.");
        }
        if entry.stage == ChangeStage::Reverted {
            return refuse(
                StatusCode::CONFLICT,
                Some(&entry),
                "That change was already undone.",
            );
        }
        if entry.truncated {
            return refuse(
                StatusCode::CONFLICT,
                Some(&entry),
                "This diff was truncated at the storage limit; use the whole-file action instead of single-hunk apply.",
            );
        }
        let proposal = entry.proposal.clone();
        if proposal
            .as_ref()
            .is_some_and(|p| p.state != ProposalState::Proposed)
        {
            return refuse(
                StatusCode::CONFLICT,
                Some(&entry),
                "That change has already been decided.",
            );
        }
        let (header, hunks) = split_hunks(&entry.diff);
        let Some(index) = find_hunk(&hunks, &request.hunk_id) else {
            return refuse(
                StatusCode::NOT_FOUND,
                Some(&entry),
                "That part of the change is no longer in the diff.",
            );
        };
        let held = proposal.as_ref().is_some_and(|p| !p.applied);
        if keep && !held {
            let fingerprint = canonical_workspace_root(&entry.workspace_root)
                .ok()
                .and_then(|root| resolve_relative_within(&root, &entry.path).ok())
                .and_then(|path| fingerprint_path(&path))
                .unwrap_or_default();
            return reply(
                StatusCode::OK,
                Some(&entry),
                false,
                hunks.len(),
                fingerprint,
                None,
            );
        }

        let mut updated = entry.clone();
        let mut next = proposal.clone();
        let mut applied = false;
        let mut new_fingerprint = String::new();
        let mut project_root: Option<PathBuf> = None;
        let write_through = |root: &Path| -> Result<(PathBuf, Option<String>, String), String> {
            let files = self
                .file_service
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .ok_or_else(|| {
                    "The engine that owns this project's files is not running.".to_string()
                })?;
            let path = resolve_relative_within(root, &entry.path)?;
            // Observe the file first, then read it: a write that lands in between is refused by
            // the file service rather than overwritten.
            let expected = match files
                .observe_preimage(&path)
                .map_err(|error| error.to_string())?
            {
                ExpectedPreimage::Revision(expected) => expected,
                ExpectedPreimage::Missing => {
                    return Err(format!("'{}' is no longer in the project.", entry.path))
                }
            };
            let text = std::fs::read_to_string(&path)
                .map_err(|_| format!("'{}' could not be read as text.", entry.path))?;
            let changed = swap_hunk(&text, &hunks[index], keep)?;
            files
                .apply_byte_intent(MutationIntent::restore(&path, expected), changed.as_bytes())
                .map_err(|error| error.to_string())?;
            Ok((path, Some(text), changed))
        };

        let (new_diff, new_truncated, additions, deletions) = if held {
            if keep {
                let root = match canonical_workspace_root(&request.workspace_root) {
                    Ok(root) => root,
                    Err(reason) => return refuse(StatusCode::CONFLICT, Some(&entry), &reason),
                };
                let (path, before, _) = match write_through(&root) {
                    Ok(done) => done,
                    Err(reason) => return refuse(StatusCode::CONFLICT, Some(&entry), &reason),
                };
                applied = true;
                new_fingerprint = fingerprint_path(&path).unwrap_or_default();
                updated.fingerprint = new_fingerprint.clone();
                let first = next.as_ref().is_some_and(|p| p.kept_hunks == 0);
                if first {
                    // What the project had before the first kept hunk, for the whole-file undo.
                    updated.undo = before
                        .filter(|text| text.len() <= MAX_UNDO_BYTES as usize)
                        .filter(|text| !looks_like_secret(&path, text.as_bytes()))
                        .map(|body| UndoBody {
                            fingerprint: new_fingerprint.clone(),
                            body,
                            note: "restore the project's copy from before the proposal was kept"
                                .to_string(),
                        });
                } else if let Some(undo) = updated.undo.as_mut() {
                    undo.fingerprint = new_fingerprint.clone();
                }
                if let Some(p) = next.as_mut() {
                    p.kept_hunks += 1;
                }
                project_root = Some(root);
            }
            // Undo of a held hunk: dropped from the list; the project was never touched.
            let mut remaining_diff = diff_without_hunk(&header, &hunks, index);
            let (adds, dels) = diff_counts(&remaining_diff);
            let truncated = truncate_diff_to_cap(&mut remaining_diff, MAX_DIFF_BYTES);
            (remaining_diff, truncated, adds, dels)
        } else {
            let stored_root = match canonical_workspace_root(&entry.workspace_root) {
                Ok(root) => root,
                Err(reason) => return refuse(StatusCode::CONFLICT, Some(&entry), &reason),
            };
            match canonical_workspace_root(&request.workspace_root) {
                Ok(requested) if requested == stored_root => {}
                Ok(_) => {
                    return refuse(
                        StatusCode::CONFLICT,
                        Some(&entry),
                        "undo workspace does not match the captured workspace",
                    )
                }
                Err(reason) => return refuse(StatusCode::CONFLICT, Some(&entry), &reason),
            }
            let live = resolve_relative_within(&stored_root, &entry.path).ok();
            let before_fingerprint = live.as_deref().and_then(fingerprint_path);
            let (path, _, _) = match write_through(&stored_root) {
                Ok(done) => done,
                Err(reason) => return refuse(StatusCode::CONFLICT, Some(&entry), &reason),
            };
            applied = true;
            new_fingerprint = fingerprint_path(&path).unwrap_or_default();
            // Only when the file was exactly as the agent left it before this call: otherwise a
            // hand edit elsewhere in it must keep blocking the whole-file undo.
            if !entry.fingerprint.is_empty()
                && before_fingerprint.as_deref() == Some(entry.fingerprint.as_str())
            {
                updated.fingerprint = new_fingerprint.clone();
                if let Some(undo) = updated.undo.as_mut() {
                    undo.fingerprint = new_fingerprint.clone();
                }
            }
            updated.size_bytes = std::fs::metadata(&path)
                .map(|m| m.len())
                .unwrap_or(updated.size_bytes);
            let observed = observed_diff(
                &stored_root.to_string_lossy(),
                &entry.path,
                ChangeClassification::Tracked,
            );
            (
                observed.diff,
                observed.truncated,
                observed.additions,
                observed.deletions,
            )
        };
        let remaining = split_hunks(&new_diff).1.len();
        updated.diff = new_diff;
        updated.truncated = new_truncated;
        updated.additions = additions;
        updated.deletions = deletions;
        if remaining == 0 {
            match next.as_mut() {
                Some(p) if held && p.kept_hunks > 0 => {
                    p.state = ProposalState::Kept;
                    p.applied = true;
                    p.decided_at = Some(now_iso());
                    if let Some(root) = project_root.as_ref() {
                        updated.workspace_root = root.to_string_lossy().into_owned();
                    }
                    updated.stage = ChangeStage::Unstaged;
                }
                Some(p) => {
                    p.state = ProposalState::Discarded;
                    p.applied = false;
                    p.decided_at = Some(now_iso());
                    updated.stage = ChangeStage::Reverted;
                }
                None => updated.stage = ChangeStage::Reverted,
            }
        }
        updated.proposal = next;

        let mut record = self.loaded(&record_key, false);
        if let Some(rec) = record.get_mut(&record_key) {
            rec.entries
                .insert(updated.mutation_id.clone(), updated.clone());
            if let Err(error) = record.save(&self.root, &record_key) {
                tracing::error!(run_id = %record_key, %error, "persisting a hunk decision failed");
            }
        }
        reply(
            StatusCode::OK,
            Some(&updated),
            applied,
            remaining,
            new_fingerprint,
            None,
        )
    }

    pub fn revise(&self, run_id: &str, request: RevisionUpdateRequest) -> RevisionUpdateResponse {
        // The file is read and hashed before the store lock is taken, so a large file
        // does not hold every other run-changes call.
        let expected_fingerprint = {
            let record = self.known(run_id);
            let run_key = resolve_run_key(&record, run_id).unwrap_or_else(|| run_id.to_string());
            record
                .get(&run_key)
                .and_then(|rec| rec.entries.get(&request.mutation_id))
                .filter(|entry| entry.path == request.path)
                .map(|entry| entry.fingerprint.clone())
                .filter(|fingerprint| !fingerprint.is_empty())
        };
        let anchor = refresh_anchor(
            &request.workspace_root,
            &request.path,
            request.anchor_offset,
            expected_fingerprint.as_deref(),
        );
        let mut record = self.loaded(run_id, false);
        let run_key = resolve_run_key(&record, run_id).unwrap_or_else(|| run_id.to_string());
        let rec = record.entry(run_key.clone()).or_default();
        let comment_id = format!("cmt-{}", short_hex(&request.body));
        let created_at = now_iso();
        rec.comments.push(RevisionComment {
            comment_id: comment_id.clone(),
            mutation_id: request.mutation_id.clone(),
            path: request.path.clone(),
            anchor_offset: request.anchor_offset,
            anchor_status: anchor,
            kind: request.kind,
            body: request.body,
            author: request.author,
            created_at,
            resolved_at: None,
        });
        if let Some(entry) = rec.entries.get_mut(&request.mutation_id) {
            if entry.path == request.path {
                entry.anchor_status = anchor;
            }
        }
        if let Err(error) = record.save(&self.root, &run_key) {
            tracing::error!(run_id = %run_key, %error, "persisting a review comment failed");
        }
        drop(record);
        RevisionUpdateResponse {
            comment_id,
            anchor_status: anchor,
            stale: anchor != AnchorStatus::Live,
        }
    }

    pub fn diff_body_checked(
        &self,
        request: DiffBodyRequest,
    ) -> Result<DiffBodyResponse, (StatusCode, &'static str, String)> {
        if request.window == Some(0) {
            return Err((
                StatusCode::BAD_REQUEST,
                "invalid_diff_body_window",
                "window must be at least 1".to_string(),
            ));
        }
        let record = self.loaded(&request.run_id, true);
        let by_id = request
            .mutation_id
            .as_deref()
            .and_then(|id| find_entry(&record, &request.run_id, id))
            .map(|(_, entry)| entry);
        let entry = by_id
            .or_else(|| {
                resolve_run_key(&record, &request.run_id)
                    .and_then(|key| record.get(&key))
                    .and_then(|r| r.entries.values().find(|e| e.path == request.path))
                    .cloned()
            })
            .or_else(|| {
                let session = session_of(&request.run_id, &record);
                proposals_for_session(&record, &session)
                    .into_iter()
                    .map(|(_, entry)| entry)
                    .find(|e| e.path == request.path)
            });
        drop(record);
        let entry = match entry {
            Some(e) => e,
            None => {
                return Ok(DiffBodyResponse {
                    path: request.path,
                    rows: Vec::new(),
                    truncated: false,
                    next_cursor: None,
                    hunk_decisions: Vec::new(),
                    hunks: Vec::new(),
                    search: None,
                })
            }
        };
        let rows = split_diff_rows(&entry.diff, request.split);
        let total = rows.len();
        let window = request.window.unwrap_or(256).max(1) as usize;
        let rev = short_hex(&rightkit_fs::digest::sha256_bytes(entry.diff.as_bytes()));
        let cursor = request.cursor.as_deref().unwrap_or("");
        let start: usize = if cursor.is_empty() {
            0
        } else if let Some((cursor_rev, offset_str)) = cursor.split_once(':') {
            if cursor_rev != rev {
                return Err((
                    StatusCode::CONFLICT,
                    "stale_diff_cursor",
                    "diff changed since cursor was issued; restart paging from cursor null"
                        .to_string(),
                ));
            }
            offset_str.parse::<usize>().unwrap_or(0).min(total)
        } else {
            cursor.parse::<usize>().unwrap_or(0).min(total)
        };
        let end = start.saturating_add(window).min(total);
        let slice = rows[start..end].to_vec();
        let next_cursor = if end < total {
            Some(format!("{rev}:{end}"))
        } else {
            None
        };
        let stats = request.search.as_ref().map(|term| {
            let matches = slice
                .iter()
                .filter(|r| r.text.to_lowercase().contains(&term.to_lowercase()))
                .count();
            DiffSearchStats {
                matches,
                cursor: next_cursor.clone(),
                term: term.clone(),
            }
        });
        Ok(DiffBodyResponse {
            path: entry.path,
            rows: slice,
            truncated: entry.truncated,
            next_cursor,
            hunk_decisions: derive_hunk_decisions(&entry.diff, request.split),
            hunks: hunk_infos(&entry.diff),
            search: stats,
        })
    }

    pub fn reset(&self, run_id: &str, workspace_root: &str) -> bool {
        let mut record = self.inner.write().expect("run_changes lock poisoned");
        record.forget(run_id);
        let path = self.root.join(format!("{run_id}.bin"));
        let removed = match std::fs::remove_file(&path) {
            Ok(()) => true,
            Err(_) => false,
        };
        let _ = workspace_root; // workspace root only matters if I2 stores multiple
        removed
    }
}

/// Adapter installed on daemon-owned engines. It turns post-effect typed
/// mutations into durable, filesystem-observed review entries.
#[derive(Clone)]
pub(crate) struct DaemonRunChangesSink {
    pub(super) store: Arc<RunChangeStore>,
}

impl DaemonRunChangesSink {
    pub(crate) fn shared() -> Self {
        Self {
            store: shared_run_changes_store(),
        }
    }
}

impl rightkit_agent_engine_core::RunChangesSink for DaemonRunChangesSink {
    fn begin_run(
        &self,
        _session_id: &str,
        run_id: &str,
        workspace_root: &Path,
    ) -> Result<(), String> {
        let root = workspace_root
            .canonicalize()
            .unwrap_or_else(|_| workspace_root.to_path_buf());
        self.store
            .begin_run(run_id, &root.to_string_lossy())
            .map(|_| ())
            .map_err(|error| format!("capture run baseline: {error}"))
    }

    fn record_mutations(
        &self,
        _session_id: &str,
        run_id: &str,
        workspace_root: &Path,
        tool_call_id: &str,
        mutations: &[rightkit_agent_coding_tools::WorkspaceMutation],
        tool_failed: bool,
    ) -> Result<(), String> {
        let root = workspace_root
            .canonicalize()
            .unwrap_or_else(|_| workspace_root.to_path_buf());
        let workspace = root.to_string_lossy().to_string();
        let mut entries = Vec::with_capacity(mutations.len());
        for (index, mutation) in mutations.iter().enumerate() {
            let path = relative_workspace_path(&root, &mutation.path)?;
            let original_path = match &mutation.kind {
                rightkit_agent_coding_tools::WorkspaceMutationKind::Renamed { from } => {
                    Some(relative_workspace_path(&root, from)?)
                }
                _ => None,
            };
            let observed_classification = match mutation.kind {
                rightkit_agent_coding_tools::WorkspaceMutationKind::Created
                | rightkit_agent_coding_tools::WorkspaceMutationKind::Modified => {
                    if git_path_is_tracked(&workspace, &path) {
                        ChangeClassification::Tracked
                    } else {
                        ChangeClassification::Untracked
                    }
                }
                rightkit_agent_coding_tools::WorkspaceMutationKind::Deleted => {
                    ChangeClassification::Deleted
                }
                rightkit_agent_coding_tools::WorkspaceMutationKind::Renamed { .. } => {
                    ChangeClassification::Renamed
                }
            };
            let classification = observed_classification;
            let outcome = if tool_failed {
                ChangeOutcome::Partial
            } else {
                ChangeOutcome::Complete
            };
            let observed = observed_diff(&workspace, &path, observed_classification);
            let exists = mutation.path.exists();
            let undo = match &mutation.kind {
                rightkit_agent_coding_tools::WorkspaceMutationKind::Created => Some(UndoBody {
                    fingerprint: fingerprint_path(&mutation.path).unwrap_or_default(),
                    body: undo_marker("DELETE"),
                    note: "remove file created by this tool call".to_string(),
                }),
                rightkit_agent_coding_tools::WorkspaceMutationKind::Modified
                | rightkit_agent_coding_tools::WorkspaceMutationKind::Deleted => mutation
                    .previous_content
                    .as_ref()
                    .filter(|content| content.len() <= MAX_UNDO_BYTES as usize)
                    .filter(|content| !looks_like_secret(&mutation.path, content.as_bytes()))
                    .map(|content| UndoBody {
                        fingerprint: fingerprint_path(&mutation.path).unwrap_or_default(),
                        body: content.clone(),
                        note: "restore the exact pre-effect file content".to_string(),
                    }),
                rightkit_agent_coding_tools::WorkspaceMutationKind::Renamed { .. } => {
                    Some(UndoBody {
                        fingerprint: fingerprint_path(&mutation.path).unwrap_or_default(),
                        body: undo_marker("RENAME"),
                        note: "move the renamed file back to its original path".to_string(),
                    })
                }
            };
            entries.push(ChangeEntry {
                mutation_id: format!("{run_id}:{tool_call_id}:{index}"),
                workspace_root: workspace.clone(),
                path,
                original_path,
                classification,
                outcome,
                stage: ChangeStage::Unstaged,
                additions: observed.additions,
                deletions: observed.deletions,
                diff: observed.diff,
                truncated: observed.truncated,
                anchor_status: if exists {
                    AnchorStatus::Live
                } else {
                    AnchorStatus::Vanished
                },
                anchor_offset: 0,
                captured_at: now_iso(),
                fingerprint: fingerprint_path(&mutation.path).unwrap_or_default(),
                size_bytes: std::fs::metadata(&mutation.path)
                    .map(|m| m.len())
                    .unwrap_or(0),
                modified_at: None,
                undo,
                last_error: tool_failed.then(|| "tool completed partially".to_string()),
                proposal: proposal_for(_session_id, &workspace),
            });
        }
        self.store.record_after_begin(
            run_id,
            CaptureSnapshotRequest {
                run_id: run_id.to_string(),
                workspace_root: workspace,
                entries,
                expected_index_fingerprint: None,
            },
        )?;
        Ok(())
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

pub(super) fn relative_workspace_path(root: &Path, path: &Path) -> Result<String, String> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    // Daemon roots are canonicalized, while tool paths can retain a platform
    // alias (notably macOS `/var` versus `/private/var`). Canonicalize an
    // existing mutation before containment validation so a real in-workspace
    // change is not falsely rejected. Deleted paths cannot be canonicalized;
    // those keep their original form and must still pass the strict prefix
    // check below.
    let comparable = absolute.canonicalize().unwrap_or_else(|_| absolute.clone());
    let relative = comparable
        .strip_prefix(root)
        .map_err(|_| format!("mutation path escapes workspace: {}", absolute.display()))?;
    let value = relative.to_string_lossy().replace('\\', "/");
    if value.is_empty() || value.starts_with("../") {
        return Err(format!(
            "invalid workspace mutation path: {}",
            absolute.display()
        ));
    }
    Ok(value)
}

pub(super) fn git_path_is_tracked(workspace_root: &str, path: &str) -> bool {
    managed_git_output(workspace_root, &["ls-files", "--error-unmatch", "--", path])
        .is_some_and(|output| output.success)
}

pub(super) struct ObservedDiff {
    pub(super) diff: String,
    pub(super) truncated: bool,
    pub(super) additions: i64,
    pub(super) deletions: i64,
}

pub(super) fn truncate_diff_to_cap(diff: &mut String, max_bytes: usize) -> bool {
    if diff.len() <= max_bytes {
        return false;
    }
    let boundary = diff.floor_char_boundary(max_bytes);
    diff.truncate(boundary);
    true
}
