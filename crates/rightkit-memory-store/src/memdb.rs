//! MemDb — the memory engine's own SQLite store (the `memories` table). A cloneable
//! `Arc<Mutex<Connection>>` handle, WAL, mirroring the interface `MemoryStore` needs. Self-contained
//! so Cortex is publishable without dragging in CodeRight's governance DB.

use crate::db::{open_store, open_store_read_only, store_options};
use rightkit_db::rusqlite::{self, Connection, OptionalExtension};
use rightkit_db::{DbError, MigrateOptions, Migration};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS memories (
    id           TEXT PRIMARY KEY,
    tier         TEXT NOT NULL,
    content      TEXT NOT NULL,
    keywords     TEXT NOT NULL,
    score        REAL NOT NULL,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL DEFAULT '',
    access_count INTEGER NOT NULL,
    embedding_q  BLOB,
    scope_id     TEXT NOT NULL DEFAULT 'global',
    inject_count INTEGER NOT NULL DEFAULT 0,
    content_hash TEXT,
    embed_model  TEXT,
    source_ids   TEXT NOT NULL DEFAULT '[]',
    artifact_family TEXT NOT NULL DEFAULT 'memory',
    producer     TEXT NOT NULL DEFAULT 'manual',
    record_type  TEXT NOT NULL DEFAULT 'memory',
    authority    TEXT NOT NULL DEFAULT 'A2',
    influence_class TEXT NOT NULL DEFAULT 'reference',
    lifecycle_state TEXT NOT NULL DEFAULT 'active',
    effective_from_ms INTEGER,
    effective_until_ms INTEGER,
    expires_at_ms INTEGER,
    review_after_ms INTEGER,
    superseded_by TEXT,
    priority_class TEXT NOT NULL DEFAULT 'normal',
    confidence REAL,
    confidence_basis TEXT,
    sensitivity TEXT NOT NULL DEFAULT 'unavailable_legacy',
    derivation TEXT NOT NULL DEFAULT 'unavailable_legacy'
);
CREATE TABLE IF NOT EXISTS membrane_temporal_fact (
    fact_id TEXT PRIMARY KEY,
    subject TEXT NOT NULL,
    predicate TEXT NOT NULL,
    object_json TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    authority TEXT NOT NULL,
    veracity TEXT NOT NULL,
    observed_at TEXT NOT NULL,
    valid_from TEXT NOT NULL,
    valid_until TEXT,
    expires_at TEXT,
    supersedes TEXT,
    payload_sha256 TEXT NOT NULL,
    transition_sha256 TEXT NOT NULL,
    valid_at TEXT,
    valid_at_unavailable_reason TEXT,
    recorded_at TEXT,
    recorded_at_unavailable_reason TEXT,
    invalid_at TEXT,
    superseded_by TEXT,
    revoked INTEGER NOT NULL DEFAULT 0,
    independently_verified INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS membrane_temporal_fact_asof
 ON membrane_temporal_fact(scope_id,subject,predicate,valid_from,valid_until);
CREATE TABLE IF NOT EXISTS recall_log (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    ts             TEXT NOT NULL,
    scope          TEXT,
    query_chars    INTEGER NOT NULL,
    hit_count      INTEGER NOT NULL,
    full_chars     INTEGER NOT NULL,  -- sum of full memory content for every hit returned
    injected_chars INTEGER NOT NULL,  -- sum of the skeleton text actually sent in the response
    source         TEXT NOT NULL DEFAULT 'serve', -- 'serve' (agent-facing) | 'cli' (human debug)
    query_preview  TEXT,              -- first ~120 chars of the query, so a ranking change can be
                                      -- verified by replaying REAL traffic (T2.1 step 1a)
    -- 2026-07-09 (add-now plan, Phase 1): client attribution + hook provenance.
    -- `client` distinguishes which agent/UI issued the recall (claude|claudemm|codex|manual|smoke|cli).
    -- `session_id`/`cwd_scope`/`hook_event`/`trace_id` let us follow a single agent turn end-to-end
    -- (which project, which hook fired, which request) without joining external logs. `client_visibility`
    -- records the cross-client visibility policy in force when the row was written, so a future
    -- switch to per-client isolation is auditable from the row itself.
    client         TEXT NOT NULL DEFAULT 'unknown',
    session_id     TEXT,
    cwd_scope      TEXT,
    hook_event     TEXT,
    trace_id       TEXT,
    client_visibility TEXT NOT NULL DEFAULT 'all',
    traffic_class  TEXT NOT NULL DEFAULT 'production',
    candidate_hits TEXT NOT NULL DEFAULT '[]',
    admitted_hits  TEXT NOT NULL DEFAULT '[]',
    event_uid            TEXT,
    installation_id      TEXT,
    service_instance_id  TEXT,
    turn_id              TEXT,
    identity_status      TEXT NOT NULL DEFAULT 'legacy_unattributed'
        CHECK (identity_status IN ('observed', 'legacy_unattributed'))
);
CREATE TABLE IF NOT EXISTS recall_log_smoke (
    id                     INTEGER PRIMARY KEY AUTOINCREMENT,
    ts                     TEXT NOT NULL,
    scope                  TEXT,
    query_chars            INTEGER NOT NULL,
    hit_count              INTEGER NOT NULL,
    full_chars             INTEGER NOT NULL,
    injected_chars         INTEGER NOT NULL,
    source                 TEXT NOT NULL DEFAULT 'serve',
    query_preview          TEXT,
    client                 TEXT NOT NULL DEFAULT 'unknown',
    session_id             TEXT,
    cwd_scope              TEXT,
    hook_event             TEXT,
    trace_id               TEXT,
    client_visibility      TEXT NOT NULL DEFAULT 'all',
    traffic_class          TEXT NOT NULL DEFAULT 'smoke' CHECK (traffic_class != 'production'),
    candidate_hits         TEXT NOT NULL DEFAULT '[]',
    admitted_hits          TEXT NOT NULL DEFAULT '[]',
    source_recall_id       INTEGER,
    original_traffic_class TEXT NOT NULL,
    isolated_at            TEXT NOT NULL,
    isolation_reason       TEXT NOT NULL,
    event_uid              TEXT,
    installation_id        TEXT,
    service_instance_id    TEXT,
    turn_id                TEXT,
    identity_status        TEXT NOT NULL DEFAULT 'legacy_unattributed'
        CHECK (identity_status IN ('observed', 'legacy_unattributed'))
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_recall_log_smoke_source
    ON recall_log_smoke(source_recall_id) WHERE source_recall_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_recall_event_uid
    ON recall_log(event_uid) WHERE event_uid IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_recall_decision
    ON recall_log(client, session_id, turn_id, trace_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_smoke_recall_event_uid
    ON recall_log_smoke(event_uid) WHERE event_uid IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_smoke_recall_decision
    ON recall_log_smoke(client, session_id, turn_id, trace_id);
CREATE TABLE IF NOT EXISTS deletions (
    id         TEXT PRIMARY KEY,     -- memory id (scope-qualified) whose row was deleted
    deleted_at TEXT NOT NULL         -- ISO; lets cross-machine sync propagate deletions
);
CREATE TABLE IF NOT EXISTS memory_event_log (
    event_id   INTEGER PRIMARY KEY AUTOINCREMENT,
    ts         TEXT NOT NULL,
    event_kind TEXT NOT NULL,
    memory_id  TEXT,
    surface    TEXT NOT NULL DEFAULT 'unknown',
    session_id TEXT,
    trace_id   TEXT,
    scope_id   TEXT,
    quantity   INTEGER NOT NULL DEFAULT 1,
    meta       TEXT NOT NULL DEFAULT '{}',
    event_uid  TEXT,
    installation_id TEXT,
    client     TEXT,
    turn_id    TEXT,
    artifact_id TEXT,
    identity_status TEXT NOT NULL DEFAULT 'legacy_unattributed'
);
CREATE TABLE IF NOT EXISTS memory_identity (
    memory_id           TEXT PRIMARY KEY,
    artifact_id         TEXT NOT NULL UNIQUE,
    origin_event_uid    TEXT NOT NULL UNIQUE,
    installation_id     TEXT,
    client              TEXT NOT NULL,
    session_id          TEXT NOT NULL,
    turn_id             TEXT NOT NULL,
    trace_id            TEXT NOT NULL,
    identity_status     TEXT NOT NULL CHECK (identity_status IN ('observed', 'legacy_unattributed')),
    created_at          TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_memory_event_memory_ts
    ON memory_event_log(memory_id, ts);
CREATE INDEX IF NOT EXISTS idx_memory_event_surface_ts
    ON memory_event_log(surface, ts);
CREATE UNIQUE INDEX IF NOT EXISTS idx_memory_event_uid
    ON memory_event_log(event_uid) WHERE event_uid IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_memory_event_decision
    ON memory_event_log(client, session_id, turn_id, trace_id);
CREATE TABLE IF NOT EXISTS context_policy_assignment (
    session_id     TEXT NOT NULL,
    surface        TEXT NOT NULL,
    policy_version TEXT NOT NULL,
    cohort         TEXT NOT NULL CHECK (cohort IN ('control', 'candidate')),
    assigned_at    TEXT NOT NULL,
    task_class     TEXT NOT NULL DEFAULT 'unknown',
    PRIMARY KEY (session_id, surface, policy_version)
);
CREATE INDEX IF NOT EXISTS idx_context_policy_cohort_time
    ON context_policy_assignment(policy_version, cohort, assigned_at);
CREATE TABLE IF NOT EXISTS context_feedback (
    trace_id       TEXT NOT NULL,
    candidate_id   TEXT NOT NULL,
    content_sha256 TEXT NOT NULL,
    outcome        TEXT NOT NULL,        -- used | ignored | contradicted
    verified       INTEGER NOT NULL,     -- 1 = observed action / cited verdict; 0 = advisory only
    verdict_ref    TEXT,
    scope_id       TEXT NOT NULL DEFAULT 'global',
    ts             TEXT NOT NULL,
    qualified_experiment_id TEXT,
    PRIMARY KEY (trace_id, candidate_id)
);
CREATE INDEX IF NOT EXISTS idx_context_feedback_candidate
    ON context_feedback(candidate_id);
CREATE TABLE IF NOT EXISTS links (
    src_id   TEXT NOT NULL,
    dst_slug TEXT NOT NULL,
    PRIMARY KEY (src_id, dst_slug)
);
CREATE INDEX IF NOT EXISTS idx_links_dst ON links(dst_slug);
CREATE TABLE IF NOT EXISTS skills (
    name        TEXT PRIMARY KEY,
    description TEXT NOT NULL DEFAULT '',
    body        TEXT NOT NULL,
    body_sha256 TEXT NOT NULL,
    resources   TEXT NOT NULL DEFAULT '[]',
    updated_at  TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS memory_quarantine (
    id             TEXT PRIMARY KEY,
    tier           TEXT NOT NULL,
    content        TEXT NOT NULL,
    keywords       TEXT NOT NULL,
    score          REAL NOT NULL,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL DEFAULT '',
    access_count   INTEGER NOT NULL,
    embedding_q    BLOB,
    scope_id       TEXT NOT NULL DEFAULT 'global',
    inject_count   INTEGER NOT NULL DEFAULT 0,
    content_hash   TEXT,
    embed_model    TEXT,
    source_ids     TEXT NOT NULL DEFAULT '[]',
    authority      TEXT NOT NULL DEFAULT 'A0',
    influence_class TEXT NOT NULL DEFAULT 'unknown',
    lifecycle_state TEXT NOT NULL DEFAULT 'active',
    effective_from_ms INTEGER,
    effective_until_ms INTEGER,
    expires_at_ms INTEGER,
    review_after_ms INTEGER,
    superseded_by TEXT,
    priority_class TEXT NOT NULL DEFAULT 'normal',
    confidence REAL,
    confidence_basis TEXT,
    sensitivity TEXT NOT NULL DEFAULT 'unavailable_legacy',
    derivation TEXT NOT NULL DEFAULT 'unavailable_legacy',
    quarantined_at TEXT NOT NULL,
    reason         TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS memory_batch_receipt (
    batch_id       TEXT PRIMARY KEY,
    request_sha256 TEXT NOT NULL,
    item_count     INTEGER NOT NULL,
    created_at     TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS memory_batch_item_receipt (
    batch_id       TEXT NOT NULL,
    ordinal        INTEGER NOT NULL,
    item_id        TEXT NOT NULL,
    memory_id      TEXT NOT NULL,
    disposition    TEXT NOT NULL,
    item_sha256    TEXT NOT NULL,
    artifact_family TEXT NOT NULL,
    producer       TEXT NOT NULL,
    record_type    TEXT NOT NULL,
    PRIMARY KEY (batch_id, item_id),
    UNIQUE (batch_id, ordinal),
    FOREIGN KEY (batch_id) REFERENCES memory_batch_receipt(batch_id)
        ON DELETE RESTRICT
);
CREATE TABLE IF NOT EXISTS membrane_event_outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    batch_sha256 TEXT NOT NULL UNIQUE,
    batch_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS learning_experiment (
    experiment_id TEXT PRIMARY KEY,
    request_sha256 TEXT NOT NULL,
    policy_version TEXT NOT NULL,
    policy_activation_sha256 TEXT NOT NULL,
    task_class TEXT NOT NULL,
    observed_since TEXT NOT NULL,
    observed_through TEXT NOT NULL,
    min_per_cohort INTEGER NOT NULL CHECK(min_per_cohort > 0),
    min_effect_bps INTEGER NOT NULL CHECK(min_effect_bps BETWEEN -10000 AND 10000),
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS learning_update_target (
    experiment_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    memory_id TEXT NOT NULL,
    content_sha256 TEXT NOT NULL,
    delta_micros INTEGER NOT NULL CHECK(delta_micros BETWEEN -1000000 AND 1000000),
    PRIMARY KEY(experiment_id, ordinal),
    UNIQUE(experiment_id, memory_id),
    FOREIGN KEY(experiment_id) REFERENCES learning_experiment(experiment_id) ON DELETE RESTRICT
);
CREATE TABLE IF NOT EXISTS learning_promotion_receipt (
    experiment_id TEXT PRIMARY KEY,
    evidence_sha256 TEXT NOT NULL,
    control_count INTEGER NOT NULL,
    control_success INTEGER NOT NULL,
    candidate_count INTEGER NOT NULL,
    candidate_success INTEGER NOT NULL,
    effect_bps INTEGER NOT NULL,
    disposition TEXT NOT NULL CHECK(disposition IN ('qualified','rejected')),
    reason_code TEXT NOT NULL,
    applied_count INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    FOREIGN KEY(experiment_id) REFERENCES learning_experiment(experiment_id) ON DELETE RESTRICT
);
CREATE INDEX IF NOT EXISTS idx_learning_experiment_policy ON learning_experiment(policy_version, task_class);
CREATE INDEX IF NOT EXISTS idx_learning_target_memory ON learning_update_target(memory_id);
CREATE INDEX IF NOT EXISTS idx_memories_authority_lifecycle_eligibility
    ON memories(authority, lifecycle_state, superseded_by, effective_from_ms);
";

/// CTX-017 closed relation vocabulary, mirroring
/// `rightkit_memory_core::graph::CANONICAL_RELATIONS`. cortex-store does not depend on
/// cortex-core, so the two lists are kept in lockstep by an equality test in
/// membrane-runtime (which depends on both) and by the `CHECK` constraint in
/// [`MEMORY_RELATION_SCHEMA`].
pub const CANONICAL_RELATIONS: &[&str] = &[
    "supports",
    "contradicts",
    "supersedes",
    "derived_from",
    "enriches",
];

/// True when `relation` is a member of the closed CTX-017 vocabulary.
pub fn is_canonical_relation(relation: &str) -> bool {
    CANONICAL_RELATIONS.contains(&relation)
}

/// An evidence relation offered for durable admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalRelationEdge {
    pub source_id: String,
    pub target_id: String,
    /// One of [`CANONICAL_RELATIONS`].
    pub relation: String,
    /// Who produced this edge (subsystem/producer identity).
    pub provenance_producer: String,
    /// The specific evidence the edge came from (event id, digest, doc ref).
    pub provenance_ref: String,
    pub created_at: String,
}

/// Outcome of a successful admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationAdmission {
    pub relation_id: String,
    /// Retained for wire compatibility; canonical admissions always resolve.
    pub target_resolved: bool,
}

/// Typed refusal of an admission attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelationRejection {
    /// Relation outside the closed CTX-017 vocabulary.
    NonCanonicalRelation,
    /// Producer or reference missing: an edge cannot be provenance-free.
    MissingProvenance,
    /// The source record does not resolve; an edge from nowhere is not evidence.
    UnresolvedSource,
    /// The target record does not resolve; dangling edges are never durable evidence.
    UnresolvedTarget,
    Storage(String),
}

impl RelationRejection {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NonCanonicalRelation => "non_canonical_relation",
            Self::MissingProvenance => "missing_provenance",
            Self::UnresolvedSource => "unresolved_source",
            Self::UnresolvedTarget => "unresolved_target",
            Self::Storage(_) => "relation_storage_error",
        }
    }
}

/// Why a stored relation is not traversable as live evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelationDiagnostic {
    /// The target id has no row in `memories`: forgotten, never ingested, or
    /// quarantined out of the live table.
    DanglingTarget,
    /// The target resolves but is not live evidence — `superseded`,
    /// otherwise non-active, or recall-suppressed.
    LifecycleIneligible(String),
}

/// A durable relation plus its read-time disposition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRelation {
    pub relation_id: String,
    pub edge: CanonicalRelationEdge,
    /// None when the edge is live traversable evidence.
    pub diagnostic: Option<RelationDiagnostic>,
}

impl StoredRelation {
    /// Traversable exactly when there is no diagnostic reason not to.
    pub fn traversable(&self) -> bool {
        self.diagnostic.is_none()
    }
}

fn table_present(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )
}

