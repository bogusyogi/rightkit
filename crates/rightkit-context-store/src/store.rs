//! Durable cross-run memory — the other half of the learning system.
//!
//! Where the learning harness captures *rules* ("avoid X"), memory captures
//! *experience*: what was attempted for a goal and whether it worked. After
//! each conductor run the memorizer records an entry; before planning the next
//! run, relevant entries are retrieved and injected so the system draws on past
//! experience. Persisted to the `memories` table of the evolution database.

use crate::context_telemetry::append_context_events_on;
use crate::context_telemetry::ContextEvent;
use crate::context_telemetry::ContextEventBatch;
use crate::context_telemetry::ContextEventLink;
use crate::context_telemetry::ContextEventMeasurement;
use crate::context_telemetry::MeasurementValue;
use crate::context_telemetry::OperationAttribution;
use crate::feedback::outcome_str;
use crate::feedback::parse_outcome;
use crate::feedback::FeedbackRecord;
use crate::feedback::FeedbackSource;
use crate::memdb::MemDb;
use rightkit_db::rusqlite;
use rightkit_db::rusqlite::OptionalExtension;
use rightkit_db::rusqlite::TransactionBehavior;
use rightkit_fs::digest::sha256_bytes;
use rightkit_fs::digest::Sha256Hasher;
use rightkit_memory_core::consolidate_dream_memories;
use rightkit_memory_core::ContextTokenAccounting;
use rightkit_memory_core::DreamAgentPolicy;
use rightkit_memory_core::DreamStatus;
use rightkit_memory_core::EffectivenessGate;
use rightkit_memory_core::Embedder;
use rightkit_memory_core::HashEmbedder;
use rightkit_memory_core::LexicalHit;
use rightkit_memory_core::MemoryEdge;
use rightkit_memory_core::MemoryEntry;
use rightkit_memory_core::MemoryGraph;
use rightkit_memory_core::MemoryNode;
use rightkit_memory_core::MemoryRegistry;
use rightkit_memory_core::MemoryRetrievalEvalGate;
use rightkit_memory_core::MemoryRetriever;
use rightkit_memory_core::MemoryTier;
use rightkit_memory_core::MemoryUsageRecord;
use rightkit_memory_core::Outcome;
use rightkit_memory_core::RetrievalTier;
use rightkit_memory_core::RoutingPolicy;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::RwLock;
use std::time::Instant;
use std::time::SystemTime;
use tokio_util::sync::CancellationToken;
const RETRIEVE_LIMIT: usize = 5;

pub const SEMANTIC_THRESHOLD: f32 = 0.30;

const MEMORY_TOKEN_BUDGET: usize = 2000;

const SCOPE_CHAIN_SOFT_BONUS: f32 = 0.02;

const SCOPED_CANDIDATE_FLOOR: usize = 128;

const QUERY_EMBEDDING_CACHE_CAPACITY: usize = 256;
const MAX_MEMORY_BATCH_ITEMS: usize = 64;
const MAX_MEMORY_BATCH_CONTENT_CHARS: usize = 256 * 1024;

/// Cap on the in-RAM effectiveness-history ring buffer (`MemoryStore::effectiveness_history`).
/// Every task outcome pushes rows onto this Vec; before this cap it grew unbounded for the
/// process lifetime and was fully cloned twice per recall. `EffectivenessGate` computes its
/// per-entry effectiveness ratio and veto lookup over whatever is in this buffer, so the cap
/// trades exact lifetime ratio aggregation for a bounded recent-history window: once the cap is
/// hit, the oldest rows are evicted first. Eviction is veto-safe (see `evict_effectiveness_history`
/// below): a row that establishes a verified `Contradicted` veto — `verified && injected &&
/// outcome == Some(Contradicted)`, `MemoryUsageRecord::is_veto`'s predicate — is never dropped,
/// so `should_inject`'s hard veto can never silently age out no matter how old it is. Only the
/// non-veto ratio signal is windowed; that is an accepted, documented approximation — an exact
/// fix would need either unbounded per-entry memory (defeating the point of this cap) or a
/// `cortex-core::EffectivenessGate` signature change to accept pre-aggregated counts, which is
/// out of scope for this bound.
const EFFECTIVENESS_HISTORY_CAP: usize = 20_000;