/// Read every stored relation on `source_id` and classify each one. Lifecycle
/// eligibility mirrors the recall predicate: the target must exist, be
/// `active` with no `superseded_by`, must not be quarantined, and must not be
/// recall-suppressed. `cortex_recall_suppression_v1` and `memory_quarantine`
/// are probed for existence first: `cortex_recall_suppression_v1` is created
/// by the lifecycle layer, not by this schema.
fn stored_relations(conn: &Connection, source_id: &str) -> Result<Vec<StoredRelation>, String> {
    let suppression_present =
        table_present(conn, "cortex_recall_suppression_v1").map_err(|e| e.to_string())?;
    let quarantine_present = table_present(conn, "memory_quarantine").map_err(|e| e.to_string())?;
    let suppressed_clause = if suppression_present {
        "EXISTS(SELECT 1 FROM cortex_recall_suppression_v1 s
                 WHERE s.memory_id = r.target_id AND s.suppressed = 1)"
    } else {
        "0"
    };
    let quarantined_clause = if quarantine_present {
        "EXISTS(SELECT 1 FROM memory_quarantine q WHERE q.id = r.target_id)"
    } else {
        "0"
    };
    let sql = format!(
        "SELECT r.relation_id, r.source_id, r.target_id, r.relation,
                r.provenance_producer, r.provenance_ref, r.created_at,
                EXISTS(SELECT 1 FROM memories m WHERE m.id = r.target_id) AS resolved,
                COALESCE((SELECT m.lifecycle_state FROM memories m WHERE m.id = r.target_id), '') AS state,
                COALESCE((SELECT m.superseded_by IS NOT NULL FROM memories m WHERE m.id = r.target_id), 0) AS superseded,
                {suppressed_clause} AS suppressed,
                {quarantined_clause} AS quarantined
           FROM memory_relation r
          WHERE r.source_id = ?1
          ORDER BY r.relation, r.target_id"
    );
    let mut statement = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([source_id], |row| {
            let relation_id: String = row.get(0)?;
            let edge = CanonicalRelationEdge {
                source_id: row.get(1)?,
                target_id: row.get(2)?,
                relation: row.get(3)?,
                provenance_producer: row.get(4)?,
                provenance_ref: row.get(5)?,
                created_at: row.get(6)?,
            };
            let resolved: bool = row.get(7)?;
            let state: String = row.get(8)?;
            let superseded: bool = row.get(9)?;
            let suppressed: bool = row.get(10)?;
            let quarantined: bool = row.get(11)?;
            let diagnostic = if !resolved {
                Some(RelationDiagnostic::DanglingTarget)
            } else if quarantined {
                Some(RelationDiagnostic::LifecycleIneligible(
                    "quarantined".into(),
                ))
            } else if suppressed {
                Some(RelationDiagnostic::LifecycleIneligible(
                    "recall_suppressed".into(),
                ))
            } else if superseded {
                Some(RelationDiagnostic::LifecycleIneligible("superseded".into()))
            } else if state != "active" {
                Some(RelationDiagnostic::LifecycleIneligible(format!(
                    "lifecycle_state_{state}"
                )))
            } else {
                None
            };
            Ok(StoredRelation {
                relation_id,
                edge,
                diagnostic,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

/// CTX-017 canonical evidence-relation storage (canonical relation table).
///
/// One row per admitted edge. `relation` is constrained to the closed
/// vocabulary; provenance is mandatory and non-empty, so no edge can exist
/// without a recorded origin. Endpoints are plain text, not foreign keys:
/// a dangling edge stays queryable as a diagnostic and is excluded from
/// traversal by [`MemDb::traversable_relations_from`].
pub const MEMORY_RELATION_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS memory_relation (
    relation_id         TEXT PRIMARY KEY,
    source_id           TEXT NOT NULL,
    target_id           TEXT NOT NULL,
    relation            TEXT NOT NULL CHECK(relation IN ('supports','contradicts','supersedes','derived_from','enriches')),
    provenance_producer TEXT NOT NULL CHECK(trim(provenance_producer) <> ''),
    provenance_ref      TEXT NOT NULL CHECK(trim(provenance_ref) <> ''),
    created_at          TEXT NOT NULL,
    UNIQUE(source_id, target_id, relation)
);
CREATE INDEX IF NOT EXISTS idx_memory_relation_source ON memory_relation(source_id, relation);
CREATE INDEX IF NOT EXISTS idx_memory_relation_target ON memory_relation(target_id, relation);
";

/// Current durable schema contract: the `SCHEMA` script plus the row-scope columns and tables.
/// An older store is upgraded in place; a newer one is left untouched.
pub const LATEST_SCHEMA_VERSION: i64 = 2;

/// CTX-004: the explicit marker used when sensitivity or derivation metadata
/// is not known for a record — any row a writer left unset. Never replaced by a
/// guess; a real value must be written explicitly to move a row off this marker.
pub const UNAVAILABLE_LEGACY: &str = "unavailable_legacy";

#[derive(Clone, Copy, Debug)]
pub struct RecallLog<'a> {
    pub ts: &'a str,
    pub scope: Option<&'a str>,
    pub query_chars: usize,
    pub hit_count: usize,
    pub full_chars: usize,
    pub injected_chars: usize,
    pub source: &'a str,
    pub query_preview: Option<&'a str>,
    pub client: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub cwd_scope: Option<&'a str>,
    pub hook_event: Option<&'a str>,
    pub trace_id: Option<&'a str>,
    pub client_visibility: Option<&'a str>,
    pub traffic_class: &'a str,
    pub candidate_hits: &'a str,
    pub admitted_hits: &'a str,
    pub installation_id: Option<&'a str>,
    pub service_instance_id: Option<&'a str>,
    pub turn_id: Option<&'a str>,
}

impl Default for RecallLog<'_> {
    fn default() -> Self {
        RecallLog {
            ts: "",
            scope: None,
            query_chars: 0,
            hit_count: 0,
            full_chars: 0,
            injected_chars: 0,
            source: "",
            query_preview: None,
            client: None,
            session_id: None,
            cwd_scope: None,
            hook_event: None,
            trace_id: None,
            client_visibility: None,
            traffic_class: "production",
            candidate_hits: "[]",
            admitted_hits: "[]",
            installation_id: None,
            service_instance_id: None,
            turn_id: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecallLogSink {
    Production,
    Smoke,
}

fn opaque_legacy_identity(prefix: &str, memory_id: &str) -> String {
    let digest = rightkit_fs::digest::sha256_bytes(memory_id.as_bytes());
    format!("{prefix}{}", &digest[..32])
}

fn schema_v1(tx: &Connection) -> rusqlite::Result<()> {
    tx.execute_batch(SCHEMA)?;
    tx.execute_batch(MEMORY_RELATION_SCHEMA)?;
    Ok(())
}

const SCOPE_SCHEMA_V2: &str = "
ALTER TABLE memories ADD COLUMN subject_id TEXT NOT NULL DEFAULT '';
ALTER TABLE memories ADD COLUMN household_id TEXT NOT NULL DEFAULT '';
ALTER TABLE memories ADD COLUMN agent_namespace TEXT NOT NULL DEFAULT '';
ALTER TABLE memories ADD COLUMN purpose TEXT NOT NULL DEFAULT '';
ALTER TABLE memories ADD COLUMN sensitive_domain TEXT NOT NULL DEFAULT '';
ALTER TABLE memories ADD COLUMN workspace_id TEXT NOT NULL DEFAULT '';
ALTER TABLE memory_quarantine ADD COLUMN subject_id TEXT NOT NULL DEFAULT '';
ALTER TABLE memory_quarantine ADD COLUMN household_id TEXT NOT NULL DEFAULT '';
ALTER TABLE memory_quarantine ADD COLUMN agent_namespace TEXT NOT NULL DEFAULT '';
ALTER TABLE memory_quarantine ADD COLUMN purpose TEXT NOT NULL DEFAULT '';
ALTER TABLE memory_quarantine ADD COLUMN sensitive_domain TEXT NOT NULL DEFAULT '';
ALTER TABLE memory_quarantine ADD COLUMN workspace_id TEXT NOT NULL DEFAULT '';
ALTER TABLE membrane_temporal_fact ADD COLUMN subject_id TEXT NOT NULL DEFAULT '';
ALTER TABLE membrane_temporal_fact ADD COLUMN household_id TEXT NOT NULL DEFAULT '';
ALTER TABLE membrane_temporal_fact ADD COLUMN agent_namespace TEXT NOT NULL DEFAULT '';
ALTER TABLE membrane_temporal_fact ADD COLUMN purpose TEXT NOT NULL DEFAULT '';
ALTER TABLE membrane_temporal_fact ADD COLUMN sensitive_domain TEXT NOT NULL DEFAULT '';
ALTER TABLE membrane_temporal_fact ADD COLUMN workspace_id TEXT NOT NULL DEFAULT '';
CREATE INDEX IF NOT EXISTS idx_memories_row_scope
    ON memories(subject_id, household_id, agent_namespace, purpose);
CREATE INDEX IF NOT EXISTS idx_temporal_fact_row_scope
    ON membrane_temporal_fact(subject_id, household_id, agent_namespace, purpose);
CREATE TABLE IF NOT EXISTS memory_purge_lineage (
    purge_id       TEXT PRIMARY KEY,
    memory_id      TEXT NOT NULL,
    root_memory_id TEXT NOT NULL,
    content_sha256 TEXT NOT NULL,
    purged_at      TEXT NOT NULL,
    surfaces       TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS idx_memory_purge_memory ON memory_purge_lineage(memory_id);
CREATE INDEX IF NOT EXISTS idx_memory_purge_root ON memory_purge_lineage(root_memory_id);
CREATE INDEX IF NOT EXISTS idx_memory_purge_content ON memory_purge_lineage(content_sha256);
CREATE TABLE IF NOT EXISTS memory_profile_grant (
    grant_id      TEXT PRIMARY KEY,
    subject_id    TEXT NOT NULL,
    specialist_id TEXT NOT NULL,
    areas         TEXT NOT NULL,
    granted_at    TEXT NOT NULL,
    revoked_at    TEXT
);
CREATE INDEX IF NOT EXISTS idx_memory_profile_grant_specialist
    ON memory_profile_grant(subject_id, specialist_id);
CREATE TABLE IF NOT EXISTS memory_agent_namespace (
    namespace_id TEXT PRIMARY KEY,
    subject_id   TEXT NOT NULL,
    agent_id     TEXT NOT NULL,
    created_at   TEXT NOT NULL,
    UNIQUE (subject_id, agent_id)
);
CREATE TABLE IF NOT EXISTS memory_sensitive_partition (
    domain     TEXT PRIMARY KEY,
    file_name  TEXT NOT NULL UNIQUE,
    key_label  TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);
";

fn schema_v2(tx: &Connection) -> rusqlite::Result<()> {
    tx.execute_batch(SCOPE_SCHEMA_V2)
}

const MIGRATIONS: &[Migration] = &[
    Migration::code(1, "schema_v1", schema_v1),
    Migration::code(2, "scope_schema_v2", schema_v2),
];

pub const STORE_BACKUPS_KEPT: usize = 3;

fn verify_store_backup(backup: &Path) -> Result<(), String> {
    let conn = open_store_read_only(backup, std::time::Duration::from_millis(250))
        .map_err(|error| format!("backup unreadable: {error}"))?;
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(|error| format!("backup check failed: {error}"))?;
    if check == "ok" {
        Ok(())
    } else {
        Err(format!("backup check reported {check}"))
    }
}

fn check_every_entry(conn: &Connection, backup: &Path) -> Result<(), String> {
    let old = open_store_read_only(backup, std::time::Duration::from_millis(250))
        .map_err(|error| format!("backup unreadable: {error}"))?;
    let mut before = old
        .prepare("SELECT id, content FROM memories")
        .map_err(|error| error.to_string())?;
    let mut after = conn
        .prepare("SELECT content FROM memories WHERE id = ?1")
        .map_err(|error| error.to_string())?;
    let mut rows = before.query([]).map_err(|error| error.to_string())?;
    let mut checked = 0usize;
    while let Some(row) = rows.next().map_err(|error| error.to_string())? {
        let id: String = row.get(0).map_err(|error| error.to_string())?;
        let content: String = row.get(1).map_err(|error| error.to_string())?;
        let now: Option<String> = after
            .query_row([&id], |found| found.get(0))
            .map(Some)
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other.to_string()),
            })?;
        if now.as_deref() != Some(content.as_str()) {
            return Err(format!("memory {id} differs after the upgrade"));
        }
        checked += 1;
    }
    let total: i64 = conn
        .query_row("SELECT count(*) FROM memories", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    if usize::try_from(total).unwrap_or(usize::MAX) < checked {
        return Err("memories were lost in the upgrade".into());
    }
    Ok(())
}

fn migrate_store(conn: &mut Connection, path: &Path) -> rusqlite::Result<()> {
    let options = MigrateOptions {
        backup: true,
        backup_options: Some(store_options(path)),
        backup_retention: Some(STORE_BACKUPS_KEPT),
        verify_backup: Some(Arc::new(verify_store_backup)),
        optimize_after: false,
        ..MigrateOptions::default()
    };
    let report =
        rightkit_db::migrate(conn, Some(path), MIGRATIONS, &options).map_err(sqlite_error)?;
    if let Some(backup) = report.backup {
        check_every_entry(conn, &backup).map_err(|reason| {
            rusqlite::Error::ToSqlConversionFailure(
                format!(
                    "store upgrade check failed ({reason}); the backup {} is kept",
                    backup.display()
                )
                .into(),
            )
        })?;
        let ts_ms = rightkit_time::unix_millis_now();
        let record = rightkit_logs::EventRecord::new(
            ts_ms,
            rightkit_logs::Level::Info,
            "cortex.store_upgraded",
        )
        .with_field("toSchemaVersion", serde_json::json!(LATEST_SCHEMA_VERSION))
        .with_field(
            "backup",
            serde_json::json!(backup.file_name().map(|n| n.to_string_lossy().into_owned())),
        );
        if let Ok(line) = serde_json::to_string(&record) {
            stderr_line!("{line}");
        }
    }
    Ok(())
}

fn sqlite_error(error: DbError) -> rusqlite::Error {
    match error {
        DbError::Sqlite(source) | DbError::MigrationFailed { source, .. } => source,
        other => rusqlite::Error::ToSqlConversionFailure(Box::new(other)),
    }
}

fn migrate(conn: &mut Connection) -> rusqlite::Result<()> {
    let options = MigrateOptions {
        backup: false,
        optimize_after: false,
        ..MigrateOptions::default()
    };
    rightkit_db::migrate(conn, None, MIGRATIONS, &options)
        .map(|_| ())
        .map_err(sqlite_error)
}

static LAST_STORE_REPLACEMENT: std::sync::Mutex<Option<(i64, &'static str, i64)>> =
    std::sync::Mutex::new(None);

const REPLACE_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreNewerError {
    pub found: i64,
    pub supported: i64,
}

pub const STORE_NEWER: &str = "store_newer";

static HOST_NAME: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Name the host application in the store-newer refusal. The first call wins.
pub fn install_store_host_name(name: &'static str) -> bool {
    HOST_NAME.set(name).is_ok()
}

impl std::fmt::Display for StoreNewerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let host = HOST_NAME.get().copied().unwrap_or("application");
        write!(
            f,
            "{STORE_NEWER}: the memory store is schema {}, newer than this {host} (schema {}); it was left untouched, and a current {host} opens it",
            self.found, self.supported
        )
    }
}

impl std::error::Error for StoreNewerError {}

pub fn store_newer_error(error: &rusqlite::Error) -> Option<StoreNewerError> {
    match error {
        rusqlite::Error::ToSqlConversionFailure(inner) => {
            inner.downcast_ref::<StoreNewerError>().copied()
        }
        _ => None,
    }
}

/// A schema-mismatch replacement that moved the store away and could not finish: the store path is
/// empty and the old file is stranded under a set-aside name. The open is refused rather than
/// creating a fresh store over it.
#[derive(Debug)]
pub struct StoreReplaceError {
    found: i64,
    /// The replacement lock stayed busy while the store path was empty or half moved: the open
    /// is refused instead of running unlocked.
    locked: bool,
}

impl std::fmt::Display for StoreReplaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.locked {
            return write!(
                f,
                "store replacement is in progress or unfinished and its lock stayed busy; refusing to open"
            );
        }
        if self.found == 0 {
            return write!(
                f,
                "the store file is missing but its journal remains (a stranded set-aside); refusing to open"
            );
        }
        write!(
            f,
            "store replacement stranded the schema {} store; refusing to open",
            self.found
        )
    }
}

impl std::error::Error for StoreReplaceError {}

fn replace_lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".replace-lock");
    PathBuf::from(name)
}

fn replacement_record_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".store-replacement.json");
    PathBuf::from(name)
}

/// The persisted outcome of the most recent schema-mismatch replacement of the store at `path`:
/// `{foundSchemaVersion, result, atMs}`, from this process or from the record another process left
/// next to the store. `None` when no replacement was ever recorded. Status surfaces it so a
/// replaced or refused store is visible without reading the log (#482).
pub fn store_replacement_status(path: &Path) -> Option<serde_json::Value> {
    let in_process = *LAST_STORE_REPLACEMENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((found, result, at_ms)) = in_process {
        return Some(
            serde_json::json!({"foundSchemaVersion": found, "result": result, "atMs": at_ms}),
        );
    }
    let bytes = std::fs::read(replacement_record_path(path)).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let found = value.get("foundSchemaVersion")?.as_i64()?;
    let result = value.get("result")?.as_str()?;
    let at_ms = value.get("atMs")?.as_i64()?;
    Some(serde_json::json!({"foundSchemaVersion": found, "result": result, "atMs": at_ms}))
}

/// The stored `user_version`, or `None` when the store is absent or cannot be probed read-only.
fn stored_schema_version(path: &Path) -> Option<i64> {
    if !path.exists() {
        return None;
    }
    let busy = std::time::Duration::from_millis(250);
    let probe = open_store_read_only(path, busy).ok()?;
    let found = probe
        .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .ok();
    drop(probe);
    found
}