static MEM_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct QueryEmbeddingCache {
    values: HashMap<String, Vec<f32>>,
    insertion_order: VecDeque<String>,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl QueryEmbeddingCache {
    fn get(&mut self, key: &str) -> Option<Vec<f32>> {
        match self.values.get(key).cloned() {
            Some(value) => {
                self.hits = self.hits.saturating_add(1);
                self.touch(key);
                Some(value)
            }
            None => {
                self.misses = self.misses.saturating_add(1);
                None
            }
        }
    }

    fn insert(&mut self, key: String, value: Vec<f32>) -> Vec<f32> {
        if let Some(existing) = self.values.get(&key).cloned() {
            self.touch(&key);
            return existing;
        }
        while self.values.len() >= QUERY_EMBEDDING_CACHE_CAPACITY {
            let Some(oldest) = self.insertion_order.pop_front() else {
                break;
            };
            if self.values.remove(&oldest).is_some() {
                self.evictions = self.evictions.saturating_add(1);
            }
        }
        self.insertion_order.push_back(key.clone());
        self.values.insert(key, value.clone());
        value
    }

    fn touch(&mut self, key: &str) {
        if let Some(position) = self
            .insertion_order
            .iter()
            .position(|candidate| candidate == key)
        {
            self.insertion_order.remove(position);
        }
        self.insertion_order.push_back(key.to_owned());
    }

    fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "policy": "lru",
            "capacity": QUERY_EMBEDDING_CACHE_CAPACITY,
            "entries": self.values.len(),
            "hits": self.hits,
            "misses": self.misses,
            "evictions": self.evictions,
            "cache_key": "embedding_pipeline_digest:query:sha256(query_text)",
            "invalidation_key": "embedding_pipeline_digest",
            "reused_work": "query_embedding_provider_inference",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemoryEventContext {
    pub surface: String,
    pub session_id: Option<String>,
    pub turn_id: Option<String>,
    pub trace_id: Option<String>,
}

/// Optional lifecycle metadata supplied by every public memory authoring surface.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryLifecycleInputV1 {
    pub effective_from_ms: Option<i64>,
    pub effective_until_ms: Option<i64>,
    pub expires_at_ms: Option<i64>,
    pub review_after_ms: Option<i64>,
    pub priority_class: Option<String>,
    pub confidence: Option<f64>,
    pub confidence_basis: Option<String>,
    pub supersedes: Option<String>,
    pub authority: Option<String>,
    pub influence_class: Option<String>,
}

impl MemoryLifecycleInputV1 {
    pub fn validate(&self) -> Result<(), String> {
        for value in [
            self.effective_from_ms,
            self.effective_until_ms,
            self.expires_at_ms,
            self.review_after_ms,
        ] {
            if value.is_some_and(|timestamp| timestamp < 0) {
                return Err("lifecycle timestamps must be non-negative milliseconds".into());
            }
        }
        if self
            .effective_from_ms
            .zip(self.effective_until_ms)
            .is_some_and(|(from, until)| from >= until)
        {
            return Err("effective_from_ms must precede effective_until_ms".into());
        }
        if self
            .confidence
            .is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value))
        {
            return Err("confidence must be within 0..=1".into());
        }
        if self
            .priority_class
            .as_deref()
            .is_some_and(|value| !matches!(value, "normal" | "protected"))
        {
            return Err("priority_class must be normal or protected".into());
        }
        if self
            .confidence_basis
            .as_ref()
            .is_some_and(|value| value.trim().is_empty() || value.len() > 1024)
        {
            return Err("confidence_basis is invalid".into());
        }
        if let Some(authority) = self.authority.as_deref() {
            if !matches!(authority, "A0" | "A1" | "A2" | "A3" | "A4" | "A5") {
                return Err("authority must be A0..=A5".into());
            }
        }
        if self
            .influence_class
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
        {
            return Err("influence_class must be non-empty when provided".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningUpdateTargetV1 {
    pub memory_id: String,
    pub content_sha256: String,
    pub delta_micros: i64,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningExperimentV1 {
    pub schema_version: u32,
    pub experiment_id: String,
    pub policy_version: String,
    pub policy_activation_sha256: String,
    pub task_class: String,
    pub observed_since: String,
    pub observed_through: String,
    pub min_per_cohort: u32,
    pub min_effect_bps: i32,
    pub targets: Vec<LearningUpdateTargetV1>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningPromotionReceiptV1 {
    pub schema_version: u32,
    pub experiment_id: String,
    pub evidence_sha256: String,
    pub control_count: u32,
    pub control_success: u32,
    pub candidate_count: u32,
    pub candidate_success: u32,
    pub effect_bps: i32,
    pub disposition: String,
    pub reason_code: String,
    pub applied_count: u32,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryBatchRequest {
    pub batch_id: String,
    pub items: Vec<MemoryBatchItem>,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryBatchItem {
    pub item_id: String,
    pub name: String,
    pub content: String,
    pub scope: String,
    pub tier: String,
    pub artifact_family: String,
    pub producer: String,
    pub record_type: String,
    pub client: String,
    pub session_id: String,
    #[serde(default)]
    pub turn_id: String,
    pub trace_id: String,
    #[serde(default)]
    pub source_ids: Vec<String>,
    #[serde(default, flatten)]
    pub lifecycle: MemoryLifecycleInputV1,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct MemoryBatchItemReceipt {
    pub item_id: String,
    pub memory_id: String,
    pub status: String,
    pub artifact_family: String,
    pub producer: String,
    pub record_type: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct MemoryBatchReceipt {
    pub batch_id: String,
    pub inserted: usize,
    pub duplicates: usize,
    pub complete: bool,
    pub receipts: Vec<MemoryBatchItemReceipt>,
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryBatchError {
    #[error("invalid memory batch: {0}")]
    Invalid(String),
    #[error("batch_id conflicts with an existing canonical request")]
    Conflict,
    #[error("memory batch persistence failed: {0}")]
    Persist(String),
}

pub struct AdmissionNearDuplicateHit {
    pub existing_id: String,
    pub similarity: f64,
    pub exact: bool,
    pub semantic: bool,
    pub material_difference: bool,
}

impl AdmissionNearDuplicateHit {
    /// Whether the text says what the existing memory says, so that it joins it. Otherwise the two
    /// are in conflict, and the text is kept in quarantine.
    fn is_duplicate(&self) -> bool {
        !self.material_difference
            && (self.semantic
                || self.exact
                || self.similarity >= MemoryStore::ADMISSION_PREFILTER_DUPLICATE_THRESHOLD)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum AdmissionDispositionV1 {
    Inserted {
        id: String,
    },
    NoOp {
        existing_id: String,
    },
    UpdateMetadataOnly {
        existing_id: String,
    },
    ConflictQuarantined {
        candidate_id: String,
        conflicts_with: String,
        similarity: f64,
    },
}

/// The start of the error for a text that was put in quarantine instead of being stored.
pub const ADMISSION_CONFLICT: &str = "admission conflict: ";

#[derive(Clone, Copy)]
pub struct PendingAgentSourceRow<'a> {
    pub request_id: &'a str,
    pub repository_id: &'a str,
    pub scope_id: &'a str,
    pub caller_id: &'a str,
    pub raw_body: &'a [u8],
    pub raw_sha256: &'a str,
    pub caller_input_json: &'a str,
}

pub(crate) struct TasteCanonicalPoolGuard {
    expected_sha256: String,
    excluded_record_payloads: BTreeMap<String, String>,
}

/// Content-free, replayable lifecycle transition for one memory row.
///
/// `event_id` is the idempotency key. A supersession is deliberately one-to-one:
/// the old row becomes terminal and points at one verified replacement.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryLifecycleEventV1 {
    pub event_id: String,
    pub kind: MemoryLifecycleKind,
    pub subject_id: String,
    pub replacement_id: String,
    pub scope_id: String,
    pub effective_at_ms: i64,
    pub actor: String,
    pub authority: String,
    pub reason_ref: String,
    pub origin_event_uid: String,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryLifecycleKind {
    Superseded,
}

/// One row whose review clock has expired. Read-only evidence for the CTX-010
/// time trigger: surfacing review-due never mutates authority, lifecycle
/// state, or recall eligibility.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleReviewDueV1 {
    pub memory_id: String,
    pub scope_id: String,
    pub authority: String,
    pub lifecycle_state: String,
    pub review_after_ms: Option<i64>,
    pub expires_at_ms: Option<i64>,
    pub reason: String,
}

pub const LIFECYCLE_REVIEW_SIGNAL_ORIGINS: &[&str] =
    &["ledger", "blueprint", "pull", "push", "adapt", "membrane"];

/// CTX-010 intake record: one externally-originated "this changed, review it"
/// signal handed to Cortex by another Membrane subsystem.
///
/// This is an ENQUEUE-ONLY seam. Recording a signal appends one row to
/// `cortex_lifecycle_review_signals_v1` and touches nothing else: content,
/// authority, `lifecycle_state` and `superseded_by` of the target record are
/// never read-modified-written by this path. Time (and now an external
/// observation) triggers review; neither rewrites authority.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleReviewSignalV1 {
    /// Originating subsystem; must be one of [`LIFECYCLE_REVIEW_SIGNAL_ORIGINS`].
    pub origin_subsystem: String,
    /// Target record id, when the origin knows the exact record.
    pub memory_id: Option<String>,
    /// Target scope, when the origin only knows the affected scope. At least
    /// one of `memory_id`/`scope_id` must be present.
    pub scope_id: Option<String>,
    /// Why the origin believes a review is owed (free text, bounded).
    pub reason: String,
    /// When the origin observed the change, in epoch milliseconds.
    pub observed_at_ms: i64,
    /// Optional delivery-identity override. Leave EMPTY in the normal case:
    /// the key is then derived from the signal's own identity (origin, target,
    /// reason, observed time) by
    /// [`derive_lifecycle_review_signal_key`], so two semantically identical
    /// signals collide into one enqueued review no matter what a transport
    /// calls them, and two different signals can never collide.
    ///
    /// A non-empty value must equal the derived key. A mismatch is refused
    /// with `lifecycle_review_signal_idempotency_conflict`; it is never
    /// swallowed as a duplicate, so a key reused across two different signals
    /// cannot suppress the second one.
    #[serde(default)]
    pub idempotency_key: String,
}

/// Trusted execution identity for lifecycle mutations.  This is deliberately
/// constructed outside request JSON (manifest/startup lease/loopback), so a
/// caller cannot self-assert actor or authority in a mutation body.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedMemoryActor {
    pub actor: String,
    pub authority: String,
    pub origin: String,
    pub session_id: String,
    pub trace_id: String,
}

impl VerifiedMemoryActor {
    pub fn from_execution_context(
        actor: &str,
        authority: &str,
        origin: &str,
        session_id: &str,
        trace_id: &str,
    ) -> Result<Self, String> {
        let actor = actor.trim();
        let authority = authority.trim();
        let origin = origin.trim();
        if actor.is_empty() || session_id.trim().is_empty() || trace_id.trim().is_empty() {
            return Err("verified actor, session_id, and trace_id are required".into());
        }
        if !matches!(origin, "manifest" | "startup_lease" | "loopback") {
            return Err("lifecycle origin is not a verified execution context".into());
        }
        if !matches!(authority, "A1" | "A2" | "A3" | "A4" | "A5") {
            return Err(
                "lifecycle authority must be verified (A1..=A5); A0 is not accepted".into(),
            );
        }
        if !valid_registry_token(actor)
            || !valid_registry_token(session_id)
            || !valid_registry_token(trace_id)
        {
            return Err("verified actor fields contain invalid tokens".into());
        }
        Ok(Self {
            actor: actor.into(),
            authority: authority.into(),
            origin: origin.into(),
            session_id: session_id.into(),
            trace_id: trace_id.into(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryLifecycleOperation {
    Create,
    Update,
    Supersede,
    Forget,
    Consolidate,
    Quarantine,
    Review,
    Explain,
    Restore,
}

/// Content-free operation descriptor.  Actor/provenance is supplied by
/// [`VerifiedMemoryActor`], never by this descriptor.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryLifecycleOperationV1 {
    pub operation: MemoryLifecycleOperation,
    pub memory_id: String,
    pub replacement_id: Option<String>,
    pub scope_id: Option<String>,
    pub expected_content_sha256: Option<String>,
    pub reason_ref: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub tier: Option<MemoryTier>,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryLifecycleReceiptV1 {
    pub schema: &'static str,
    pub operation: MemoryLifecycleOperation,
    pub memory_id: String,
    pub status: String,
    pub reversible: bool,
    pub actor: String,
    pub authority: String,
    pub origin: String,
    pub session_id: String,
    pub trace_id: String,
    pub reason_ref: String,
}

/// Arguments of `superseded`.
pub struct SupersededArgs {
    pub event_id: String,
    pub subject_id: String,
    pub replacement_id: String,
    pub scope_id: String,
    pub effective_at_ms: i64,
    pub actor: String,
    pub authority: String,
    pub reason_ref: String,
    pub origin_event_uid: String,
}

impl MemoryLifecycleEventV1 {
    pub fn superseded(args: SupersededArgs) -> Self {
        let SupersededArgs {
            event_id,
            subject_id,
            replacement_id,
            scope_id,
            effective_at_ms,
            actor,
            authority,
            reason_ref,
            origin_event_uid,
        } = args;
        Self {
            event_id: event_id.into(),
            kind: MemoryLifecycleKind::Superseded,
            subject_id: subject_id.into(),
            replacement_id: replacement_id.into(),
            scope_id: scope_id.into(),
            effective_at_ms,
            actor: actor.into(),
            authority: authority.into(),
            reason_ref: reason_ref.into(),
            origin_event_uid: origin_event_uid.into(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryLifecycleError {
    #[error("invalid lifecycle event: {0}")]
    Invalid(String),
    #[error("lifecycle subject does not exist: {0}")]
    MissingSubject(String),
    #[error("lifecycle replacement does not exist: {0}")]
    MissingReplacement(String),
    #[error("lifecycle supersession requires subject and replacement in the same scope")]
    CrossScope,
    #[error("lifecycle supersession cannot target itself")]
    SelfSupersession,
    #[error("lifecycle supersession would create a cycle")]
    Cycle,
    #[error("lifecycle subject is not active or already has a replacement")]
    SubjectNotActive,
    #[error("lifecycle event id conflicts with an existing event: {0}")]
    EventConflict(String),
    #[error("lifecycle persistence failed: {0}")]
    Persist(#[from] rusqlite::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryPriorityError {
    #[error("priority target does not exist: {0}")]
    Missing(String),
    #[error("priority class is invalid: {0}")]
    InvalidClass(String),
    #[error("priority write is not authorized for actor={0} authority={1}")]
    Unauthorized(String, String),
    #[error("priority reason reference is required")]
    MissingReason,
    #[error("priority persistence failed: {0}")]
    Persist(#[from] rusqlite::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MemoryRecordMetadata {
    artifact_family: String,
    producer: String,
    record_type: String,
}

impl Default for MemoryRecordMetadata {
    fn default() -> Self {
        Self {
            artifact_family: "memory".into(),
            producer: "manual".into(),
            record_type: "memory".into(),
        }
    }
}

/// CTX-004 sensitivity vocabulary. These are the values a Cortex *write path*
/// binds; `rightkit_memory_store::memdb::UNAVAILABLE_LEGACY` is deliberately NOT one of
/// them — that marker means exactly "this row was written before the column
/// existed" and no admission may ever produce it.
///
/// There is no content classifier (no DLP/PII scanner) anywhere on the Cortex
/// admission path in this repository today, so admission cannot honestly claim
/// a record is "public" or "confidential" from its bytes. What admission *does*
/// know is disposition: a record parked in `memory_quarantine` is held out of
/// normal recall pending human review, which is a conservative restriction the
/// write path can state as fact.
pub const SENSITIVITY_RESTRICTED: &str = "restricted";
/// Bound when admission has no signal that determines sensitivity. Explicit and
/// distinct from `UNAVAILABLE_LEGACY`: it asserts "a writer looked and no
/// available signal classified this record", not "nobody ever looked".
pub const SENSITIVITY_UNCLASSIFIED: &str = "unclassified";

/// CTX-004 derivation marker for a record admitted with no parent: a direct
/// authored/observed write. This is not a guess — the admission genuinely has
/// no lineage, and saying so explicitly is what the atom requires.
pub const DERIVATION_ORIGINAL: &str = "original";

#[derive(Clone, Debug, serde::Serialize)]
pub struct RelationshipGraphNode {
    pub id: String,
    pub tier: String,
    pub scope: String,
    pub state: String,
    pub weight: u32,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct RelationshipGraphEdge {
    pub source: String,
    pub target: String,
    pub kind: String,
    pub score: f32,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct RelationshipGraph {
    pub schema_version: u32,
    pub nodes: Vec<RelationshipGraphNode>,
    pub edges: Vec<RelationshipGraphEdge>,
    pub completeness: CortexCompletenessV1,
}

/// Shared Cortex result envelope. Lower-bound counts are observations, never
/// claims that an unvisited tail contains zero records.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CortexCompletenessState {
    Exact,
    LowerBound,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CortexCompletenessV1 {
    pub schema_version: u32,
    pub state: CortexCompletenessState,
    pub causes: Vec<String>,
    pub considered_count: usize,
    pub returned_count: usize,
    pub dropped_count: usize,
    pub counts_exact: bool,
}

impl CortexCompletenessV1 {
    pub fn exact(considered: usize, returned: usize, dropped: usize) -> Self {
        Self {
            schema_version: 1,
            state: CortexCompletenessState::Exact,
            causes: Vec::new(),
            considered_count: considered,
            returned_count: returned,
            dropped_count: dropped,
            counts_exact: true,
        }
    }

    pub fn lower_bound(
        cause: impl Into<String>,
        considered: usize,
        returned: usize,
        dropped: usize,
    ) -> Self {
        Self {
            schema_version: 1,
            state: CortexCompletenessState::LowerBound,
            causes: vec![cause.into()],
            considered_count: considered,
            returned_count: returned,
            dropped_count: dropped,
            counts_exact: false,
        }
    }

    pub fn is_exact(&self) -> bool {
        self.state == CortexCompletenessState::Exact
    }
}

/// Completeness cause of a lexical recall that the registry scan, not the FTS5 projection,
/// answered (`MemoryStore::recall_lexical_bounded_explicit`). Informational: it does not make the
/// answer incomplete, and it is not an omission or a source warning.
pub const LEXICAL_SCAN_FALLBACK_CAUSE: &str = "lexical_scan_fallback";

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CortexResultPage<T> {
    pub schema_version: u32,
    pub items: Vec<T>,
    pub completeness: CortexCompletenessV1,
}

#[derive(Clone, Debug)]
pub struct ScoredRecallHit {
    pub entry: MemoryEntry,
    pub score: f32,
    pub origin: &'static str,
}

const MAX_TASTE_DELIVERY_CANDIDATES: usize = 128;

#[derive(Clone, Debug)]
pub struct TasteDeliveryInventoryV1 {
    pub candidates: Vec<rightkit_adapt::delivery::PreferenceDeliveryCandidateV1>,
    pub memory_ids: HashSet<String>,
    pub record_versions: BTreeMap<String, String>,
    bindings: BTreeMap<String, (String, String)>,
}

impl TasteDeliveryInventoryV1 {
    pub fn memory_id_for_record(&self, record_id: &str) -> Option<&str> {
        self.bindings
            .get(record_id)
            .map(|(memory_id, _)| memory_id.as_str())
    }

    pub fn scope_for_record(&self, record_id: &str) -> Option<&str> {
        self.bindings
            .get(record_id)
            .map(|(_, scope_id)| scope_id.as_str())
    }
}

#[derive(Clone, Debug)]
pub struct TasteDeliveryAttributionV1 {
    pub client: String,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub trace_id: String,
    pub traffic_class: String,
}

/// One typed normal-recall result. Temporal facts stay structured so object
/// values never enter memory text or bypass scope/lifecycle admission.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecallResult {
    Memory {
        entry: MemoryEntry,
        score: f32,
    },
    Temporal {
        fact: rightkit_memory_store::TemporalFact,
        score: f32,
    },
}

/// Content-free wall-clock decomposition for the live memory-candidate lane.
/// Values are observational only and never affect retrieval or ranking.
#[derive(Clone, Copy, Debug, Default)]
pub struct RecallStageElapsed {
    pub embed_ms: f64,
    pub recall_ms: f64,
    pub rank_ms: f64,
}

impl MemoryEventContext {
    pub fn new(surface: &str) -> Self {
        let surface = surface.trim();
        let surface = if surface.is_empty() {
            "unknown".to_string()
        } else {
            surface.chars().take(64).collect()
        };
        let trace_id = Some(rightkit_logs::identity::random_uuid());
        Self {
            session_id: Some(opaque_correlation_token(
                &format!("system-session:{surface}"),
                "session",
            )),
            surface,
            turn_id: None,
            trace_id,
        }
    }

    pub fn with_session(mut self, session_id: &str) -> Self {
        self.session_id = nonempty_bounded(session_id, 160)
            .map(|value| opaque_correlation_token(&value, "session"));
        self
    }

    pub fn with_trace(mut self, trace_id: &str) -> Self {
        self.trace_id =
            nonempty_bounded(trace_id, 160).map(|value| opaque_correlation_token(&value, "trace"));
        self
    }

    pub fn with_turn(mut self, turn_id: &str) -> Self {
        self.turn_id =
            nonempty_bounded(turn_id, 160).map(|value| opaque_correlation_token(&value, "turn"));
        self
    }

    pub fn from_environment(fallback_surface: &str) -> Self {
        let surface = crate::paths::host_env("CLIENT")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| fallback_surface.to_string());
        let mut context = Self::new(&surface);
        let session = crate::paths::host_env("SESSION_ID")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                std::env::var("CODEX_THREAD_ID")
                    .ok()
                    .filter(|value| !value.trim().is_empty())
            })
            .or_else(|| Some(rightkit_logs::identity::random_uuid()));
        if let Some(session) = session.as_deref() {
            context = context.with_session(session);
        }
        let trace = crate::paths::host_env("TRACE_ID")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| Some(rightkit_logs::identity::random_uuid()))
            .or_else(|| context.trace_id.clone());
        if let Some(trace) = trace.as_deref() {
            context = context.with_trace(trace);
        }
        let turn = crate::paths::host_env("TURN_ID")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| trace.clone());
        if let Some(turn) = turn.as_deref() {
            context = context.with_turn(turn);
        }
        context
    }
}

impl Default for MemoryEventContext {
    fn default() -> Self {
        Self::from_environment("library")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalLifecycleStage {
    Validation,
    Embedding,
    Commit,
    Provider,
}

#[derive(Clone, Copy)]
struct LifecycleBase<'a> {
    attribution: &'a OperationAttribution,
    ts: &'a str,
    context: &'a MemoryEventContext,
    metadata: &'a MemoryRecordMetadata,
    operation: &'a str,
    scope_id: Option<&'a str>,
    memory_id: Option<&'a str>,
    quantity: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct MemoryEvent<'a> {
    kind: &'a str,
    memory_id: Option<&'a str>,
    scope_id: Option<&'a str>,
    context: &'a MemoryEventContext,
    quantity: usize,
    metadata: Option<&'a MemoryRecordMetadata>,
}

#[derive(Clone, Debug)]
pub struct MemoryHealth {
    pub ok: bool,
    pub embedder_dim: usize,
    pub embedder_model: &'static str,
    pub embedder_fingerprint: String,
    pub embedder_issue: Option<String>,
    pub embedder_provider: Option<rightkit_memory_core::EmbedProviderReport>,
    pub model: crate::resident_model::ModelStatus,
    pub writes_enabled: bool,
    pub last_persist_error: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillIndexEntry {
    pub name: String,
    pub description: String,
    pub body_hash: String,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillsSnapshot {
    pub schema_version: u32,
    pub generation: String,
    pub skills: Vec<SkillIndexEntry>,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillResolvedRead {
    pub schema_version: u32,
    pub name: String,
    pub body: String,
    pub stored_body_hash: String,
    pub resolved_body_hash: String,
    pub restored_privacy_values: usize,
    pub unresolved_privacy_values: usize,
    pub completeness: CortexCompletenessV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelReadiness {
    NotShipped,
    Off,
    NotRequested,
    Downloading,
    Loading,
    FetchFailed,
    InUse,
    VerifyFailed,
    RuntimeMissing,
    LoadFailed,
    ParityFailed,
    Ready,
}

impl ModelReadiness {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotShipped => "not_shipped",
            Self::Off => "off",
            Self::NotRequested => "not_requested",
            Self::Downloading => "downloading",
            Self::Loading => "loading",
            Self::FetchFailed => "fetch_failed",
            Self::InUse => "in_use",
            Self::VerifyFailed => "verify_failed",
            Self::RuntimeMissing => "runtime_missing",
            Self::LoadFailed => "load_failed",
            Self::ParityFailed => "parity_failed",
            Self::Ready => "ready",
        }
    }

    pub fn is_temporary(self) -> bool {
        matches!(
            self,
            Self::NotRequested
                | Self::Downloading
                | Self::Loading
                | Self::FetchFailed
                | Self::InUse
        )
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::NotShipped => {
                "There is no search model for this system. Search matches words, not meaning."
            }
            Self::Off => "The search model is turned off. Search matches words, not meaning.",
            Self::NotRequested => {
                {
 static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| ["The search model loads when memory is searched while ", crate::paths::HOST_NAME, " is running, and unloads after a few idle minutes. Until it is loaded search matches words."].concat());
 TEXT.as_str()
 }
            }
            Self::Downloading => {
                "The search model is downloading. Until it is ready search matches words."
            }
            Self::Loading => "The search model is loading. Until it is ready search matches words.",
            Self::FetchFailed => {
                {
 static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| ["The search model could not be downloaded. Search matches words, and ", crate::paths::HOST_NAME, " tries again later."].concat());
 TEXT.as_str()
 }
            }
            Self::InUse => {
                {
 static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| ["Another app is using the search model. Search matches words, and ", crate::paths::HOST_NAME, " tries again later."].concat());
 TEXT.as_str()
 }
            }
            Self::VerifyFailed => {
                {
 static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| ["The search model files are incomplete or damaged. Search matches words until ", crate::paths::HOST_NAME, " restarts and checks them again."].concat());
 TEXT.as_str()
 }
            }
            Self::RuntimeMissing => {
                {
 static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| ["A file the search model needs is missing from this install. Reinstall ", crate::paths::HOST_NAME, "."].concat());
 TEXT.as_str()
 }
            }
            Self::LoadFailed => {
                "The search model did not load. Search matches words. The memory service log has the error."
            }
            Self::ParityFailed => {
                "The search model loaded but its results do not match the reference. Search matches words."
            }
            Self::Ready => "The search model is loaded. Search matches meaning as well as words.",
        }
    }

    pub fn line(self) -> String {
        format!("model: {}", self.code())
    }

    /// The `model` object in `membrane status --json`.
    pub fn status_json(self) -> serde_json::Value {
        serde_json::json!({
            "state": self.code(),
            "temporary": self.is_temporary(),
            "reason": self.reason(),
            "lexicalFallback": self != Self::Ready,
        })
    }
}

/// The readiness this build reports. No semantic model ships with the host app yet (A7): retrieval is
/// lexical and graph-only until `rightkit-models` serves one and the resident fetches it into
/// `state/models/`. Nothing in this build loads or expects model files, so the state is
/// `NotShipped`: persistent by design, not a fault (#433).
pub const MODEL_READINESS: ModelReadiness = ModelReadiness::NotShipped;

#[derive(Default)]
pub(crate) struct AdmitOptions<'a> {
    supplied_metadata: Option<&'a MemoryRecordMetadata>,
    admission_receipt: Option<(&'a str, &'a str)>,
    extra_keywords: &'a [String],
    pending_source: Option<PendingAgentSourceRow<'a>>,
    /// A person asked for this text: it stands beside whatever it is close to.
    reviewed: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct PutRecord<'a> {
    pub name: &'a str,
    pub content: &'a str,
    pub scope: &'a str,
    pub tier: MemoryTier,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FactValue {
    pub record_id: String,
    pub object: serde_json::Value,
    pub authority: String,
    pub superseded_by: Option<String>,
    pub invalid_at: Option<String>,
}

macro_rules! fact_value {
    ($record:expr) => {{
        let record = &$record;
        FactValue {
            record_id: record.record_id.clone(),
            object: record.object.clone(),
            authority: record.authority.clone(),
            superseded_by: record.superseded_by.clone(),
            invalid_at: record.invalid_at.clone(),
        }
    }};
}

mod admission_erasure_backup;
mod admission_primitives;
mod export_listing;
mod learning_feedback;
mod recall_search;
mod telemetry_batch;
pub(crate) use admission_primitives::log_memory_event;
pub(crate) use admission_primitives::log_memory_event_with_meta;
pub(crate) use admission_primitives::metadata_for_on;
pub use admission_primitives::{
    admission_material_difference, claims_reserved_adapt_authority, classify_sensitivity,
    content_hash, db_path, diagnostic_node, dream_database_digest, dream_registry_digest,
    embedding_to_quantized_blob, evict_effectiveness_history, expired_curation_ids_on,
    finish_lexical_recall, identified_vector_path, legacy_put_result, lifecycle_visible_ids_among,
    memory_batch_item_hash, memory_batch_request_hash, memory_batch_tier, nonempty_bounded,
    normalized_session, opaque_token, purge_all_identified_vectors, quantized_blob_to_embedding,
    recall_eligible_ids_among, recall_eligible_ids_on, registry_token,
    skill_frontmatter_description, stable_artifact_id, taste_authority, taste_influence,
    utility_recall_score, valid_opaque_id, valid_registry_token, validate_embedding,
};
pub use admission_primitives::{
    derive_lifecycle_review_signal_key, operation_attribution_for_store, provenance_support_count,
    read_skill_library,
};
pub use admission_primitives::{
    joined_answer, opaque_correlation_token, purge_identified_vector,
    restore_skill_privacy_placeholders, workspace_root_for_store,
};
pub use export_listing::refuse_secret_material;
pub use export_listing::{
    backup_quarantine_row_from_row, backup_row_from_row, cortex_backup_digest, keywords_of,
    restore_backup_row, sanitize_memory_id,
};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FactStatus {
    pub current: Vec<FactValue>,
    pub superseded: Vec<FactValue>,
    pub disputed: Vec<FactValue>,
}

#[derive(Clone, Copy)]
pub struct RecallWindow {
    pub as_of_ms: i64,
    pub include_expired: bool,
    pub graph_enabled: Option<bool>,
}

#[derive(Clone, Copy)]
pub struct ExternalOutcome<'a> {
    pub stage: ExternalLifecycleStage,
    pub status: &'a str,
    pub reason_code: &'a str,
}

#[derive(Clone, Copy)]
pub struct ExternalRecord<'a> {
    pub memory_id: Option<&'a str>,
    pub scope_id: Option<&'a str>,
    pub artifact_family: &'a str,
    pub producer: &'a str,
}

#[derive(Clone, Copy)]
pub struct RecordOrigin<'a> {
    pub artifact_family: &'a str,
    pub producer: &'a str,
    pub record_type: &'a str,
}

#[derive(Clone, Copy)]
pub struct Provenance<'a> {
    pub updated_at: &'a str,
    pub source_ids: &'a [String],
}

impl MemoryStore {
    pub fn temporal_facts(&self) -> rightkit_memory_store::TemporalFactStore {
        rightkit_memory_store::TemporalFactStore::new(self.db.clone())
    }

    pub fn fact_status(
        &self,
        scopes: &[String],
        subject: &str,
        predicate: &str,
        as_of: &str,
    ) -> Result<FactStatus, String> {
        if scopes.is_empty() {
            return Err("fact_status_scope_required".into());
        }
        let facts = self.temporal_facts();
        let outcome = facts.query_validity(
            scopes.to_vec(),
            subject.to_owned(),
            predicate.to_owned(),
            as_of.to_owned(),
        )?;
        let mut status = FactStatus::default();
        if let Some(conflict) = outcome.conflict {
            for id in &conflict.record_ids {
                for record in facts.lineage(id)? {
                    if record.record_id == *id {
                        status.disputed.push(fact_value!(record));
                    }
                }
            }
            status
                .disputed
                .sort_by(|a, b| a.record_id.cmp(&b.record_id));
            status.disputed.dedup_by(|a, b| a.record_id == b.record_id);
            return Ok(status);
        }
        for record in &outcome.records {
            for member in facts.lineage(&record.record_id)? {
                let value = fact_value!(member);
                if member.record_id == record.record_id {
                    status.current.push(value);
                } else if member.superseded_by.is_some() || member.invalid_at.is_some() {
                    status.superseded.push(value);
                }
            }
        }
        Ok(status)
    }

    /// Compose ordinary memory recall with an explicitly scoped temporal query.
    /// Temporal facts use the same caller scope chain and fixed as-of instant;
    /// callers must opt into this typed lane rather than receiving content-free
    /// facts accidentally through text recall.
    pub fn recall_typed_at(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        as_of_ms: i64,
        include_expired: bool,
        temporal: Option<rightkit_memory_store::TemporalFactQuery>,
    ) -> Vec<RecallResult> {
        let mut out = Vec::new();
        if let Some(mut request) = temporal {
            if request.scope_chain.is_empty() {
                request.scope_chain = scopes.to_vec();
            }
            if request
                .scope_chain
                .iter()
                .any(|scope| !scopes.contains(scope))
            {
                return self
                    .recall_scored_at(query, limit, scopes, as_of_ms, include_expired)
                    .into_iter()
                    .map(|(entry, score)| RecallResult::Memory { entry, score })
                    .collect();
            }
            if let Ok(facts) = self.temporal_facts().query(request) {
                for fact in facts {
                    if out.len() >= limit {
                        break;
                    }
                    out.push(RecallResult::Temporal { fact, score: 1.0 });
                }
            }
        }
        let memory_limit = limit.saturating_sub(out.len());
        out.extend(
            self.recall_scored_at(query, memory_limit, scopes, as_of_ms, include_expired)
                .into_iter()
                .map(|(entry, score)| RecallResult::Memory { entry, score }),
        );
        out
    }

    pub fn recall_typed_bounded(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        temporal: Option<rightkit_memory_store::TemporalFactQuery>,
        graph_enabled: bool,
        cancellation: &CancellationToken,
    ) -> CortexResultPage<RecallResult> {
        if limit == 0 {
            return CortexResultPage {
                schema_version: 1,
                items: Vec::new(),
                completeness: CortexCompletenessV1::exact(0, 0, 0),
            };
        }
        if cancellation.is_cancelled() {
            return CortexResultPage {
                schema_version: 1,
                items: Vec::new(),
                completeness: CortexCompletenessV1::lower_bound("cancelled", 0, 0, 0),
            };
        }
        let temporal_slots =
            usize::from(temporal.is_some()) * (limit / 5).clamp(1, 8).min(limit.saturating_sub(1));
        let mut items = Vec::with_capacity(limit);
        let mut causes = Vec::new();
        let mut considered = 0usize;
        let mut dropped = 0usize;

        if let Some(mut request) = temporal {
            if request.scope_chain.is_empty() {
                request.scope_chain = scopes.to_vec();
            }
            if request
                .scope_chain
                .iter()
                .any(|scope| !scopes.contains(scope))
            {
                causes.push("temporal_scope_rejected".to_owned());
            } else if !cancellation.is_cancelled() {
                match self.temporal_facts().query(request) {
                    Ok(facts) => {
                        considered += facts.len().min(temporal_slots.saturating_add(1));
                        dropped += facts.len().saturating_sub(temporal_slots);
                        items.extend(
                            facts
                                .into_iter()
                                .take(temporal_slots)
                                .map(|fact| RecallResult::Temporal { fact, score: 1.0 }),
                        );
                        if dropped > 0 {
                            causes.push("temporal_ceiling_truncated".to_owned());
                        }
                    }
                    Err(_) => causes.push("temporal_unavailable".to_owned()),
                }
            }
        }

        let memory_slots = limit.saturating_sub(items.len());
        let (memory_hits, _, memory_completeness) = self.recall_scored_detailed_timed_cancellable(
            query,
            memory_slots,
            scopes,
            graph_enabled,
            cancellation,
        );
        considered += memory_completeness.considered_count;
        dropped += memory_completeness.dropped_count;
        causes.extend(memory_completeness.causes);
        items.extend(memory_hits.into_iter().map(|hit| RecallResult::Memory {
            entry: hit.entry,
            score: hit.score,
        }));
        let completeness = if causes.is_empty() {
            CortexCompletenessV1::exact(considered, items.len(), dropped)
        } else {
            CortexCompletenessV1 {
                schema_version: 1,
                state: CortexCompletenessState::LowerBound,
                causes,
                considered_count: considered,
                returned_count: items.len(),
                dropped_count: dropped,
                counts_exact: false,
            }
        };
        CortexResultPage {
            schema_version: 1,
            items,
            completeness,
        }
    }
    fn embed_query_cached(&self, text: &str) -> Vec<f32> {
        crate::resident_model::request();
        let pipeline = self.embedder.pipeline_fingerprint();
        let key = format!("{}:{}:{}", pipeline.digest, "query", content_hash(text));
        if let Some(vector) = self
            .query_embedding_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&key)
        {
            return vector;
        }
        match self.embedder.try_embed_query(text) {
            Ok(vector) => self
                .query_embedding_cache
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(key, vector),
            Err(error) => {
                self.persist_error(format!("query embedding failed: {error}"));
                vec![0.0; self.embedder.dim()]
            }
        }
    }

    fn embed_for_write(&self, text: &str) -> Result<Vec<f32>, String> {
        let vector = self
            .embedder
            .try_embed(text)
            .map_err(|e| self.persist_error(format!("embedding failed: {e}")))?;
        validate_embedding(vector, self.embedder.dim()).map_err(|e| self.persist_error(e))
    }

    fn embed_for_write_batch(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, String> {
        let vectors = self
            .embedder
            .try_embed_batch(texts)
            .map_err(|e| self.persist_error(format!("batch embedding failed: {e}")))?;
        if vectors.len() != texts.len() {
            return Err(self.persist_error(format!(
                "batch embedding count mismatch: expected {}, got {}",
                texts.len(),
                vectors.len()
            )));
        }
        vectors
            .into_iter()
            .map(|vector| {
                validate_embedding(vector, self.embedder.dim()).map_err(|e| self.persist_error(e))
            })
            .collect()
    }
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct SkillLibraryIngest {
    pub library_version: String,
    pub manifest_sha256: String,
    pub ingested: usize,
    pub pruned: usize,
    pub refused: Vec<String>,
}

pub struct SkillLibraryEntry {
    pub id: String,
    pub version: String,
    pub digest: String,
    pub path: String,
    pub description: String,
    pub skill_md_sha256: String,
}

pub struct SkillLibraryEntries {
    pub version: String,
    pub manifest_sha256: String,
    pub skills: Vec<SkillLibraryEntry>,
}

impl SkillLibraryEntry {
    pub fn verified_body(&self, library_root: &Path) -> Option<String> {
        let library_dir = std::fs::canonicalize(library_root.join("library")).ok()?;
        let path = std::fs::canonicalize(library_root.join(&self.path).join("SKILL.md")).ok()?;
        if !path.starts_with(&library_dir) {
            return None;
        }
        let body = std::fs::read_to_string(&path).ok()?.replace("\r\n", "\n");
        (sha256_bytes(body.as_bytes()) == self.skill_md_sha256).then_some(body)
    }
}

const IDENTIFIED_VECTOR_FILE_SUFFIX: &str = ".vectors.sqlite3";
const IDENTIFIED_VECTOR_FORM: &str = "f32";

type DreamSnapshotRow = (String, String, String, String, u64, String, i64, String);

const RECALL_ELIGIBILITY_ID_CHUNK: usize = 900;

#[derive(Debug, Clone)]
struct MtimeLock {
    path: Option<PathBuf>,
    observed: Option<SystemTime>,
}

impl MtimeLock {
    fn acquire(path: Option<PathBuf>) -> Self {
        let observed = path
            .as_deref()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        Self { path, observed }
    }

    fn verify(&self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let current = std::fs::metadata(path)
            .map_err(|e| format!("memory DB mtime-lock metadata failed: {e}"))?
            .modified()
            .map_err(|e| format!("memory DB mtime-lock modified time failed: {e}"))?;
        if Some(current) == self.observed {
            Ok(())
        } else {
            Err("memory DB changed while dream consolidation was preparing writes".into())
        }
    }
}

#[derive(Clone)]
pub struct MemoryStore {
    registry: Arc<RwLock<MemoryRegistry>>,
    db: MemDb,
    db_path: Option<PathBuf>,
    embedder: Arc<dyn Embedder>,
    query_embedding_cache: Arc<Mutex<QueryEmbeddingCache>>,
    routing_policy: Arc<Mutex<RoutingPolicy>>,
    effectiveness_history: Arc<Mutex<Vec<MemoryUsageRecord>>>,
    pending_injections: Arc<Mutex<Vec<String>>>,
    last_recall_status: Arc<Mutex<Option<String>>>,
    last_recall_lexical_mode: Arc<Mutex<Option<String>>>,
    last_route: Arc<Mutex<Option<(rightkit_memory_core::QueryFeatures, RetrievalTier)>>>,
    dream_status: Arc<Mutex<DreamStatus>>,
    embedder_issue: Option<String>,
    writes_enabled: bool,
    last_persist_error: Arc<Mutex<Option<String>>>,
    operation_attribution: OperationAttribution,
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self::new()
    }
}

type MemoryListRow = (String, String, i64, i64, i64);

type MarkdownExportRow = (
    String,
    String,
    String,
    String,
    f64,
    String,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    String,
    Option<f64>,
    Option<String>,
);

/// Arguments of `try_put_document_projection`.
pub struct TryPutDocumentProjectionArgs<'a> {
    pub document_id: &'a str,
    pub content: &'a str,
    pub scope: &'a str,
    pub source_ref: &'a str,
    pub source_hash: &'a str,
    pub source_revision: &'a str,
    pub context: &'a MemoryEventContext,
}

/// Arguments of `try_put_attributed_observed`.
pub struct TryPutAttributedObservedArgs<'a> {
    pub name: &'a str,
    pub content: &'a str,
    pub scope: &'a str,
    pub tier: MemoryTier,
    pub artifact_family: &'a str,
    pub producer: &'a str,
    pub record_type: &'a str,
    pub context: &'a MemoryEventContext,
}

/// Arguments of `log_recall_with_replay_to`.
pub struct LogRecallWithReplayToArgs<'a> {
    pub sink: crate::memdb::RecallLogSink,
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
}

/// Arguments of `log_recall_with_replay`.
pub struct LogRecallWithReplayArgs<'a> {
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
}

/// Arguments of `log_recall`.
pub struct LogRecallArgs<'a> {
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
}

impl MemoryStore {
    /// Latest DreamStatus for the agent roster surface.
    pub fn dream_status(&self) -> DreamStatus {
        self.dream_status.lock().unwrap().clone()
    }

    /// Record one recall's full-corpus-vs-injected-skeleton size for the savings report
    /// (`membrane cli metrics`). Best-effort: never fails the recall it's measuring.
    ///
    /// 2026-07-09 (add-now plan, Phase 1): `client`/`session_id`/`cwd_scope`/`hook_event`/
    /// `trace_id`/`client_visibility` are optional attribution fields — when None the DB
    /// backfills client='unknown' and the rest as NULL (so older CLI/test call sites still
    /// compile and produce useful 'unknown'-bucketed rows for the metric).
    pub fn log_recall(&self, args: LogRecallArgs<'_>) {
        let LogRecallArgs {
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
        } = args;
        self.log_recall_with_replay(crate::store::LogRecallWithReplayArgs {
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
            traffic_class: "production",
            candidate_hits: "[]",
            admitted_hits: "[]",
        });
    }

    pub fn log_recall_with_replay(&self, args: LogRecallWithReplayArgs<'_>) {
        let LogRecallWithReplayArgs {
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
        } = args;
        let _ = self.log_recall_with_replay_to(crate::store::LogRecallWithReplayToArgs {
            sink: crate::memdb::RecallLogSink::Production,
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
        });
    }

    pub fn log_recall_with_replay_to(
        &self,
        args: LogRecallWithReplayToArgs<'_>,
    ) -> Result<(), String> {
        let LogRecallWithReplayToArgs {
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
        } = args;
        let client = client.unwrap_or("unknown");
        let session_id = session_id
            .map(|value| opaque_correlation_token(value, "session"))
            .unwrap_or_else(|| {
                opaque_correlation_token(&format!("recall:{client}:{ts}"), "session")
            });
        let trace_id = trace_id
            .map(|value| opaque_correlation_token(value, "trace"))
            .unwrap_or_else(|| opaque_correlation_token(&format!("recall:{client}:{ts}"), "trace"));
        let turn_id = opaque_correlation_token(&trace_id, "turn");
        self.db.log_recall_with_replay_to_identity(
            sink,
            ts,
            scope,
            query_chars,
            hit_count,
            full_chars,
            injected_chars,
            source,
            query_preview,
            Some(client),
            Some(&session_id),
            cwd_scope,
            hook_event,
            Some(&trace_id),
            client_visibility,
            traffic_class,
            candidate_hits,
            admitted_hits,
            Some(&self.operation_attribution.installation_id),
            Some(&self.operation_attribution.service_instance_id),
            Some(&turn_id),
        )
    }

    pub fn try_put_attributed_observed(
        &self,
        args: TryPutAttributedObservedArgs<'_>,
    ) -> Result<String, String> {
        let TryPutAttributedObservedArgs {
            name,
            content,
            scope,
            tier,
            artifact_family,
            producer,
            record_type,
            context,
        } = args;
        self.try_put_attributed_lifecycle_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            artifact_family,
            producer,
            record_type,
            context,
            &MemoryLifecycleInputV1::default(),
        )
    }

    /// Admit one rebuildable Ledger document projection into Cortex. The
    /// projection is searchable through Cortex but remains explicitly typed
    /// and source-bound; it is never treated as authored durable memory.
    pub fn try_put_document_projection(
        &self,
        args: TryPutDocumentProjectionArgs<'_>,
    ) -> Result<String, String> {
        let TryPutDocumentProjectionArgs {
            document_id,
            content,
            scope,
            source_ref,
            source_hash,
            source_revision,
            context,
        } = args;
        if document_id.trim().is_empty()
            || source_ref.trim().is_empty()
            || source_hash.trim().is_empty()
            || source_revision.trim().is_empty()
        {
            return Err("document projection provenance is incomplete".into());
        }
        let source_ids = vec![
            format!("document:{document_id}"),
            format!("source-ref:{source_ref}"),
            format!("source-hash:{source_hash}"),
            format!("source-revision:{source_revision}"),
        ];
        self.try_put_with_record_metadata_observed(
            PutRecord {
                name: &format!("document_projection:{document_id}"),
                content,
                scope,
                tier: MemoryTier::Semantic,
            },
            &crate::time::now_iso(),
            &source_ids,
            Some(MemoryRecordMetadata {
                artifact_family: "document_projection".into(),
                producer: "ledger".into(),
                record_type: "document_projection".into(),
            }),
            context,
            &MemoryLifecycleInputV1::default(),
        )
    }

    /// §16.3 deterministic admission pre-filter — write-time duplicate/conflict
    /// detection on the durable write path (`persist_entry_with_record_lifecycle_on`'s
    /// id-keyed `ON CONFLICT(id)` admits near-identical content under different ids
    /// silently otherwise). Exact normalization, a cheap specificity gate, then a
    /// 4-gram word-shingle Jaccard threshold (MinHash class). After a lexical miss,
    /// stored vectors and the existing write embedding detect guarded paraphrases.
    /// Ambiguity surfaces as `conflict`, never as a second silent record. Dream's governed
    /// consolidation path (`persist_entry_with_record_on`) deliberately bypasses this:
    /// a lifecycle mutation consolidating existing records is not a new admission.
    pub const ADMISSION_PREFILTER_SCHEMA_VERSION: &str = "membrane.admission-prefilter.v1";

    pub const ADMISSION_PREFILTER_DUPLICATE_THRESHOLD: f64 = 0.92;

    pub const ADMISSION_PREFILTER_CONFLICT_THRESHOLD: f64 = 0.80;

    pub const ADMISSION_PARAPHRASE_COSINE_THRESHOLD: f32 = 0.92;

    const ADMISSION_PREFILTER_MIN_SPECIFICITY_CHARS: usize = 24;

    const ADMISSION_PREFILTER_CANDIDATE_LIMIT: usize = 512;

    const ADMISSION_PREFILTER_SHINGLE_WIDTH: usize = 4;
}

/// The number moves when the shape of an insight item does, so that a batch
/// applied in an older shape can be applied again.
pub const ADAPT_INSIGHTS_BATCH_PREFIX: &str = "adapt-insights-v2-";

/// Frozen interface 1 outcome vocabulary (dispatch packet): an approved proposal
/// either admits to a new durable record, or resolves against an existing one —
/// `duplicate` when the content already exists, `conflict` when the pre-filter
/// found ambiguous near-duplicate content.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ApprovedProposalAdmissionV1 {
    Admitted { memory_id: String },
    Duplicate { existing_id: String },
    Conflict { existing_id: String },
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("admission refused: {0}")]
    Admission(String),
    #[error("durable write failed: {0}")]
    Durable(String),
}