/// 0 is a new file, and every version from 1 is upgraded in place.
fn is_mismatch(found: i64) -> bool {
    !(0..=LATEST_SCHEMA_VERSION).contains(&found)
}

fn record_replacement(
    path: &Path,
    found: i64,
    event: &'static str,
    level: rightkit_logs::Level,
    result: &'static str,
) {
    let ts_ms = rightkit_time::unix_millis_now();
    *LAST_STORE_REPLACEMENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((found, result, ts_ms));
    let record_path = replacement_record_path(path);
    let body = serde_json::json!({"foundSchemaVersion": found, "result": result, "atMs": ts_ms});
    let recorded = serde_json::to_vec(&body)
        .ok()
        .map(|bytes| rightkit_fs::atomic_write(&record_path, &bytes).is_ok())
        .unwrap_or(false);
    let record = rightkit_logs::EventRecord::new(ts_ms, level, event)
        .with_field("reason", serde_json::json!("schema_mismatch"))
        .with_field("foundSchemaVersion", serde_json::json!(found))
        .with_field(
            "supportedSchemaVersion",
            serde_json::json!(LATEST_SCHEMA_VERSION),
        )
        .with_field("result", serde_json::json!(result))
        .with_field("recorded", serde_json::json!(recorded));
    if let Ok(line) = serde_json::to_string(&record) {
        stderr_line!("{line}");
    }
}

/// A store that opened and migrated after an earlier failed replacement is no longer stranded:
/// the failure state (`stranded_sidecar`, `set_aside_stranded`, `lock_unavailable`) is marked
/// `superseded` in the in-process state and in `<db>.store-replacement.json` (found version and
/// time kept), so `status` stops reporting a refusal that no longer holds. A completed
/// replacement (`set_aside`) and an already superseded record stay as they are. Best-effort.
fn supersede_replacement_failure(path: &Path) {
    let failed = |result: &str| !matches!(result, "set_aside" | "superseded");
    {
        let mut last = LAST_STORE_REPLACEMENT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((found, result, at_ms)) = *last {
            if failed(result) {
                *last = Some((found, "superseded", at_ms));
            }
        }
    }
    let record_path = replacement_record_path(path);
    let Ok(bytes) = std::fs::read(&record_path) else {
        return;
    };
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return;
    };
    let Some(result) = value.get("result").and_then(|r| r.as_str()) else {
        return;
    };
    if !failed(result) {
        return;
    }
    value["result"] = serde_json::json!("superseded");
    let recorded = serde_json::to_vec(&value)
        .ok()
        .is_some_and(|bytes| rightkit_fs::atomic_write(&record_path, &bytes).is_ok());
    log_replacement_event(
        "cortex.store_replace_superseded",
        rightkit_logs::Level::Info,
        if recorded {
            "superseded"
        } else {
            "superseded_unrecorded"
        },
    );
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// The store path is empty but a replacement may be mid-move or unfinished: the lock file, or a
/// journal or write-ahead log of the moved store, is still beside the path.
fn replacement_in_flight(path: &Path) -> bool {
    !path.exists()
        && (replace_lock_path(path).exists()
            || sidecar_path(path, "-wal").exists()
            || sidecar_path(path, "-journal").exists())
}

/// One structured stderr event without a replacement record (versions unknown or unchanged).
fn log_replacement_event(event: &'static str, level: rightkit_logs::Level, result: &'static str) {
    let ts_ms = rightkit_time::unix_millis_now();
    let record = rightkit_logs::EventRecord::new(ts_ms, level, event)
        .with_field("reason", serde_json::json!("schema_mismatch"))
        .with_field("result", serde_json::json!(result));
    if let Ok(line) = serde_json::to_string(&record) {
        stderr_line!("{line}");
    }
}

pub const EARLIER_MEMORIES_RETURN: bool = false;

fn return_export_path(path: &Path) -> PathBuf {
    sidecar_path(path, ".return.neutral.jsonl")
}

fn import_returned(path: &Path, conn: &mut Connection) {
    let target = return_export_path(path);
    if !target.exists() {
        return;
    }
    let outcome = std::fs::File::open(&target)
        .map_err(|error| error.to_string())
        .and_then(|file| {
            crate::neutral::import_neutral(conn, &mut std::io::BufReader::new(file))
                .map_err(|error| error.to_string())
        });
    match outcome {
        Ok(lines) => {
            let rejected = lines
                .iter()
                .any(|line| matches!(line.outcome, crate::neutral::NeutralOutcome::Rejected(_)));
            log_replacement_event(
                "cortex.memories_returned",
                rightkit_logs::Level::Warn,
                if rejected {
                    "imported_with_rejections"
                } else {
                    "imported"
                },
            );
            if rightkit_fs::publish_file(&target, &sidecar_path(&target, ".imported")).is_err() {
                log_replacement_event(
                    "cortex.memories_import_mark_failed",
                    rightkit_logs::Level::Warn,
                    "import_mark_failed",
                );
            }
        }
        Err(_) => log_replacement_event(
            "cortex.memories_import_failed",
            rightkit_logs::Level::Error,
            "import_failed",
        ),
    }
}

fn store_newer(path: &Path, found: i64) -> rusqlite::Error {
    record_replacement(
        path,
        found,
        "cortex.store_newer",
        rightkit_logs::Level::Warn,
        "left_untouched",
    );
    rusqlite::Error::ToSqlConversionFailure(Box::new(StoreNewerError {
        found,
        supported: LATEST_SCHEMA_VERSION,
    }))
}

fn guard_store_version(path: &Path) -> rusqlite::Result<Option<rightkit_fs::lock::FileLock>> {
    let first = stored_schema_version(path);
    if let Some(found) = first.filter(|found| is_mismatch(*found)) {
        return Err(store_newer(path, found));
    }
    if first.is_some() || !replacement_in_flight(path) {
        return Ok(None);
    }
    let options = rightkit_fs::lock::LockOptions::wait(REPLACE_LOCK_WAIT).labeled("store-replace");
    let guard = match rightkit_fs::lock::FileLock::acquire(&replace_lock_path(path), &options) {
        Ok(guard) => guard,
        Err(_) => {
            if let Some(now) = stored_schema_version(path) {
                return if is_mismatch(now) {
                    Err(store_newer(path, now))
                } else {
                    Ok(None)
                };
            }
            log_replacement_event(
                "cortex.store_replace_failed",
                rightkit_logs::Level::Error,
                "lock_unavailable_refused",
            );
            return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(
                StoreReplaceError {
                    found: 0,
                    locked: true,
                },
            )));
        }
    };
    if !path.exists()
        && (sidecar_path(path, "-wal").exists() || sidecar_path(path, "-journal").exists())
    {
        record_replacement(
            path,
            0,
            "cortex.store_replace_failed",
            rightkit_logs::Level::Error,
            "stranded_sidecar",
        );
        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(
            StoreReplaceError {
                found: 0,
                locked: false,
            },
        )));
    }
    match stored_schema_version(path) {
        Some(found) if is_mismatch(found) => Err(store_newer(path, found)),
        _ => Ok(Some(guard)),
    }
}

fn upgrade_older_store(path: &Path) -> rusqlite::Result<()> {
    match stored_schema_version(path) {
        Some(found) if is_mismatch(found) => Err(store_newer(path, found)),
        Some(found) if found > 0 && found < LATEST_SCHEMA_VERSION => {
            let _guard = guard_store_version(path)?;
            let mut conn = open_store(path)?;
            migrate_store(&mut conn, path)
        }
        _ => Ok(()),
    }
}

/// A cloneable handle to the memory database; clones share one connection via the inner mutex.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemDbProbe {
    Ok,
    Busy,
    Error,
}

/// Content-free startup observation for one SQLite database owned by MemDb.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupWalReport {
    pub status: String,
    pub degradation_reason: Option<String>,
    pub path: Option<PathBuf>,
    pub effective_journal_mode: Option<String>,
}

/// Classifies a journal-mode result without requiring a live SQLite connection.
pub fn classify_wal_mode(mode: Option<&str>) -> (&'static str, Option<&'static str>) {
    if mode.is_some_and(|value| value.eq_ignore_ascii_case("wal")) {
        ("ok", None)
    } else {
        ("degraded", Some("journal_mode_not_wal"))
    }
}

fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn startup_wal_report(conn: &Connection, path: Option<&Path>) -> StartupWalReport {
    let effective_journal_mode = rightkit_db::journal_mode(conn).ok();
    let (status, degradation_reason) = classify_wal_mode(effective_journal_mode.as_deref());
    StartupWalReport {
        status: status.to_owned(),
        degradation_reason: degradation_reason.map(str::to_owned),
        path: path.map(absolute_path),
        effective_journal_mode,
    }
}

fn in_memory_startup_wal_reports() -> Arc<[StartupWalReport; 2]> {
    Arc::new([
        StartupWalReport {
            status: "ok".to_owned(),
            degradation_reason: None,
            path: None,
            effective_journal_mode: None,
        },
        StartupWalReport {
            status: "ok".to_owned(),
            degradation_reason: None,
            path: None,
            effective_journal_mode: None,
        },
    ])
}

impl MemDbProbe {
    pub fn status(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Busy => "busy",
            Self::Error => "error",
        }
    }
}

fn resolve_event_db_path(memory_path: &Path) -> PathBuf {
    if let Some(path) = crate::qa_env::event_db() {
        return PathBuf::from(path);
    }
    crate::db::event_db_path_for_memory(memory_path)
}

fn refuse_shared_event_file(memory_path: &Path, event_path: &Path) -> rusqlite::Result<()> {
    let resolve = |path: &Path| -> PathBuf {
        std::fs::canonicalize(path).unwrap_or_else(|_| match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => std::fs::canonicalize(parent)
                .map(|dir| dir.join(name))
                .unwrap_or_else(|_| path.to_path_buf()),
            _ => path.to_path_buf(),
        })
    };
    // The same file under another name (a hard link, or a path through a link): the same file
    // identity (device and inode on Unix, volume and file index on Windows).
    let same_identity = match (
        rightkit_fs::FileKey::of_path(memory_path),
        rightkit_fs::FileKey::of_path(event_path),
    ) {
        (Ok(memory), Ok(event)) => memory == event,
        _ => false,
    };
    if same_identity || resolve(memory_path) == resolve(event_path) {
        return Err(rusqlite::Error::ToSqlConversionFailure(Box::new(
            std::io::Error::other(format!(
                "the event database {} is the memory database itself; use a different file for the event database",
                event_path.display()
            )),
        )));
    }
    Ok(())
}

/// Opens the event database and ensures its context ledger schema.
fn open_event_ledger(event_path: &Path) -> rusqlite::Result<Connection> {
    let event_conn = open_store(event_path)?;
    event_conn.execute_batch(crate::context_telemetry::CONTEXT_LEDGER_SCHEMA)?;
    Ok(event_conn)
}

#[derive(Clone)]
pub struct MemDb {
    conn: Arc<Mutex<Connection>>,
    event_conn: Arc<Mutex<Connection>>,
    event_db_path: Option<Arc<PathBuf>>,
    startup_wal: Arc<[StartupWalReport; 2]>,
}

impl MemDb {
    /// Open (or create) the DB at `path`, WAL + busy timeout, create the schema.
    pub fn open<P: AsRef<Path>>(path: P) -> rusqlite::Result<Self> {
        let path = path.as_ref();
        Self::open_with_event_path(path, resolve_event_db_path(path))
    }