const CORTEX_BACKUP_SCHEMA_VERSION: &str = "membrane.cortex-backup.v3";

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CortexBackupRowV1 {
    pub id: String,
    pub tier: String,
    pub content: String,
    pub keywords: String,
    pub score: f64,
    pub created_at: String,
    pub updated_at: String,
    pub access_count: i64,
    pub embedding_q: Option<Vec<u8>>,
    pub scope_id: String,
    pub inject_count: i64,
    pub content_hash: Option<String>,
    pub embed_model: Option<String>,
    pub source_ids: String,
    pub artifact_family: String,
    pub producer: String,
    pub record_type: String,
    pub authority: String,
    pub influence_class: String,
    pub lifecycle_state: String,
    pub effective_from_ms: Option<i64>,
    pub effective_until_ms: Option<i64>,
    pub expires_at_ms: Option<i64>,
    pub review_after_ms: Option<i64>,
    pub superseded_by: Option<String>,
    pub priority_class: String,
    pub confidence: Option<f64>,
    pub confidence_basis: Option<String>,
    pub sensitivity: String,
    pub derivation: String,
    #[serde(default)]
    pub quarantined_at: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CortexBackupLinkV1 {
    pub src_id: String,
    pub dst_slug: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CortexBackupRelationV1 {
    pub relation_id: String,
    pub source_id: String,
    pub target_id: String,
    pub relation: String,
    pub provenance_producer: String,
    pub provenance_ref: String,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CortexBackupSuppressionV1 {
    pub memory_id: String,
    pub scope_id: String,
    pub content_hash: String,
    pub suppressed: bool,
    pub decision_hash: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CortexBackupV1 {
    pub schema_version: String,
    pub created_at: String,
    pub embed_model: String,
    pub memories: Vec<CortexBackupRowV1>,
    pub quarantined: Vec<CortexBackupRowV1>,
    pub links: Vec<CortexBackupLinkV1>,
    #[serde(default)]
    pub suppression: Vec<CortexBackupSuppressionV1>,
    #[serde(default)]
    pub relations: Vec<CortexBackupRelationV1>,
    #[serde(default)]
    pub agent_sources: Vec<crate::cortex_lifecycle::AgentMemorySourceRowV1>,
    pub payload_sha256: String,
}

#[cfg(test)]
mod admission_material_tests {
    use super::{admission_material_difference, provenance_support_count};

    #[test]
    fn paraphrases_preserve_material_tokens_and_ignore_sentence_punctuation() {
        assert!(!admission_material_difference(
            "Keep database backups on a daily schedule.",
            "Save a copy of stored records every day!",
        ));
        assert!(!admission_material_difference(
            "Run cache_key in /srv/cache using v1.2.3.",
            "v1.2.3 keeps /srv/cache ready through cache_key.",
        ));
        assert!(!admission_material_difference(
            "Do not retain expired backups.",
            "Keep backups without retaining expired copies.",
        ));
    }

    #[test]
    fn numbers_versions_paths_and_identifiers_are_material() {
        for (left, right) in [
            ("retain 30 days", "retain 60 days"),
            ("retry -1 times", "retry 1 times"),
            ("use v1.2.3", "use v1.2.4"),
            ("use 1 then 1", "use 1"),
            ("read /srv/cache", "read /srv/backup"),
            (r"read C:\cache\data", r"read C:\backup\data"),
            ("read config.toml", "read config.json"),
            ("read .env", "read env"),
            ("call cache_key", "call cache_value"),
            ("call cache::load", "call cache::save"),
            ("call store.read", "call store.write"),
            ("call loadCache", "call saveCache"),
            ("call loadCache", "call loadcache"),
        ] {
            assert!(
                admission_material_difference(left, right),
                "{left:?} / {right:?}"
            );
            assert!(
                admission_material_difference(right, left),
                "{right:?} / {left:?}"
            );
        }
    }

    #[test]
    fn negation_and_disable_are_material() {
        for text in [
            "not enabled",
            "no backups",
            "never back up",
            "don't back up",
            "don\u{2019}t back up",
            "without backups",
            "cannot back up",
            "disable backups",
            "disabled backups",
            "disables backups",
            "disabling backups",
        ] {
            assert!(
                admission_material_difference(text, "enable backups"),
                "{text}"
            );
        }
    }

    #[test]
    fn support_counts_distinct_provenance_refs() {
        assert_eq!(provenance_support_count(&[]), 0);
        assert_eq!(
            provenance_support_count(&["one".into(), "two".into(), "one".into()]),
            2
        );
    }
}

#[cfg(test)]
mod adapt_identity_tests {
    use super::MemoryStore;
    use rightkit_adapt::insights::sealed_issue::{
        EpisodeRefV1, EvidenceQuality, InsightIssuePayloadV1, InsightIssueStateV1,
        IssueStateReceiptV1, SealedInsightIssueV1, SEALED_ISSUE_SCHEMA,
    };
    use rightkit_adapt::insights::IssueState;

    fn issue(signature: &str) -> SealedInsightIssueV1 {
        let at = "2026-12-24T00:00:00Z".to_string();
        let payload = InsightIssuePayloadV1 {
            record_kind: "insight_issue".into(),
            family: "repeated_command".into(),
            recurrence_signature: signature.into(),
            canonical_description: format!("the command {signature} repeats"),
            applicability: Default::default(),
            authority_class: "reference".into(),
            influence_class: "diagnostic_reference".into(),
            episode_refs: vec![EpisodeRefV1 {
                episode_id: "episode-1".into(),
                episode_payload_sha256: "0".repeat(64),
            }],
            evidence_digests: vec![format!("sha256:{}", "0".repeat(64))],
            confidence: 0.5,
            evidence_quality: EvidenceQuality::Deterministic,
            candidate_mechanisms: Vec::new(),
            honesty_limit: "observed only".into(),
            admission_policy_version: "policy-v1".into(),
            redaction_contract_version: "redaction-v1".into(),
            semantic_validator_receipt_id: None,
        };
        SealedInsightIssueV1 {
            schema_version: SEALED_ISSUE_SCHEMA.into(),
            contract: "InsightIssueV1".into(),
            issue_id: rightkit_adapt::canonical::derive_issue_id(&payload.family, signature),
            payload_sha256: rightkit_adapt::canonical::sha256_canonical(
                &serde_json::to_value(&payload).unwrap(),
            ),
            payload,
            state: InsightIssueStateV1 {
                lifecycle: IssueState::Observed,
                recurrence_count: 1,
                first_seen: at.clone(),
                last_seen: at.clone(),
                updated_at: at.clone(),
                mitigation_links: Vec::new(),
                recurrence_after_mitigation: None,
                receipts: vec![IssueStateReceiptV1 {
                    transition: "issue_sealed".into(),
                    at,
                    actor: "test".into(),
                    prev_status: None,
                    new_status: "observed".into(),
                    receipt_id: "receipt-1".into(),
                    note: "sealed".into(),
                }],
            },
        }
    }

    #[test]
    fn two_issues_of_one_detector_are_two_memories() {
        let store = MemoryStore::new();
        let (first, second) = (issue("cargo"), issue("rustfmt"));
        store
            .try_put_verified_adapt_insights(std::slice::from_ref(&first))
            .unwrap();
        store.try_put_verified_adapt_insights(&[second]).unwrap();
        // The receipt an earlier build left for the same issue.
        let old_batch = format!(
            "adapt-insights-{}",
            rightkit_adapt::canonical::sha256_canonical(&serde_json::json!(
                [issue("fmt").issue_id]
            ))
        );
        store
            .db()
            .lock()
            .execute(
                "INSERT INTO memory_batch_receipt (batch_id, request_sha256, item_count, created_at)
                 VALUES (?1, 'earlier-shape', 1, '2026-01-01T00:00:00Z')",
                [&old_batch],
            )
            .unwrap();
        store
            .try_put_verified_adapt_insights(&[issue("fmt")])
            .unwrap();
        store
            .try_put_verified_adapt_insights(&[first, issue("clippy")])
            .unwrap();
        let count: i64 = store
            .db()
            .lock()
            .query_row("SELECT COUNT(*) FROM memories", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 4);
    }
}