    /// `open` with the event database path already resolved (`RIGHTKIT_CONTEXT_EVENT_DB` or the default).
    fn open_with_event_path(path: &Path, event_path: PathBuf) -> rusqlite::Result<Self> {
        let _replace_guard = guard_store_version(path)?;
        let mut conn = open_store(path)?;
        migrate_store(&mut conn, path)?;
        if EARLIER_MEMORIES_RETURN {
            import_returned(path, &mut conn);
        }
        supersede_replacement_failure(path);
        refuse_shared_event_file(path, &event_path)?;
        let event_conn = open_event_ledger(&event_path)?;
        let startup_wal = Arc::new([
            startup_wal_report(&conn, Some(path)),
            startup_wal_report(&event_conn, Some(&event_path)),
        ]);
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            event_conn: Arc::new(Mutex::new(event_conn)),
            event_db_path: Some(Arc::new(event_path)),
            startup_wal,
        };
        db.flush_context_event_outbox()
            .map_err(|_| rusqlite::Error::InvalidQuery)?;
        Ok(db)
    }

    /// Open an existing store read-only without schema creation, event database
    /// setup, or outbox flushing, after upgrading an older store. Used by bounded
    /// foreground retrieval.
    pub fn open_read_only<P: AsRef<Path>>(path: P) -> rusqlite::Result<Self> {
        let path = path.as_ref();
        upgrade_older_store(path)?;
        // query_only stays explicit: read-only main DBs still permit SQLite TEMP tables.
        let busy = std::time::Duration::from_millis(250);
        let conn = open_store_read_only(path, busy)?;
        conn.execute_batch("PRAGMA query_only=ON;")?;
        let event_path = resolve_event_db_path(path);
        let event_conn = open_store_read_only(&event_path, busy)?;
        event_conn.execute_batch("PRAGMA query_only=ON;")?;
        let startup_wal = Arc::new([
            startup_wal_report(&conn, Some(path)),
            startup_wal_report(&event_conn, Some(&event_path)),
        ]);
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            event_conn: Arc::new(Mutex::new(event_conn)),
            event_db_path: Some(Arc::new(event_path)),
            startup_wal,
        })
    }

    /// Ephemeral in-memory DB (tests / no path).
    pub fn open_in_memory() -> Self {
        let mut conn = rightkit_db::open_in_memory().expect("open in-memory sqlite");
        migrate(&mut conn).expect("migrate in-memory memdb");
        conn.execute_batch(crate::context_telemetry::CONTEXT_LEDGER_SCHEMA)
            .expect("context ledger schema in-memory memdb");
        let conn = Arc::new(Mutex::new(conn));
        Self {
            conn: conn.clone(),
            event_conn: conn,
            event_db_path: None,
            startup_wal: in_memory_startup_wal_reports(),
        }
    }

    /// Lock the connection for a unit of work. Poison-recovering: a worker thread that panics
    /// mid-statement must NOT wedge every other worker's DB access into a serve-wide outage
    /// (the serve loop runs `route` under `catch_unwind`, so a panic is contained to one request;
    /// the mutex must not amplify it back to the whole service).
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn lock_events(&self) -> MutexGuard<'_, Connection> {
        self.event_conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// CTX-017: admit one canonical evidence relation.
    ///
    /// Admission requires a closed-vocabulary relation, resolved endpoints,
    /// and non-empty provenance. Re-recording the same
    /// (source, target, relation) refreshes provenance rather than duplicating.
    pub fn record_canonical_relation(
        &self,
        edge: &CanonicalRelationEdge,
    ) -> Result<RelationAdmission, RelationRejection> {
        if !is_canonical_relation(&edge.relation) {
            return Err(RelationRejection::NonCanonicalRelation);
        }
        if edge.provenance_producer.trim().is_empty() || edge.provenance_ref.trim().is_empty() {
            return Err(RelationRejection::MissingProvenance);
        }
        if edge.source_id.trim().is_empty() || edge.target_id.trim().is_empty() {
            return Err(RelationRejection::UnresolvedSource);
        }
        let conn = self.lock();
        Self::record_canonical_relation_on(&conn, edge)
    }

    /// Same admission as `record_canonical_relation`, but on a caller-held
    /// connection or transaction.
    ///
    /// The production writers of these relations are already inside the
    /// transaction that creates the fact the relation describes — a
    /// supersession updates `memories` and records the `supersedes` edge as one
    /// act. Recording the edge afterwards on a fresh lock would let a crash
    /// between the two commit a supersession with no evidence relation, which
    /// is precisely the divergence this table exists to prevent. SQLite has no
    /// nested transactions, so a caller holding one must use this.
    pub fn record_canonical_relation_on(
        conn: &Connection,
        edge: &CanonicalRelationEdge,
    ) -> Result<RelationAdmission, RelationRejection> {
        if !is_canonical_relation(&edge.relation) {
            return Err(RelationRejection::NonCanonicalRelation);
        }
        if edge.provenance_producer.trim().is_empty() || edge.provenance_ref.trim().is_empty() {
            return Err(RelationRejection::MissingProvenance);
        }
        if edge.source_id.trim().is_empty() || edge.target_id.trim().is_empty() {
            return Err(RelationRejection::UnresolvedSource);
        }
        let source_resolved: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM memories WHERE id=?1)",
                [&edge.source_id],
                |row| row.get(0),
            )
            .map_err(|error| RelationRejection::Storage(error.to_string()))?;
        if !source_resolved {
            return Err(RelationRejection::UnresolvedSource);
        }
        let target_resolved: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM memories WHERE id=?1)",
                [&edge.target_id],
                |row| row.get(0),
            )
            .map_err(|error| RelationRejection::Storage(error.to_string()))?;
        if !target_resolved {
            return Err(RelationRejection::UnresolvedTarget);
        }
        let relation_id = format!(
            "rel.{}",
            rightkit_fs::digest::sha256_bytes(
                format!("{}|{}|{}", edge.source_id, edge.relation, edge.target_id).as_bytes()
            )
        );
        conn.execute(
            "INSERT INTO memory_relation
                (relation_id, source_id, target_id, relation, provenance_producer,
                 provenance_ref, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(source_id, target_id, relation) DO UPDATE SET
                provenance_producer=excluded.provenance_producer,
                provenance_ref=excluded.provenance_ref,
                created_at=excluded.created_at",
            rusqlite::params![
                relation_id,
                edge.source_id,
                edge.target_id,
                edge.relation,
                edge.provenance_producer,
                edge.provenance_ref,
                edge.created_at,
            ],
        )
        .map_err(|error| RelationRejection::Storage(error.to_string()))?;
        Ok(RelationAdmission {
            relation_id,
            target_resolved,
        })
    }

    /// Every stored relation on `source_id`, with its diagnostic disposition.
    /// This is the diagnostic view: dangling and lifecycle-ineligible edges
    /// are present here and only here.
    pub fn canonical_relations_from(&self, source_id: &str) -> Result<Vec<StoredRelation>, String> {
        let conn = self.lock();
        stored_relations(&conn, source_id)
    }

    /// Only relations that may be traversed as live evidence: canonical
    /// relation, resolved target, and a target that is lifecycle-eligible
    /// (active, not superseded, not quarantined, not recall-suppressed).
    pub fn traversable_relations_from(
        &self,
        source_id: &str,
    ) -> Result<Vec<StoredRelation>, String> {
        Ok(self
            .canonical_relations_from(source_id)?
            .into_iter()
            .filter(|relation| relation.traversable())
            .collect())
    }

    pub fn event_db_path(&self) -> Option<&Path> {
        self.event_db_path.as_deref().map(PathBuf::as_path)
    }

    /// Startup-only WAL observations for main Cortex storage then physical event ledger.
    pub fn startup_wal_reports(&self) -> &[StartupWalReport; 2] {
        &self.startup_wal
    }

    /// Probe the live SQLite connection without waiting behind another request. The forge query
    /// verifies both connection execution and the required primary table; an empty table is healthy.
    pub fn health_probe(&self) -> MemDbProbe {
        let (conn, recovered_poison) = match self.conn.try_lock() {
            Ok(conn) => (conn, false),
            Err(std::sync::TryLockError::WouldBlock) => return MemDbProbe::Busy,
            Err(std::sync::TryLockError::Poisoned(error)) => (error.into_inner(), true),
        };
        match conn
            .query_row("SELECT 1 FROM memories LIMIT 1", [], |row| {
                row.get::<_, i64>(0)
            })
            .optional()
        {
            Ok(_) => {
                if recovered_poison {
                    self.conn.clear_poison();
                }
                MemDbProbe::Ok
            }
            Err(_) => MemDbProbe::Error,
        }
    }

    /// Record one recall's full-corpus-vs-injected-skeleton size, so savings are measurable instead
    /// of assumed. `source` separates agent-facing serve recalls from human CLI debugging (the
    /// effectiveness numbers read serve rows only); `query_preview` (first ~120 chars) makes
    /// ranking changes verifiable by replaying real traffic. Best-effort: a logging failure must
    /// never break a recall response.
    ///
    /// 2026-07-09 (add-now plan, Phase 1): `client`/`session_id`/`cwd_scope`/`hook_event`/
    /// `trace_id`/`client_visibility` add cross-client observability. All optional; absent values
    /// default to NULL/`unknown`/`all`.
    #[allow(clippy::too_many_arguments)]
    pub fn log_recall(
        &self,
        ts: &str,
        scope: Option<&str>,
        query_chars: usize,
        hit_count: usize,
        full_chars: usize,
        injected_chars: usize,
        source: &str,
        query_preview: Option<&str>,
        client: Option<&str>,
        session_id: Option<&str>,
        cwd_scope: Option<&str>,
        hook_event: Option<&str>,
        trace_id: Option<&str>,
        client_visibility: Option<&str>,
    ) {
        self.log_recall_with_replay(
            ts,
            scope,
            query_chars,
            hit_count,
            full_chars,
            injected_chars,
            source,
            query_preview,
            client,
            session_id,
            cwd_scope,
            hook_event,
            trace_id,
            client_visibility,
            "production",
            "[]",
            "[]",
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn log_recall_with_replay(
        &self,
        ts: &str,
        scope: Option<&str>,
        query_chars: usize,
        hit_count: usize,
        full_chars: usize,
        injected_chars: usize,
        source: &str,
        query_preview: Option<&str>,
        client: Option<&str>,
        session_id: Option<&str>,
        cwd_scope: Option<&str>,
        hook_event: Option<&str>,
        trace_id: Option<&str>,
        client_visibility: Option<&str>,
        traffic_class: &str,
        candidate_hits: &str,
        admitted_hits: &str,
    ) {
        let _ = self.log_recall_with_replay_to(
            RecallLogSink::Production,
            ts,
            scope,
            query_chars,
            hit_count,
            full_chars,
            injected_chars,
            source,
            query_preview,
            client,
            session_id,
            cwd_scope,
            hook_event,
            trace_id,
            client_visibility,
            traffic_class,
            candidate_hits,
            admitted_hits,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn log_recall_with_replay_to(
        &self,
        sink: RecallLogSink,
        ts: &str,
        scope: Option<&str>,
        query_chars: usize,
        hit_count: usize,
        full_chars: usize,
        injected_chars: usize,
        source: &str,
        query_preview: Option<&str>,
        client: Option<&str>,
        session_id: Option<&str>,
        cwd_scope: Option<&str>,
        hook_event: Option<&str>,
        trace_id: Option<&str>,
        client_visibility: Option<&str>,
        traffic_class: &str,
        candidate_hits: &str,
        admitted_hits: &str,
    ) -> Result<(), String> {
        self.log_recall_with_replay_to_identity(
            sink,
            ts,
            scope,
            query_chars,
            hit_count,
            full_chars,
            injected_chars,
            source,
            query_preview,
            client,
            session_id,
            cwd_scope,
            hook_event,
            trace_id,
            client_visibility,
            traffic_class,
            candidate_hits,
            admitted_hits,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn log_recall_with_replay_to_identity(
        &self,
        sink: RecallLogSink,
        ts: &str,
        scope: Option<&str>,
        query_chars: usize,
        hit_count: usize,
        full_chars: usize,
        injected_chars: usize,
        source: &str,
        query_preview: Option<&str>,
        client: Option<&str>,
        session_id: Option<&str>,
        cwd_scope: Option<&str>,
        hook_event: Option<&str>,
        trace_id: Option<&str>,
        client_visibility: Option<&str>,
        traffic_class: &str,
        candidate_hits: &str,
        admitted_hits: &str,
        installation_id: Option<&str>,
        service_instance_id: Option<&str>,
        turn_id: Option<&str>,
    ) -> Result<(), String> {
        self.log_recall_to(
            sink,
            &RecallLog {
                ts,
                scope,
                query_chars,
                hit_count,
                full_chars,
                injected_chars,
                source,
                query_preview,
                client,
                session_id,
                cwd_scope,
                hook_event,
                trace_id,
                client_visibility,
                traffic_class,
                candidate_hits,
                admitted_hits,
                installation_id,
                service_instance_id,
                turn_id,
            },
        )
    }

    pub fn log_recall_to(&self, sink: RecallLogSink, row: &RecallLog<'_>) -> Result<(), String> {
        let RecallLog {
            ts,
            scope,
            query_chars,
            hit_count,
            full_chars,
            injected_chars,
            source,
            query_preview,
            client,
            session_id,
            cwd_scope,
            hook_event,
            trace_id,
            client_visibility,
            traffic_class,
            candidate_hits,
            admitted_hits,
            installation_id,
            service_instance_id,
            turn_id,
        } = *row;
        let event_uid = format!("event.{}", rightkit_logs::identity::random_uuid());
        let identity_status = if installation_id.is_some()
            && service_instance_id.is_some()
            && session_id.is_some()
            && turn_id.is_some()
            && trace_id.is_some()
        {
            "observed"
        } else {
            "legacy_unattributed"
        };
        let fallback_session = opaque_legacy_identity("session-", &event_uid);
        let fallback_turn = opaque_legacy_identity("turn-", &event_uid);
        let fallback_trace = opaque_legacy_identity("trace-", &event_uid);
        let conn = self.lock();
        match sink {
            RecallLogSink::Production => conn.execute(
                "INSERT INTO recall_log
                    (ts, scope, query_chars, hit_count, full_chars, injected_chars, source,
                     query_preview, client, session_id, cwd_scope, hook_event, trace_id,
                     client_visibility, traffic_class, candidate_hits, admitted_hits,
                     event_uid, installation_id, service_instance_id, turn_id, identity_status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                         ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
                rusqlite::params![
                    ts,
                    scope,
                    query_chars as i64,
                    hit_count as i64,
                    full_chars as i64,
                    injected_chars as i64,
                    source,
                    query_preview,
                    client.unwrap_or("unknown"),
                    session_id.unwrap_or(&fallback_session),
                    cwd_scope,
                    hook_event,
                    trace_id.unwrap_or(&fallback_trace),
                    client_visibility.unwrap_or("all"),
                    traffic_class,
                    candidate_hits,
                    admitted_hits,
                    event_uid,
                    installation_id,
                    service_instance_id,
                    turn_id.unwrap_or(&fallback_turn),
                    identity_status,
                ],
            ),
            RecallLogSink::Smoke => conn.execute(
                "INSERT INTO recall_log_smoke
                    (ts, scope, query_chars, hit_count, full_chars, injected_chars, source,
                     query_preview, client, session_id, cwd_scope, hook_event, trace_id,
                     client_visibility, traffic_class, candidate_hits, admitted_hits,
                     source_recall_id, original_traffic_class, isolated_at, isolation_reason,
                     event_uid, installation_id, service_instance_id, turn_id, identity_status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                         'smoke', ?16, ?17, NULL, ?15, ?1, 'prospective_smoke',
                         ?18, ?19, ?20, ?21, ?22)",
                rusqlite::params![
                    ts,
                    scope,
                    query_chars as i64,
                    hit_count as i64,
                    full_chars as i64,
                    injected_chars as i64,
                    source,
                    query_preview,
                    client.unwrap_or("unknown"),
                    session_id.unwrap_or(&fallback_session),
                    cwd_scope,
                    hook_event,
                    trace_id.unwrap_or(&fallback_trace),
                    client_visibility.unwrap_or("all"),
                    traffic_class,
                    candidate_hits,
                    admitted_hits,
                    event_uid,
                    installation_id,
                    service_instance_id,
                    turn_id.unwrap_or(&fallback_turn),
                    identity_status,
                ],
            ),
        }
        .map(|_| ())
        .map_err(|error| error.to_string())
    }

    /// Effectiveness snapshot over the memories table: corpus size, distinct entries ever
    /// injected (serve path bumps inject_count), and distinct injected entries later fetched in
    /// full (`get` bumps access_count). The fetch rate is a LOWER BOUND on usefulness — preview
    /// sufficiency and fetch friction both suppress it (§10.2 paired-metric protocol).
    pub fn effectiveness_metrics(&self) -> (u64, u64, u64) {
        let conn = self.lock();
        conn.query_row(
            "SELECT (SELECT COUNT(*) FROM memories), \
                    (SELECT COUNT(*) FROM memories WHERE inject_count > 0), \
                    (SELECT COUNT(*) FROM memories WHERE inject_count > 0 AND access_count > 0)",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, i64>(2)? as u64,
                ))
            },
        )
        .unwrap_or((0, 0, 0))
    }

    /// Most recent recall-log rows (live-usage feed for the dashboard), newest first.
    pub fn recent_recalls(&self, n: usize) -> Vec<RecentRecall> {
        let conn = self.lock();
        conn.prepare(
            "SELECT ts, COALESCE(scope,''), query_chars, hit_count, injected_chars,
                    traffic_class, candidate_hits, admitted_hits \
             FROM recall_log ORDER BY ts DESC LIMIT ?1",
        )
        .and_then(|mut st| {
            st.query_map([n as i64], |r| {
                Ok(RecentRecall {
                    ts: r.get(0)?,
                    scope: r.get(1)?,
                    query_chars: r.get(2)?,
                    hit_count: r.get(3)?,
                    injected_chars: r.get(4)?,
                    traffic_class: r.get(5)?,
                    candidate_hits: r.get(6)?,
                    admitted_hits: r.get(7)?,
                })
            })
            .map(|rows| rows.flatten().collect())
        })
        .unwrap_or_default()
    }

    /// Aggregate the recall log into a savings summary. `None` if no recalls have been logged yet.
    /// Serve rows only: CLI debugging recalls (`source='cli'`) never skew the agent-facing numbers.
    pub fn recall_metrics(&self) -> Option<RecallMetrics> {
        let conn = self.lock();
        conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(hit_count),0), COALESCE(SUM(full_chars),0), \
             COALESCE(SUM(injected_chars),0), MIN(ts), MAX(ts) FROM recall_log \
             WHERE source = 'serve' AND query_chars > 0 AND traffic_class = 'production'",
            [],
            |row| {
                let recalls: i64 = row.get(0)?;
                if recalls == 0 {
                    return Ok(None);
                }
                Ok(Some(RecallMetrics {
                    recalls: recalls as u64,
                    hits: row.get::<_, i64>(1)? as u64,
                    full_chars: row.get::<_, i64>(2)? as u64,
                    injected_chars: row.get::<_, i64>(3)? as u64,
                    first_ts: row.get(4)?,
                    last_ts: row.get(5)?,
                }))
            },
        )
        .ok()
        .flatten()
    }

    /// 2026-07-09 (add-now plan, Phase 1): per-client recall counts over serve rows.
    /// Returns (client, count) ordered by count desc, then client asc for stable output.
    /// `client = 'unknown'` is the value for hooks that never set the field — kept as a separate bucket so we can
    /// tell "no client claim" from "zero recalls".
    pub fn client_recall_counts(&self) -> Vec<(String, u64)> {
        let conn = self.lock();
        conn.prepare(
            "SELECT client, COUNT(*) FROM recall_log WHERE source = 'serve' \
             AND query_chars > 0 AND traffic_class = 'production' \
             AND (client != 'unknown' OR query_preview IS NOT NULL) \
             GROUP BY client ORDER BY COUNT(*) DESC, client ASC",
        )
        .and_then(|mut st| {
            st.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
            })
            .map(|rows| rows.flatten().collect())
        })
        .unwrap_or_default()
    }

    /// Attribution quality for interpreting `client='unknown'`.
    ///
    /// Rows without `query_preview` or client metadata stay visible as unattributed rather than
    /// being treated as active pollution.
    /// Empty-query rows are excluded from primary metrics, but kept here as a raw hygiene count.
    pub fn attribution_quality(&self) -> AttributionQuality {
        let conn = self.lock();
        conn.query_row(
            "SELECT \
               SUM(CASE WHEN source='serve' AND query_chars > 0 AND client!='unknown' THEN 1 ELSE 0 END), \
               SUM(CASE WHEN source='serve' AND client='unknown' THEN 1 ELSE 0 END), \
               SUM(CASE WHEN source='serve' AND client='unknown' AND query_chars > 0 AND query_preview IS NULL THEN 1 ELSE 0 END), \
               SUM(CASE WHEN source='serve' AND client='unknown' AND query_chars = 0 THEN 1 ELSE 0 END), \
               SUM(CASE WHEN source='serve' AND client='unknown' AND query_chars > 0 AND query_preview IS NOT NULL THEN 1 ELSE 0 END), \
               SUM(CASE WHEN source='serve' AND client='unknown' AND query_chars > 0 \
                         AND query_preview IS NOT NULL \
                         AND identity_status='legacy_unattributed' \
                         AND cwd_scope IS NULL AND hook_event IS NULL \
                    THEN 1 ELSE 0 END), \
               MIN(CASE WHEN source='serve' AND client='unknown' THEN ts ELSE NULL END), \
               MAX(CASE WHEN source='serve' AND client='unknown' THEN ts ELSE NULL END) \
             FROM recall_log WHERE traffic_class = 'production'",
            [],
            |r| {
                Ok(AttributionQuality {
                    attributed_meaningful: r.get::<_, Option<i64>>(0)?.unwrap_or(0) as u64,
                    unknown_total_raw: r.get::<_, Option<i64>>(1)?.unwrap_or(0) as u64,
                    unknown_legacy_no_preview: r.get::<_, Option<i64>>(2)?.unwrap_or(0) as u64,
                    unknown_empty_query: r.get::<_, Option<i64>>(3)?.unwrap_or(0) as u64,
                    unknown_current_meaningful: r.get::<_, Option<i64>>(4)?.unwrap_or(0) as u64,
                    unknown_current_no_metadata: r.get::<_, Option<i64>>(5)?.unwrap_or(0) as u64,
                    unknown_first_ts: r.get(6)?,
                    unknown_last_ts: r.get(7)?,
                })
            },
        )
        .unwrap_or_default()
    }
}

/// Aggregate token-savings report: what would have been sent if every recall dumped full memory
/// content, vs what was actually injected (the skeleton).
pub struct RecentRecall {
    pub ts: String,
    pub scope: String,
    pub query_chars: i64,
    pub hit_count: i64,
    pub injected_chars: i64,
    pub traffic_class: String,
    pub candidate_hits: String,
    pub admitted_hits: String,
}

pub struct RecallMetrics {
    pub recalls: u64,
    pub hits: u64,
    pub full_chars: u64,
    pub injected_chars: u64,
    pub first_ts: String,
    pub last_ts: String,
}

#[derive(Default)]
pub struct AttributionQuality {
    pub attributed_meaningful: u64,
    pub unknown_total_raw: u64,
    pub unknown_legacy_no_preview: u64,
    pub unknown_empty_query: u64,
    pub unknown_current_meaningful: u64,
    pub unknown_current_no_metadata: u64,
    pub unknown_first_ts: Option<String>,
    pub unknown_last_ts: Option<String>,
}

impl RecallMetrics {
    /// Chars saved per recall by injecting a skeleton instead of full content.
    pub fn chars_saved(&self) -> i64 {
        self.full_chars as i64 - self.injected_chars as i64
    }

    /// Rough token estimate at ~4 chars/token (no tokenizer dependency, intentionally approximate).
    pub fn tokens_saved(&self) -> i64 {
        self.chars_saved() / 4
    }
}

pub fn purge_lineage_blocks(conn: &Connection, content_sha256: &str) -> rusqlite::Result<bool> {
    if !table_present(conn, "memory_purge_lineage")? {
        return Ok(false);
    }
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM memory_purge_lineage WHERE content_sha256 = ?1)",
        [content_sha256],
        |row| row.get(0),
    )
}

pub fn record_purge_lineage_on(
    conn: &Connection,
    lineage: &crate::scope::PurgeLineageV1,
) -> rusqlite::Result<()> {
    let surfaces = serde_json::to_string(&lineage.surfaces).unwrap_or_else(|_| "[]".to_owned());
    conn.execute(
        "INSERT OR REPLACE INTO memory_purge_lineage
            (purge_id, memory_id, root_memory_id, content_sha256, purged_at, surfaces)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            lineage.purge_id,
            lineage.memory_id,
            lineage.root_memory_id,
            lineage.content_sha256,
            lineage.purged_at,
            surfaces
        ],
    )?;
    Ok(())
}

pub fn derived_memory_ids(conn: &Connection, memory_id: &str) -> rusqlite::Result<Vec<String>> {
    let mut ids = Vec::new();
    if table_present(conn, "memory_relation")? {
        let mut statement = conn.prepare(
            "SELECT source_id FROM memory_relation
             WHERE target_id = ?1 AND relation IN ('derived_from', 'enriches')",
        )?;
        let rows = statement.query_map([memory_id], |row| row.get::<_, String>(0))?;
        for row in rows {
            ids.push(row?);
        }
    }
    let pattern = format!("\"{memory_id}\"");
    let mut statement = conn.prepare(
        "SELECT id FROM memories WHERE id <> ?1 AND instr(source_ids, ?2) > 0
         UNION SELECT id FROM memory_quarantine WHERE id <> ?1 AND instr(source_ids, ?2) > 0",
    )?;
    let rows = statement.query_map(rusqlite::params![memory_id, pattern], |row| {
        row.get::<_, String>(0)
    })?;
    for row in rows {
        ids.push(row?);
    }
    ids.sort();
    ids.dedup();
    Ok(ids)
}

pub fn purge_relations_on(conn: &Connection, memory_id: &str) -> rusqlite::Result<usize> {
    if !table_present(conn, "memory_relation")? {
        return Ok(0);
    }
    conn.execute(
        "DELETE FROM memory_relation WHERE source_id = ?1 OR target_id = ?1",
        [memory_id],
    )
}

pub fn record_profile_grant_on(
    conn: &Connection,
    grant: &crate::scope::ProfileGrantV1,
) -> rusqlite::Result<()> {
    let areas = serde_json::to_string(&grant.areas).unwrap_or_else(|_| "[]".to_owned());
    conn.execute(
        "INSERT OR REPLACE INTO memory_profile_grant
            (grant_id, subject_id, specialist_id, areas, granted_at, revoked_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            grant.grant_id,
            grant.subject_id,
            grant.specialist_id,
            areas,
            grant.granted_at,
            grant.revoked_at
        ],
    )?;
    Ok(())
}

pub fn revoke_profile_grant_on(
    conn: &Connection,
    subject_id: &str,
    grant_id: &str,
    revoked_at: &str,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE memory_profile_grant SET revoked_at = ?3
         WHERE grant_id = ?2 AND subject_id = ?1 AND revoked_at IS NULL",
        rusqlite::params![subject_id, grant_id, revoked_at],
    )?;
    Ok(changed > 0)
}

pub fn profile_grants_for(
    conn: &Connection,
    subject_id: &str,
) -> rusqlite::Result<Vec<crate::scope::ProfileGrantV1>> {
    let mut statement = conn.prepare(
        "SELECT grant_id, subject_id, specialist_id, areas, granted_at, revoked_at
         FROM memory_profile_grant WHERE subject_id = ?1 ORDER BY granted_at, grant_id",
    )?;
    let rows = statement.query_map([subject_id], |row| {
        let areas: String = row.get(3)?;
        Ok(crate::scope::ProfileGrantV1 {
            grant_id: row.get(0)?,
            subject_id: row.get(1)?,
            specialist_id: row.get(2)?,
            areas: serde_json::from_str(&areas).unwrap_or_default(),
            granted_at: row.get(4)?,
            revoked_at: row.get(5)?,
        })
    })?;
    rows.collect()
}

pub fn register_agent_namespace_on(
    conn: &Connection,
    caller: &crate::scope::CallerScopeV1,
    created_at: &str,
) -> rusqlite::Result<String> {
    let namespace = caller.agent_namespace();
    conn.execute(
        "INSERT OR IGNORE INTO memory_agent_namespace
            (namespace_id, subject_id, agent_id, created_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![namespace, caller.subject_id, caller.agent_id, created_at],
    )?;
    Ok(namespace)
}

pub fn stamp_memory_scope_on(
    conn: &Connection,
    memory_id: &str,
    row: &crate::scope::RowScopeV1,
    workspace_id: &str,
) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE memories SET subject_id = ?2, household_id = ?3, agent_namespace = ?4,
                purpose = ?5, sensitive_domain = ?6, workspace_id = ?7
         WHERE id = ?1",
        rusqlite::params![
            memory_id,
            row.subject_id,
            row.household_id,
            row.agent_namespace,
            row.purpose,
            row.sensitive_domain,
            workspace_id
        ],
    )
}

pub fn stamp_named_scopes_on(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE memories
            SET subject_id = substr(scope_id, 9, instr(substr(scope_id, 9), ':') - 1)
          WHERE subject_id = '' AND household_id = ''
            AND (scope_id LIKE 'virtual:specialist-%:%'
                 OR scope_id LIKE 'virtual:guest-%:%'
                 OR scope_id LIKE 'virtual:person-%:%')",
        [],
    )
}

pub fn memory_ids_visible(
    conn: &Connection,
    caller: &crate::scope::CallerScopeV1,
    candidate_ids: &[String],
) -> rusqlite::Result<Vec<String>> {
    let filter = caller.visibility_filter(2);
    let sql = format!("SELECT 1 FROM memories WHERE id = ?1 AND {}", filter.clause);
    let mut statement = conn.prepare(&sql)?;
    let mut visible = Vec::with_capacity(candidate_ids.len());
    for id in candidate_ids {
        let seen: Option<i64> = rusqlite::OptionalExtension::optional(statement.query_row(
            rusqlite::params![
                id,
                filter.params[0],
                filter.params[1],
                filter.params[2],
                filter.params[3]
            ],
            |row| row.get(0),
        ))?;
        if seen.is_some() {
            visible.push(id.clone());
        }
    }
    Ok(visible)
}

pub fn scope_counts(
    conn: &Connection,
    caller: &crate::scope::CallerScopeV1,
) -> rusqlite::Result<i64> {
    let filter = caller.visibility_filter(1);
    let sql = format!("SELECT COUNT(*) FROM memories WHERE {}", filter.clause);
    conn.query_row(
        &sql,
        rusqlite::params![
            filter.params[0],
            filter.params[1],
            filter.params[2],
            filter.params[3]
        ],
        |row| row.get(0),
    )
}

pub const PURGE_CONFIRMATION: &str = "purge my memory";

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct PurgeReport {
    pub files: Vec<String>,
    pub bytes: u64,
    pub removed: Vec<String>,
}

fn partition_file_names(path: &Path) -> Vec<String> {
    let Ok(conn) = open_store_read_only(path, std::time::Duration::from_millis(250)) else {
        return Vec::new();
    };
    let Ok(mut statement) = conn.prepare("SELECT file_name FROM memory_sensitive_partition") else {
        return Vec::new();
    };
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

fn purge_targets(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let Some(dir) = path.parent() else {
        return Ok(Vec::new());
    };
    let name_of = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
    let mut prefixes: Vec<String> = Vec::new();
    prefixes.extend(name_of(path));
    prefixes.extend(name_of(&resolve_event_db_path(path)));
    prefixes.extend(partition_file_names(path));
    let lock = name_of(&replace_lock_path(path));
    let mut targets = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(targets),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if Some(&name) == lock.as_ref() || !entry.file_type()?.is_file() {
            continue;
        }
        if prefixes
            .iter()
            .any(|prefix| !prefix.is_empty() && name.starts_with(prefix.as_str()))
        {
            targets.push(entry.path());
        }
    }
    targets.sort();
    Ok(targets)
}

pub fn purge_store(path: &Path, confirmed: bool) -> Result<PurgeReport, String> {
    let _guard = if confirmed {
        let options =
            rightkit_fs::lock::LockOptions::wait(REPLACE_LOCK_WAIT).labeled("store-purge");
        Some(
            rightkit_fs::lock::FileLock::acquire(&replace_lock_path(path), &options)
                .map_err(|error| format!("purge: the store is busy: {error}"))?,
        )
    } else {
        None
    };
    let targets = purge_targets(path).map_err(|error| format!("purge: list the store: {error}"))?;
    let mut report = PurgeReport::default();
    for target in &targets {
        report.bytes += std::fs::metadata(target).map(|m| m.len()).unwrap_or(0);
        report.files.push(target.display().to_string());
    }
    if !confirmed {
        return Ok(report);
    }
    for target in &targets {
        match std::fs::remove_file(target) {
            Ok(()) => report.removed.push(target.display().to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "purge: {} could not be removed ({error}); {} file(s) were removed before it",
                    target.display(),
                    report.removed.len()
                ))
            }
        }
    }
    *LAST_STORE_REPLACEMENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert_memory(db: &MemDb, id: &str, content: &str) {
        db.lock()
            .execute(
                "INSERT INTO memories
                    (id, tier, content, keywords, score, created_at, access_count)
                 VALUES (?1, 'working', ?2, 'kw1 kw2', 0.5, '2026-01-01T00:00:00Z', 0)",
                [id, content],
            )
            .expect("insert memory");
    }

    fn edge(source: &str, target: &str, relation: &str) -> CanonicalRelationEdge {
        CanonicalRelationEdge {
            source_id: source.to_string(),
            target_id: target.to_string(),
            relation: relation.to_string(),
            provenance_producer: "test".to_string(),
            provenance_ref: "evidence-1".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    #[test]
    fn open_in_memory_creates_core_tables() {
        let db = MemDb::open_in_memory();
        let conn = db.lock();
        for table in ["memories", "membrane_temporal_fact", "memory_relation"] {
            assert!(
                table_present(&conn, table).unwrap(),
                "table {table} should exist"
            );
        }
        assert!(!table_present(&conn, "no_such_table").unwrap());
    }

    #[test]
    fn memory_row_round_trips_with_schema_defaults() {
        let db = MemDb::open_in_memory();
        insert_memory(&db, "m1", "remember the milk");
        let conn = db.lock();
        let row: (String, String, String, String, String, i64) = conn
            .query_row(
                "SELECT content, scope_id, lifecycle_state, authority, record_type, inject_count
                 FROM memories WHERE id='m1'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "remember the milk".to_string(),
                "global".to_string(),
                "active".to_string(),
                "A2".to_string(),
                "memory".to_string(),
                0
            )
        );
    }

    #[test]
    fn memory_primary_key_rejects_duplicate_ids() {
        let db = MemDb::open_in_memory();
        insert_memory(&db, "dup", "first");
        let second = db.lock().execute(
            "INSERT INTO memories (id, tier, content, keywords, score, created_at, access_count)
             VALUES ('dup', 't', 'c', 'k', 0.0, 'x', 0)",
            [],
        );
        assert!(second.is_err());
    }

    #[test]
    fn clones_share_one_in_memory_connection() {
        let db = MemDb::open_in_memory();
        let clone = db.clone();
        insert_memory(&clone, "shared", "visible to both");
        let count: i64 = db
            .lock()
            .query_row("SELECT COUNT(*) FROM memories WHERE id='shared'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn in_memory_handle_reports_healthy_without_event_path() {
        let db = MemDb::open_in_memory();
        assert_eq!(db.health_probe(), MemDbProbe::Ok);
        assert_eq!(db.health_probe().status(), "ok");
        assert!(db.event_db_path().is_none());
        assert!(db
            .startup_wal_reports()
            .iter()
            .all(|report| report.status == "ok"));
    }

    #[test]
    fn probe_status_strings_are_stable() {
        assert_eq!(MemDbProbe::Busy.status(), "busy");
        assert_eq!(MemDbProbe::Error.status(), "error");
    }

    #[test]
    fn classify_wal_mode_is_case_insensitive_and_flags_everything_else() {
        assert_eq!(classify_wal_mode(Some("wal")), ("ok", None));
        assert_eq!(classify_wal_mode(Some("WAL")), ("ok", None));
        assert_eq!(
            classify_wal_mode(Some("delete")),
            ("degraded", Some("journal_mode_not_wal"))
        );
        assert_eq!(
            classify_wal_mode(None),
            ("degraded", Some("journal_mode_not_wal"))
        );
    }

    #[test]
    fn canonical_relation_vocabulary_is_closed() {
        for relation in CANONICAL_RELATIONS {
            assert!(is_canonical_relation(relation));
        }
        assert!(!is_canonical_relation("related_to"));
        assert!(!is_canonical_relation("Supports"));
        assert!(!is_canonical_relation(""));
    }

    #[test]
    fn relation_admission_rejects_bad_edges_with_typed_codes() {
        let db = MemDb::open_in_memory();
        insert_memory(&db, "a", "source");
        insert_memory(&db, "b", "target");

        let bad_relation = db.record_canonical_relation(&edge("a", "b", "likes"));
        assert_eq!(bad_relation, Err(RelationRejection::NonCanonicalRelation));

        let mut no_provenance = edge("a", "b", "supports");
        no_provenance.provenance_ref = "  ".to_string();
        assert_eq!(
            db.record_canonical_relation(&no_provenance),
            Err(RelationRejection::MissingProvenance)
        );

        assert_eq!(
            db.record_canonical_relation(&edge("ghost", "b", "supports")),
            Err(RelationRejection::UnresolvedSource)
        );
        assert_eq!(
            db.record_canonical_relation(&edge("a", "ghost", "supports")),
            Err(RelationRejection::UnresolvedTarget)
        );
        assert_eq!(
            RelationRejection::UnresolvedTarget.code(),
            "unresolved_target"
        );
        assert_eq!(
            RelationRejection::Storage("x".into()).code(),
            "relation_storage_error"
        );
    }

    #[test]
    fn relation_admission_is_idempotent_and_readable_back() {
        let db = MemDb::open_in_memory();
        insert_memory(&db, "a", "source");
        insert_memory(&db, "b", "target");

        let first = db
            .record_canonical_relation(&edge("a", "b", "supports"))
            .unwrap();
        let second = db
            .record_canonical_relation(&edge("a", "b", "supports"))
            .unwrap();
        assert_eq!(first, second);
        assert!(first.relation_id.starts_with("rel."));
        assert!(first.target_resolved);

        let stored = db.canonical_relations_from("a").unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].relation_id, first.relation_id);
        assert_eq!(stored[0].edge, edge("a", "b", "supports"));
        assert!(db.canonical_relations_from("b").unwrap().is_empty());
    }

    #[test]
    fn recall_metrics_compute_savings_from_full_vs_injected_chars() {
        let metrics = RecallMetrics {
            recalls: 2,
            hits: 5,
            full_chars: 1_000,
            injected_chars: 600,
            first_ts: String::new(),
            last_ts: String::new(),
        };
        assert_eq!(metrics.chars_saved(), 400);
        assert_eq!(metrics.tokens_saved(), 100);

        let negative = RecallMetrics {
            full_chars: 10,
            injected_chars: 50,
            ..metrics
        };
        assert_eq!(negative.chars_saved(), -40);
        assert_eq!(negative.tokens_saved(), -10);
    }

    /// A store file as the first migration alone writes it, holding one memory.
    fn schema_1_store(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rk-store-upgrade-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the store folder");
        let path = dir.join("cortex.db");
        let mut conn = open_store(&path).expect("open a new store");
        let options = MigrateOptions {
            backup: false,
            ..MigrateOptions::default()
        };
        rightkit_db::migrate(&mut conn, Some(&path), &MIGRATIONS[..1], &options)
            .map(|_| ())
            .expect("write schema 1");
        conn.execute(
            "INSERT INTO memories (id, tier, content, keywords, score, created_at, access_count)
             VALUES ('kept', 'semantic', 'the kettle is blue', '', 1.0, '2026-01-01T00:00:00Z', 0)",
            [],
        )
        .expect("insert a memory");
        drop(conn);
        assert_eq!(stored_schema_version(&path), Some(1));
        path
    }

    fn kept_memory(db: &MemDb) -> String {
        db.lock()
            .query_row(
                "SELECT content FROM memories WHERE id = 'kept'",
                [],
                |row| row.get(0),
            )
            .expect("the memory from before the upgrade")
    }

    #[test]
    fn opening_a_schema_1_store_upgrades_it_and_keeps_its_memories() {
        let path = schema_1_store("write");
        let db = MemDb::open(&path).expect("open an older store");
        assert_eq!(kept_memory(&db), "the kettle is blue");
        assert_eq!(stored_schema_version(&path), Some(LATEST_SCHEMA_VERSION));
        drop(db);
        let db = MemDb::open_read_only(&path).expect("open the upgraded store read-only");
        assert_eq!(kept_memory(&db), "the kettle is blue");
    }

    #[test]
    fn the_step_before_a_read_only_open_upgrades_a_schema_1_store() {
        let path = schema_1_store("read");
        upgrade_older_store(&path).expect("upgrade an older store");
        assert_eq!(stored_schema_version(&path), Some(LATEST_SCHEMA_VERSION));
        let db = MemDb::open(&path).expect("open the upgraded store");
        assert_eq!(kept_memory(&db), "the kettle is blue");
    }

    #[test]
    fn a_newer_store_is_refused_and_left_untouched() {
        let path = schema_1_store("newer");
        let newer = LATEST_SCHEMA_VERSION + 1;
        open_store(&path)
            .expect("open the store file")
            .pragma_update(None, "user_version", newer)
            .expect("mark the store newer");
        let error = MemDb::open(&path)
            .err()
            .expect("a newer store must be refused");
        assert_eq!(
            store_newer_error(&error).map(|refused| refused.found),
            Some(newer)
        );
        assert_eq!(stored_schema_version(&path), Some(newer));
    }
}
