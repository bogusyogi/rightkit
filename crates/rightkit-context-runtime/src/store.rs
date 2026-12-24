//! Durable cross-run memory — the other half of the learning system.
//!
//! Where the learning harness captures *rules* ("avoid X"), memory captures
//! *experience*: what was attempted for a goal and whether it worked. After
//! each conductor run the memorizer records an entry; before planning the next
//! run, relevant entries are retrieved and injected so the system draws on past
//! experience. Persisted to the `memories` table of the evolution database.

use rightkit_fs::digest::{sha256_bytes, Sha256Hasher};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Instant, SystemTime};

use rightkit_memory_core::{
    consolidate_dream_memories, ContextTokenAccounting, DreamAgentPolicy, DreamStatus,
    EffectivenessGate, Embedder, HashEmbedder, LexicalHit, MemoryEdge, MemoryEntry, MemoryGraph,
    MemoryNode, MemoryRegistry, MemoryRetrievalEvalGate, MemoryRetriever, MemoryTier,
    MemoryUsageRecord, Outcome, RetrievalTier, RoutingPolicy,
};

use crate::context_telemetry::{
    append_context_events_on, ContextEvent, ContextEventBatch, ContextEventLink,
    ContextEventMeasurement, MeasurementValue, OperationAttribution,
};
use crate::feedback::{outcome_str, parse_outcome, FeedbackRecord, FeedbackSource};
use crate::memdb::MemDb;
use rightkit_db::rusqlite::{self, OptionalExtension, TransactionBehavior};
use tokio_util::sync::CancellationToken;

const RETRIEVE_LIMIT: usize = 5;

pub(crate) const SEMANTIC_THRESHOLD: f32 = 0.30;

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

/// Evict from `history` down to `cap` (production call sites always pass
/// `EFFECTIVENESS_HISTORY_CAP`; the parameter exists so tests can exercise eviction without
/// pushing tens of thousands of rows), oldest-first, without ever dropping a row that
/// establishes a verified `Contradicted` veto (mirrors `MemoryUsageRecord::is_veto`'s private
/// predicate, which store.rs cannot call directly from outside `cortex-core`). A single
/// front-to-back pass keeps this O(history.len()) rather than O(n^2) from repeated `Vec::remove`.
///
/// Today this buffer only ever receives `MemoryUsageRecord::legacy` rows (see the single push
/// site in `record_run`), which always have `outcome: None` and can therefore never satisfy the
/// veto predicate — so this is currently a no-op safety net rather than an observed behavior
/// change. It guarantees that if a verified per-candidate row is ever folded into this buffer in
/// the future, the cap cannot silently un-veto an entry that a controlled experiment or observed
/// contradiction flagged.
///
/// If `cap` is smaller than the number of veto rows present, the veto rows are all kept and
/// `history` ends up longer than `cap` — a deliberate soft-floor: veto correctness is chosen over
/// strict cap enforcement in that (self-limiting, since a veto requires a verified negative
/// signal) edge case.
fn evict_effectiveness_history(history: &mut Vec<MemoryUsageRecord>, cap: usize) {
    if history.len() <= cap {
        return;
    }
    let mut to_drop = history.len() - cap;
    let mut kept = Vec::with_capacity(history.len());
    for record in history.drain(..) {
        let is_veto = record.verified
            && record.injected
            && matches!(record.outcome, Some(Outcome::Contradicted));
        if to_drop > 0 && !is_veto {
            to_drop -= 1;
            continue;
        }
        kept.push(record);
    }
    *history = kept;
}

fn utility_recall_score(entry: &MemoryEntry, semantic_score: f32) -> f32 {
    let utility = entry.score.clamp(0.0, 1.0) as f32;
    let frequency = ((entry.access_count as f32 + 1.0_f32).ln() * 0.01_f32).min(0.04_f32);
    (semantic_score * (0.9_f32 + utility * 0.1_f32) + frequency).clamp(0.0_f32, 1.0_f32)
}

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

pub(crate) struct AdmissionNearDuplicateHit {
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

/// Derived support from the canonical provenance union; repeated refs add no support.
pub fn provenance_support_count(source_refs: &[String]) -> usize {
    source_refs.iter().collect::<HashSet<_>>().len()
}

fn admission_material_difference(left: &str, right: &str) -> bool {
    fn signature(text: &str) -> (bool, BTreeMap<String, usize>) {
        let mut negated = false;
        let mut material = BTreeMap::new();
        for token in text.split(|ch: char| {
            !ch.is_alphanumeric()
                && !matches!(
                    ch,
                    '_' | ':' | '.' | '/' | '\\' | '-' | '\'' | '\u{2019}' | '+' | '%'
                )
        }) {
            let token = token.trim_matches(|ch| matches!(ch, ':' | '\'' | '\u{2019}'));
            let token = token.trim_end_matches('.');
            if !token.chars().any(char::is_alphanumeric) {
                continue;
            }
            let lower = token.to_lowercase();
            negated |= matches!(
                lower.as_str(),
                "not"
                    | "no"
                    | "never"
                    | "without"
                    | "cannot"
                    | "disable"
                    | "disabled"
                    | "disables"
                    | "disabling"
            ) || lower.ends_with("n't")
                || lower.ends_with("n\u{2019}t");
            let camel_case = token
                .chars()
                .collect::<Vec<_>>()
                .windows(2)
                .any(|pair| pair[0].is_lowercase() && pair[1].is_uppercase());
            if token.chars().any(|ch| ch.is_numeric())
                || token.contains('_')
                || token.contains("::")
                || token.contains('.')
                || token.contains('/')
                || token.contains('\\')
                || camel_case
            {
                *material.entry(token.to_owned()).or_insert(0) += 1;
            }
        }
        (negated, material)
    }
    signature(left) != signature(right)
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) enum AdmissionDispositionV1 {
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

/// The answer to a put whose text was not stored, because the memory `id` says the same.
pub(crate) fn joined_answer(id: &str) -> serde_json::Value {
    serde_json::json!({
        "put": id,
        "joined": true,
        "note": format!("the text was not stored: it joined {id}, which keeps its own text"),
    })
}

/// The start of the error for a text that was put in quarantine instead of being stored.
pub(crate) const ADMISSION_CONFLICT: &str = "admission conflict: ";

fn legacy_put_result(disposition: AdmissionDispositionV1) -> Result<String, String> {
    match disposition {
        AdmissionDispositionV1::Inserted { id } => Ok(id),
        AdmissionDispositionV1::NoOp { existing_id } => Ok(existing_id),
        AdmissionDispositionV1::UpdateMetadataOnly { existing_id } => Ok(existing_id),
        AdmissionDispositionV1::ConflictQuarantined {
            candidate_id,
            conflicts_with,
            similarity,
        } => Err(format!(
            "{ADMISSION_CONFLICT}{candidate_id} was not admitted as active truth — \
             near-identical to {conflicts_with} (similarity {similarity:.3}); the \
             candidate is preserved in quarantine for review, not silently discarded"
        )),
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PendingAgentSourceRow<'a> {
    pub request_id: &'a str,
    pub repository_id: &'a str,
    pub scope_id: &'a str,
    pub caller_id: &'a str,
    pub raw_body: &'a [u8],
    pub raw_sha256: &'a str,
    pub caller_input_json: &'a str,
}

struct TasteCanonicalPoolGuard {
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

/// CTX-010: subsystems permitted to originate a lifecycle review signal. A
/// closed set, so an unknown origin string is refused rather than recorded as
/// unattributed evidence.
/// CTX-010 delivery identity, derived from the signal itself rather than
/// supplied by the caller. Fields are length-prefixed before hashing so no
/// value's own bytes can be read as a field boundary (`reason="a|b"` with one
/// target must not collide with `reason="a"` and a `|b`-suffixed target).
///
/// Identity is deliberately (origin, memory target, scope target, reason,
/// observed time): those are exactly the facts that make one observation the
/// same observation. `recorded_at_ms` is excluded — it is when *we* wrote the
/// row, so including it would make every redelivery a fresh key and defeat
/// idempotency entirely.
pub fn derive_lifecycle_review_signal_key(
    origin: &str,
    memory_id: Option<&str>,
    scope_id: Option<&str>,
    reason: &str,
    observed_at_ms: i64,
) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update(b"membrane.cortex.lifecycle-review-signal.v1");
    for field in [Some(origin), memory_id, scope_id, Some(reason)] {
        match field {
            Some(value) => {
                hasher.update(&[1u8]);
                hasher.update(&(value.len() as u64).to_le_bytes());
                hasher.update(value.as_bytes());
            }
            None => hasher.update(&[0u8]),
        }
    }
    hasher.update(&observed_at_ms.to_le_bytes());
    format!("ctx010.{}", hasher.finalize())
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

impl MemoryLifecycleEventV1 {
    #[allow(clippy::too_many_arguments)]
    pub fn superseded(
        event_id: impl Into<String>,
        subject_id: impl Into<String>,
        replacement_id: impl Into<String>,
        scope_id: impl Into<String>,
        effective_at_ms: i64,
        actor: impl Into<String>,
        authority: impl Into<String>,
        reason_ref: impl Into<String>,
        origin_event_uid: impl Into<String>,
    ) -> Self {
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
struct MemoryRecordMetadata {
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

fn derived_producer_kind(metadata: &MemoryRecordMetadata) -> Option<&'static str> {
    match (metadata.producer.as_str(), metadata.record_type.as_str()) {
        ("dream_memory", _) | (_, "consolidated_memory") => Some("consolidated"),
        _ => None,
    }
}

fn classify_derivation(
    metadata: &MemoryRecordMetadata,
    lifecycle: &MemoryLifecycleInputV1,
) -> String {
    if let Some(parent) = lifecycle.supersedes.as_deref() {
        return serde_json::json!({ "kind": "supersession", "supersedes": parent }).to_string();
    }
    if let Some(kind) = derived_producer_kind(metadata) {
        return serde_json::json!({
            "kind": kind,
            "producer": metadata.producer,
            "recordType": metadata.record_type,
        })
        .to_string();
    }
    DERIVATION_ORIGINAL.to_owned()
}

fn classify_sensitivity(quarantined: bool) -> &'static str {
    if quarantined {
        SENSITIVITY_RESTRICTED
    } else {
        SENSITIVITY_UNCLASSIFIED
    }
}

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

fn finish_lexical_recall(
    mut ranked: Vec<(MemoryEntry, f32)>,
    limit: usize,
    extra_cause: Option<&str>,
) -> (Vec<(MemoryEntry, f32)>, CortexCompletenessV1) {
    let considered = ranked.len();
    ranked.truncate(limit);
    let dropped = considered.saturating_sub(ranked.len());
    let mut completeness = if dropped == 0 {
        CortexCompletenessV1::exact(considered, ranked.len(), 0)
    } else {
        CortexCompletenessV1 {
            schema_version: 1,
            state: CortexCompletenessState::LowerBound,
            causes: vec!["lexical_ceiling_truncated".to_owned()],
            considered_count: considered,
            returned_count: ranked.len(),
            dropped_count: dropped,
            counts_exact: false,
        }
    };
    if let Some(cause) = extra_cause {
        completeness.causes.insert(0, cause.to_owned());
    }
    (ranked, completeness)
}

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

fn nonempty_bounded(value: &str, max_chars: usize) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.chars().take(max_chars).collect())
}

fn registry_token(value: &str, fallback: &str) -> String {
    let token = value
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '-' | '_' | '.' | ':')
            {
                character
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(80)
        .collect::<String>();
    if token.is_empty() {
        fallback.to_string()
    } else {
        token
    }
}

fn opaque_token(value: &str, prefix: &str) -> String {
    let value = value.trim();
    let canonical_prefixes = [format!("{prefix}-"), format!("{prefix}.")];
    if canonical_prefixes.iter().any(|opaque_prefix| {
        value.strip_prefix(opaque_prefix).is_some_and(|digest| {
            matches!(digest.len(), 32 | 64)
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
    }) {
        value.to_string()
    } else {
        format!("{prefix}-{}", &content_hash(value)[..32])
    }
}

pub(crate) fn opaque_correlation_token(value: &str, prefix: &str) -> String {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let canonical_uuid = bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        });
    if canonical_uuid {
        return lower;
    }
    let opaque_prefix = format!("{prefix}-");
    if let Some(digest) = value.strip_prefix(&opaque_prefix) {
        if digest.len() == 32
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return value.to_string();
        }
    }
    format!("{prefix}-{}", &content_hash(value)[..32])
}

fn stable_artifact_id(memory_id: &str) -> String {
    format!("memory.{}", &content_hash(memory_id)[..32])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalLifecycleStage {
    Validation,
    Embedding,
    Commit,
    Provider,
}

fn normalized_session(context: &MemoryEventContext) -> String {
    context
        .session_id
        .as_deref()
        .map(|value| opaque_correlation_token(value, "session"))
        .unwrap_or_else(|| {
            opaque_correlation_token(&format!("system-session:{}", context.surface), "session")
        })
}

fn normalized_trace(context: &MemoryEventContext, seed: &str) -> String {
    context
        .trace_id
        .as_deref()
        .map(|value| opaque_correlation_token(value, "trace"))
        .unwrap_or_else(|| opaque_correlation_token(seed, "trace"))
}

fn normalized_turn(context: &MemoryEventContext, trace_id: &str) -> String {
    context
        .turn_id
        .as_deref()
        .map(|value| opaque_correlation_token(value, "turn"))
        .unwrap_or_else(|| opaque_correlation_token(trace_id, "turn"))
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

fn lifecycle_event(
    base: LifecycleBase<'_>,
    event_id: String,
    trace_id: &str,
    phase: &str,
    status: &str,
    reason_code: Option<&str>,
    links: Vec<ContextEventLink>,
) -> ContextEvent {
    let LifecycleBase {
        attribution,
        ts,
        context,
        metadata,
        operation,
        scope_id,
        memory_id,
        quantity,
    } = base;
    ContextEvent {
        schema_version: 1,
        event_id: event_id.clone(),
        ts: ts.to_string(),
        installation_id: attribution.installation_id.clone(),
        service_instance_id: attribution.service_instance_id.clone(),
        workspace_id: attribution.workspace_id.clone(),
        client: registry_token(&context.surface, "unknown"),
        client_version: None,
        producer: registry_token(&metadata.producer, "manual"),
        producer_version: None,
        session_id: normalized_session(context),
        turn_id: Some(normalized_turn(context, trace_id)),
        trace_id: trace_id.to_string(),
        span_id: opaque_correlation_token(&event_id, "span"),
        parent_span_id: None,
        artifact_family: registry_token(&metadata.artifact_family, "memory"),
        provider: "cortex".to_string(),
        provider_version: Some(crate::paths::HOST_BUILD.to_string()),
        release_generation: Some(crate::release_identity::release_generation()),
        phase: phase.to_string(),
        operation: operation.to_string(),
        status: status.to_string(),
        reason_code: reason_code.map(|value| registry_token(value, "unknown")),
        scope_id: scope_id.map(|value| opaque_token(value, "scope")),
        artifact_id: memory_id.map(stable_artifact_id),
        artifact_sha256: None,
        traffic_class: "production".to_string(),
        policy_version: None,
        policy_activation_sha256: None,
        cohort: None,
        task_class: None,
        source_generation: None,
        duration_ms: None,
        quantity: Some(quantity as i64),
        token_count: None,
        char_count: None,
        meta: None,
        measurements: Vec::new(),
        links,
    }
}

fn terminal_lifecycle_events(
    base: LifecycleBase<'_>,
    base_id: &str,
    stage: ExternalLifecycleStage,
    terminal_status: &str,
    reason_code: Option<&str>,
) -> Vec<ContextEvent> {
    let LifecycleBase {
        attribution,
        ts,
        context,
        metadata,
        operation,
        scope_id,
        memory_id,
        quantity,
    } = base;
    let trace_id = normalized_trace(context, base_id);
    let mut events = Vec::new();
    if matches!(operation, "write" | "update" | "delete") {
        events.push(lifecycle_event(
            LifecycleBase {
                attribution,
                ts,
                context,
                metadata,
                operation,
                scope_id,
                memory_id,
                quantity,
            },
            format!("{base_id}.write.requested"),
            &trace_id,
            "write.requested",
            "expected",
            None,
            Vec::new(),
        ));
    }
    let mut pair = |phase: &str, terminal_phase: &str, status: &str, reason: Option<&str>| {
        let start_id = format!("{base_id}.{phase}");
        events.push(lifecycle_event(
            LifecycleBase {
                attribution,
                ts,
                context,
                metadata,
                operation,
                scope_id,
                memory_id,
                quantity,
            },
            start_id.clone(),
            &trace_id,
            phase,
            "started",
            None,
            Vec::new(),
        ));
        events.push(lifecycle_event(
            LifecycleBase {
                attribution,
                ts,
                context,
                metadata,
                operation,
                scope_id,
                memory_id,
                quantity,
            },
            format!("{base_id}.{terminal_phase}"),
            &trace_id,
            terminal_phase,
            status,
            reason,
            vec![ContextEventLink {
                relation: "terminal_of".to_string(),
                target_event_id: start_id,
            }],
        ));
    };

    match operation {
        "read" => pair(
            "provider.started",
            "provider.terminal",
            terminal_status,
            reason_code,
        ),
        "write" | "update" | "delete" => {
            let validation_status = if stage == ExternalLifecycleStage::Validation {
                terminal_status
            } else {
                "success"
            };
            let validation_reason = (stage == ExternalLifecycleStage::Validation)
                .then_some(reason_code)
                .flatten();
            pair(
                "validation.started",
                "validation.terminal",
                validation_status,
                validation_reason,
            );
            if stage == ExternalLifecycleStage::Validation {
                return events;
            }
            if operation != "delete" && terminal_status != "skipped" {
                let embedding_status = if stage == ExternalLifecycleStage::Embedding {
                    terminal_status
                } else {
                    "success"
                };
                let embedding_reason = (stage == ExternalLifecycleStage::Embedding)
                    .then_some(reason_code)
                    .flatten();
                pair(
                    "embedding.started",
                    "embedding.terminal",
                    embedding_status,
                    embedding_reason,
                );
                if stage == ExternalLifecycleStage::Embedding {
                    return events;
                }
            }
            pair(
                "commit.started",
                "commit.terminal",
                terminal_status,
                reason_code,
            );
        }
        _ => {}
    }
    events
}

fn operation_shape(
    event_kind: &str,
) -> (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
) {
    match event_kind {
        "put" => ("commit.terminal", "write", "success", None),
        "update" => ("commit.terminal", "update", "success", None),
        "delete" => ("commit.terminal", "delete", "success", None),
        "get" => ("candidate.retrieved", "read", "success", None),
        "inject" => ("block.delivered", "read", "success", None),
        "curate_consolidate" => ("transform.terminal", "transform", "success", None),
        "curate_prune" => ("transform.terminal", "delete", "success", None),
        "curate_quarantine" => ("transform.terminal", "transform", "success", None),
        "quarantine_restore" => ("transform.terminal", "transform", "success", None),
        "outcome_success" => ("turn.outcome", "evaluate", "success", None),
        "outcome_failure" => ("turn.outcome", "evaluate", "failed", Some("task_failed")),
        _ => (
            "commit.terminal",
            "evaluate",
            "unknown",
            Some("unmapped_operation"),
        ),
    }
}

fn metadata_for_on(
    conn: &rusqlite::Connection,
    memory_id: &str,
) -> rusqlite::Result<MemoryRecordMetadata> {
    let current = conn
        .query_row(
            "SELECT artifact_family, producer, record_type FROM memories WHERE id=?1",
            rusqlite::params![memory_id],
            |row| {
                Ok(MemoryRecordMetadata {
                    artifact_family: row.get(0)?,
                    producer: row.get(1)?,
                    record_type: row.get(2)?,
                })
            },
        )
        .optional()?;
    if let Some(current) = current {
        return Ok(current);
    }
    Ok(MemoryRecordMetadata::default())
}

#[derive(Clone, Copy)]
struct MemoryEvent<'a> {
    kind: &'a str,
    memory_id: Option<&'a str>,
    scope_id: Option<&'a str>,
    context: &'a MemoryEventContext,
    quantity: usize,
    metadata: Option<&'a MemoryRecordMetadata>,
}

fn log_memory_event(
    attribution: &OperationAttribution,
    conn: &rusqlite::Connection,
    event: MemoryEvent<'_>,
) -> rusqlite::Result<()> {
    log_memory_event_with_meta(attribution, conn, event, None)
}

fn log_memory_event_with_meta(
    attribution: &OperationAttribution,
    conn: &rusqlite::Connection,
    event: MemoryEvent<'_>,
    meta: Option<serde_json::Value>,
) -> rusqlite::Result<()> {
    let MemoryEvent {
        kind: event_kind,
        memory_id,
        scope_id,
        context,
        quantity,
        metadata,
    } = event;
    let ts = crate::time::now_iso();
    let session_id = normalized_session(context);
    let trace_id = normalized_trace(context, &format!("legacy-{event_kind}-{ts}"));
    let turn_id = normalized_turn(context, &trace_id);
    let mut lifecycle_context = context.clone();
    lifecycle_context.session_id = Some(session_id.clone());
    lifecycle_context.trace_id = Some(trace_id.clone());
    let meta_json = meta
        .map(|value| value.to_string())
        .unwrap_or_else(|| "{}".to_string());
    conn.execute(
        "INSERT INTO memory_event_log
         (ts, event_kind, memory_id, surface, session_id, trace_id, scope_id, quantity, meta)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        rusqlite::params![
            ts,
            event_kind,
            memory_id,
            context.surface,
            session_id,
            trace_id,
            scope_id,
            quantity as i64,
            meta_json,
        ],
    )?;
    let legacy_rowid = conn.last_insert_rowid();
    let event_id = format!(
        "memory-event.{}.{}",
        attribution.installation_id, legacy_rowid
    );
    let client = registry_token(&context.surface, "unknown");
    let artifact_id = memory_id.map(stable_artifact_id);
    conn.execute(
        "UPDATE memory_event_log
         SET event_uid=?1, installation_id=?2, client=?3, turn_id=?4,
             artifact_id=?5, identity_status='observed'
         WHERE event_id=?6",
        rusqlite::params![
            event_id,
            attribution.installation_id,
            client,
            turn_id,
            artifact_id,
            legacy_rowid,
        ],
    )?;
    if let (Some(memory_id), Some(artifact_id)) = (memory_id, artifact_id.as_deref()) {
        conn.execute(
            "INSERT OR IGNORE INTO memory_identity
             (memory_id, artifact_id, origin_event_uid, installation_id, client,
              session_id, turn_id, trace_id, identity_status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'observed', ?9)",
            rusqlite::params![
                memory_id,
                artifact_id,
                event_id,
                attribution.installation_id,
                client,
                session_id,
                turn_id,
                trace_id,
                ts,
            ],
        )?;
    }
    let metadata = match (metadata, memory_id) {
        (Some(metadata), _) => metadata.clone(),
        (None, Some(memory_id)) => metadata_for_on(conn, memory_id)?,
        (None, None) => MemoryRecordMetadata::default(),
    };
    let events = match event_kind {
        "put" | "update" => terminal_lifecycle_events(
            LifecycleBase {
                attribution,
                ts: &ts,
                context: &lifecycle_context,
                metadata: &metadata,
                operation: if event_kind == "update" {
                    "update"
                } else {
                    "write"
                },
                scope_id,
                memory_id,
                quantity,
            },
            &event_id,
            ExternalLifecycleStage::Commit,
            "success",
            None,
        ),
        "delete" => terminal_lifecycle_events(
            LifecycleBase {
                attribution,
                ts: &ts,
                context: &lifecycle_context,
                metadata: &metadata,
                operation: "delete",
                scope_id,
                memory_id,
                quantity,
            },
            &event_id,
            ExternalLifecycleStage::Commit,
            "success",
            None,
        ),
        "get" => {
            let mut events = terminal_lifecycle_events(
                LifecycleBase {
                    attribution,
                    ts: &ts,
                    context: &lifecycle_context,
                    metadata: &metadata,
                    operation: "read",
                    scope_id,
                    memory_id,
                    quantity,
                },
                &event_id,
                ExternalLifecycleStage::Provider,
                "success",
                None,
            );
            events.insert(
                1,
                lifecycle_event(
                    LifecycleBase {
                        attribution,
                        ts: &ts,
                        context: &lifecycle_context,
                        metadata: &metadata,
                        operation: "read",
                        scope_id,
                        memory_id,
                        quantity,
                    },
                    format!("{event_id}.candidate.retrieved"),
                    &trace_id,
                    "candidate.retrieved",
                    "success",
                    None,
                    Vec::new(),
                ),
            );
            events
        }
        _ => {
            let (phase, operation, status, reason_code) = operation_shape(event_kind);
            vec![lifecycle_event(
                LifecycleBase {
                    attribution,
                    ts: &ts,
                    context: &lifecycle_context,
                    metadata: &metadata,
                    operation,
                    scope_id,
                    memory_id,
                    quantity,
                },
                event_id,
                &trace_id,
                phase,
                status,
                reason_code,
                Vec::new(),
            )]
        }
    };
    append_context_events_on(conn, &ContextEventBatch { events })
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    Ok(())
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
                concat!("The search model loads when memory is searched while ", env!("RIGHTKIT_CONTEXT_HOST_TITLE"), " is running, and unloads after a few idle minutes. Until it is loaded search matches words.")
            }
            Self::Downloading => {
                "The search model is downloading. Until it is ready search matches words."
            }
            Self::Loading => "The search model is loading. Until it is ready search matches words.",
            Self::FetchFailed => {
                concat!("The search model could not be downloaded. Search matches words, and ", env!("RIGHTKIT_CONTEXT_HOST_TITLE"), " tries again later.")
            }
            Self::InUse => {
                concat!("Another app is using the search model. Search matches words, and ", env!("RIGHTKIT_CONTEXT_HOST_TITLE"), " tries again later.")
            }
            Self::VerifyFailed => {
                concat!("The search model files are incomplete or damaged. Search matches words until ", env!("RIGHTKIT_CONTEXT_HOST_TITLE"), " restarts and checks them again.")
            }
            Self::RuntimeMissing => {
                concat!("A file the search model needs is missing from this install. Reinstall ", env!("RIGHTKIT_CONTEXT_HOST_TITLE"), ".")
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

fn default_embedder() -> (Arc<dyn Embedder>, Option<String>, bool) {
    let issue = "the search model is not loaded (recall is lexical and graph-only)".to_owned();
    (Arc::new(HashEmbedder::new()), Some(issue), true)
}

fn embedding_to_quantized_blob(v: &[f32]) -> Vec<u8> {
    rightkit_memory_core::QuantizedVector::quantize(v).to_bytes()
}

fn quantized_blob_to_embedding(b: &[u8]) -> Option<Vec<f32>> {
    rightkit_memory_core::QuantizedVector::from_bytes(b).map(|q| q.dequantize())
}

fn validate_embedding(vector: Vec<f32>, expected_dim: usize) -> Result<Vec<f32>, String> {
    if vector.len() != expected_dim {
        return Err(format!(
            "invalid embedding dimension: expected {expected_dim}, got {}",
            vector.len()
        ));
    }
    if !vector.iter().all(|value| value.is_finite()) {
        return Err("invalid embedding contains non-finite values".into());
    }
    if vector.iter().all(|value| *value == 0.0) {
        return Err("invalid embedding is a zero vector".into());
    }
    Ok(vector)
}

#[derive(Default)]
struct AdmitOptions<'a> {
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

fn skill_frontmatter_description(body: &str) -> String {
    if !body.trim_start().starts_with("---") {
        return String::new();
    }
    let mut parts = body.splitn(3, "---");
    let (_, Some(fm), Some(_)) = (parts.next(), parts.next(), parts.next()) else {
        return String::new();
    };
    let lines: Vec<&str> = fm.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let stripped = line.trim();
        if !stripped.to_lowercase().starts_with("description:") {
            continue;
        }
        let value = stripped
            .split_once(':')
            .map(|pair| pair.1)
            .unwrap_or("")
            .trim();
        if matches!(value, ">" | "|" | ">-" | "|-" | ">+" | "|+") {
            let mut collected = Vec::new();
            for cont in &lines[i + 1..] {
                if !cont.trim().is_empty() && !cont.starts_with(' ') && !cont.starts_with('\t') {
                    break;
                }
                let t = cont.trim();
                if !t.is_empty() {
                    collected.push(t);
                }
            }
            return collected.join(" ");
        }
        return value.trim_matches('"').trim_matches('\'').to_string();
    }
    String::new()
}

pub(crate) fn restore_skill_privacy_placeholders(
    body: &str,
    privacy_values: &BTreeMap<String, String>,
) -> (String, usize, usize) {
    const PREFIX: &str = "{{membrane-private:";
    const SUFFIX: &str = "}}";
    let mut output = String::with_capacity(body.len());
    let mut remainder = body;
    let mut restored = 0usize;
    let mut unresolved = 0usize;
    while let Some(start) = remainder.find(PREFIX) {
        output.push_str(&remainder[..start]);
        let candidate = &remainder[start + PREFIX.len()..];
        let Some(end) = candidate.find(SUFFIX) else {
            output.push_str(&remainder[start..]);
            remainder = "";
            break;
        };
        let key = &candidate[..end];
        if valid_privacy_key(key) {
            if let Some(value) = privacy_values.get(key) {
                output.push_str(value);
                restored += 1;
            } else {
                output.push_str(PREFIX);
                output.push_str(key);
                output.push_str(SUFFIX);
                unresolved += 1;
            }
        } else {
            output.push_str(PREFIX);
            output.push_str(key);
            output.push_str(SUFFIX);
            unresolved += 1;
        }
        remainder = &candidate[end + SUFFIX.len()..];
    }
    output.push_str(remainder);
    (output, restored, unresolved)
}

fn valid_privacy_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

fn diagnostic_node(id: &str) -> MemoryNode {
    MemoryNode {
        id: id.to_string(),
        content: String::new(),
        created_at: String::new(),
        valid_from: String::new(),
        valid_to: None,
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

fn skill_library_segment_ok(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 128
        && !segment.starts_with('.')
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub fn read_skill_library(library_root: &Path) -> Result<SkillLibraryEntries, String> {
    let manifest_path = library_root.join("library").join("manifest.json");
    let bytes = std::fs::read(&manifest_path).map_err(|error| {
        format!(
            "skill library manifest {}: {error}",
            manifest_path.display()
        )
    })?;
    let manifest: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "skill library manifest {}: {error}",
            manifest_path.display()
        )
    })?;
    if manifest["schema"].as_u64() != Some(1)
        || manifest["package"]["kind"].as_str() != Some("skill-library")
    {
        return Err(format!(
            "skill library manifest {}: not a schema 1 skill-library manifest",
            manifest_path.display()
        ));
    }
    let version = manifest["package"]["version"]
        .as_str()
        .filter(|version| skill_library_segment_ok(&version.replace('.', "-")))
        .ok_or_else(|| "skill library manifest: no package version".to_owned())?
        .to_owned();
    let mut skills = Vec::new();
    for skill in manifest["skills"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let text = |key: &str| skill[key].as_str().unwrap_or_default().to_owned();
        let (id, path) = (text("id"), text("path"));
        let mut segments = path.split('/');
        let path_ok = segments.next() == Some("library")
            && segments.clone().count() == 2
            && segments.all(skill_library_segment_ok);
        let skill_md_sha256 = skill["files"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .find(|file| file["path"].as_str() == Some("SKILL.md"))
            .and_then(|file| file["sha256"].as_str())
            .unwrap_or_default()
            .to_owned();
        if !skill_library_segment_ok(&id) || !path_ok || skill_md_sha256.len() != 64 {
            return Err(format!("skill library manifest: entry {id:?} is not valid"));
        }
        skills.push(SkillLibraryEntry {
            id,
            version: text("version"),
            digest: text("digest"),
            path,
            description: text("description"),
            skill_md_sha256,
        });
    }
    Ok(SkillLibraryEntries {
        version,
        manifest_sha256: sha256_bytes(&bytes),
        skills,
    })
}

fn content_hash(content: &str) -> String {
    let mut h = Sha256Hasher::new();
    h.update(content.as_bytes());
    h.finalize()
}

const IDENTIFIED_VECTOR_FILE_SUFFIX: &str = ".vectors.sqlite3";
const IDENTIFIED_VECTOR_FORM: &str = "f32";

fn identified_vector_path(conn: &rusqlite::Connection) -> Option<PathBuf> {
    let main = conn.path().map(PathBuf::from)?;
    if main.as_os_str().is_empty()
        || rightkit_memory_store::db::key_provider_installed()
        || rightkit_memory_store::db::store_is_sealed(&main)
    {
        return None;
    }
    let mut name = main.file_name()?.to_os_string();
    name.push(IDENTIFIED_VECTOR_FILE_SUFFIX);
    Some(main.with_file_name(name))
}

fn put_identified_vector(
    conn: &rusqlite::Connection,
    record_id: &str,
    scope: &str,
    revision: &str,
    content: &str,
    pipeline_id: &str,
    vector: &[f32],
) -> Result<(), String> {
    let Some(path) = identified_vector_path(conn) else {
        return Ok(());
    };
    let mut store = rightkit_embed::VectorStore::open(&path, vector.len())
        .map_err(|error| format!("identified vector store {}: {error}", path.display()))?;
    store
        .put_identified(
            record_id,
            revision,
            &rightkit_embed::VectorIdentity {
                scope: scope.to_owned(),
                content_hash: content_hash(content),
                pipeline_id: pipeline_id.to_owned(),
                stored_form: IDENTIFIED_VECTOR_FORM.to_owned(),
            },
            vector,
            &rightkit_embed::ExecutionIdentity {
                backend: pipeline_id.to_owned(),
                binary: crate::paths::HOST_COMPONENT.to_owned(),
                accelerator: String::new(),
                parity: None,
            },
        )
        .map(|_| ())
        .map_err(|error| format!("identified vector write for {record_id}: {error}"))
}

pub(crate) fn purge_identified_vector(
    conn: &rusqlite::Connection,
    record_id: &str,
) -> Result<(), String> {
    let Some(path) = identified_vector_path(conn) else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let scopes: Vec<String> = {
        let mut statement = conn
            .prepare("SELECT scope_id FROM memories WHERE id = ?1")
            .map_err(|error| format!("identified vector purge lookup for {record_id}: {error}"))?;
        let rows = statement
            .query_map(rusqlite::params![record_id], |row| row.get::<_, String>(0))
            .map_err(|error| format!("identified vector purge lookup for {record_id}: {error}"))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| format!("identified vector purge lookup for {record_id}: {error}"))?
    };
    if scopes.is_empty() {
        return Ok(());
    }
    let mut store = rightkit_embed::VectorStore::open(&path, rightkit_embed::DEFAULT_VECTOR_DIM)
        .map_err(|error| format!("identified vector store {}: {error}", path.display()))?;
    for scope in scopes {
        store
            .purge_record(&scope, record_id)
            .map_err(|error| format!("identified vector purge for {record_id}: {error}"))?;
    }
    Ok(())
}

fn purge_all_identified_vectors(conn: &rusqlite::Connection) -> Result<(), String> {
    let Some(path) = identified_vector_path(conn) else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let pairs: Vec<(String, String)> = {
        let mut statement = conn
            .prepare("SELECT scope_id, id FROM memories")
            .map_err(|error| format!("identified vector purge listing: {error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| format!("identified vector purge listing: {error}"))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| format!("identified vector purge listing: {error}"))?
    };
    let mut store = rightkit_embed::VectorStore::open(&path, rightkit_embed::DEFAULT_VECTOR_DIM)
        .map_err(|error| format!("identified vector store {}: {error}", path.display()))?;
    for (scope, id) in pairs {
        store
            .purge_record(&scope, &id)
            .map_err(|error| format!("identified vector purge for {id}: {error}"))?;
    }
    Ok(())
}

fn valid_opaque_id(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value.is_ascii()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
        && value.as_bytes()[0].is_ascii_alphanumeric()
}

fn valid_registry_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._:-".contains(&byte)
        })
        && (value.as_bytes()[0].is_ascii_lowercase() || value.as_bytes()[0].is_ascii_digit())
}

fn memory_batch_request_hash(request: &MemoryBatchRequest) -> Result<String, MemoryBatchError> {
    let encoded = serde_json::to_vec(request)
        .map_err(|_| MemoryBatchError::Invalid("request is not canonical JSON".into()))?;
    Ok(sha256_bytes(&encoded))
}

fn memory_batch_item_hash(item: &MemoryBatchItem) -> Result<String, MemoryBatchError> {
    let encoded = serde_json::to_vec(item)
        .map_err(|_| MemoryBatchError::Invalid("item is not canonical JSON".into()))?;
    Ok(sha256_bytes(&encoded))
}

fn memory_batch_tier(value: &str) -> Result<MemoryTier, MemoryBatchError> {
    match value {
        "Working" => Ok(MemoryTier::Working),
        "Episodic" => Ok(MemoryTier::Episodic),
        "Semantic" => Ok(MemoryTier::Semantic),
        _ => Err(MemoryBatchError::Invalid("tier is not registered".into())),
    }
}

fn claims_reserved_adapt_authority(item: &MemoryBatchItem) -> bool {
    item.artifact_family == "adapt"
        || item.producer == "adapt_native"
        || item.record_type == "taste_preference"
        || item.client == "membrane_adapt"
        || (item.lifecycle.authority.as_deref() == Some("A2")
            && item.lifecycle.influence_class.as_deref() == Some("behavioral_directive"))
}

fn taste_authority(tier: rightkit_adapt::authority::PrecedenceTier) -> &'static str {
    match tier {
        rightkit_adapt::authority::PrecedenceTier::CurrentExplicitUserInstruction
        | rightkit_adapt::authority::PrecedenceTier::SafetyOrganizationPolicy
        | rightkit_adapt::authority::PrecedenceTier::ExplicitRepositoryPolicy => "A1",
        rightkit_adapt::authority::PrecedenceTier::ExplicitScopedUserPreference
        | rightkit_adapt::authority::PrecedenceTier::ExplicitGlobalUserPreference => "A2",
        rightkit_adapt::authority::PrecedenceTier::InferredScopedUserPreference
        | rightkit_adapt::authority::PrecedenceTier::InferredGlobalUserPreference => "A3",
        rightkit_adapt::authority::PrecedenceTier::TrustedImportedPreference => "A4",
        rightkit_adapt::authority::PrecedenceTier::ProvisionalCandidate => "A5",
    }
}

fn taste_influence(influence: rightkit_adapt::record::InfluenceClass) -> &'static str {
    match influence {
        rightkit_adapt::record::InfluenceClass::BehavioralDirective => "behavioral_directive",
        rightkit_adapt::record::InfluenceClass::Provisional => "provisional",
        rightkit_adapt::record::InfluenceClass::ReferenceOnly => "reference",
    }
}

type DreamSnapshotRow = (String, String, String, String, u64, String, i64, String);

fn dream_snapshot_digest(mut rows: Vec<DreamSnapshotRow>) -> String {
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hash = Sha256Hasher::new();
    let mut field = |bytes: &[u8]| {
        hash.update(&bytes.len().to_le_bytes());
        hash.update(bytes);
    };
    for (id, tier, content, keywords, score_bits, created_at, access_count, scope_id) in rows {
        field(id.as_bytes());
        field(tier.as_bytes());
        field(content.as_bytes());
        field(keywords.as_bytes());
        field(&score_bits.to_le_bytes());
        field(created_at.as_bytes());
        field(&access_count.to_le_bytes());
        field(scope_id.as_bytes());
    }
    hash.finalize()
}

fn dream_registry_digest(entries: &[MemoryEntry]) -> Result<String, String> {
    let rows = entries
        .iter()
        .map(|entry| {
            Ok((
                entry.id.clone(),
                serde_json::to_string(&entry.tier)
                    .map_err(|error| format!("serialize dream tier: {error}"))?,
                entry.content.clone(),
                serde_json::to_string(&entry.keywords)
                    .map_err(|error| format!("serialize dream keywords: {error}"))?,
                entry.score.to_bits(),
                entry.created_at.clone(),
                i64::from(entry.access_count),
                entry.scope_id.clone(),
            ))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(dream_snapshot_digest(rows))
}

fn dream_database_digest(
    connection: &rusqlite::Connection,
    eligible_ids: &HashSet<String>,
) -> Result<String, String> {
    let mut statement = connection
        .prepare(
            "SELECT id, tier, content, keywords, score, created_at, access_count, scope_id
             FROM memories ORDER BY id",
        )
        .map_err(|error| format!("prepare dream corpus snapshot: {error}"))?;
    let rows = statement
        .query_map([], |row| {
            let score = row.get::<_, f64>(4)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                score.to_bits(),
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, String>(7)?,
            ))
        })
        .and_then(|mapped| mapped.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(|error| format!("read dream corpus snapshot: {error}"))?;
    Ok(dream_snapshot_digest(
        rows.into_iter()
            .filter(|row| eligible_ids.contains(&row.0))
            .collect(),
    ))
}

fn recall_eligible_ids_on(
    connection: &rusqlite::Connection,
    as_of_ms: i64,
    include_expired: bool,
) -> rusqlite::Result<HashSet<String>> {
    let expiry_clause = if include_expired {
        ""
    } else {
        " AND (effective_from_ms IS NULL OR effective_from_ms <= ?1) AND (effective_until_ms IS NULL OR ?1 < effective_until_ms) AND (expires_at_ms IS NULL OR ?1 < expires_at_ms)"
    };
    let query = format!(
        "SELECT id FROM memories WHERE NOT EXISTS (SELECT 1 FROM cortex_recall_suppression_v1 s WHERE s.memory_id=memories.id AND s.suppressed=1) AND authority IN ('A1','A2','A3','A4','A5') AND ((lifecycle_state='active' AND superseded_by IS NULL) OR (lifecycle_state='superseded' AND superseded_by IS NOT NULL AND effective_until_ms IS NOT NULL AND ?1 < effective_until_ms)){expiry_clause}"
    );
    connection
        .prepare(&query)?
        .query_map(rusqlite::params![as_of_ms], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<HashSet<_>>>()
}

const RECALL_ELIGIBILITY_ID_CHUNK: usize = 900;

fn recall_eligible_ids_among(
    connection: &rusqlite::Connection,
    as_of_ms: i64,
    include_expired: bool,
    candidate_ids: &[String],
) -> rusqlite::Result<HashSet<String>> {
    lifecycle_visible_ids_among(
        connection,
        as_of_ms,
        include_expired,
        candidate_ids,
        "AND authority IN ('A1','A2','A3','A4','A5')",
    )
}

fn lifecycle_visible_ids_among(
    connection: &rusqlite::Connection,
    as_of_ms: i64,
    include_expired: bool,
    candidate_ids: &[String],
    authority_clause: &str,
) -> rusqlite::Result<HashSet<String>> {
    if candidate_ids.is_empty() {
        return Ok(HashSet::new());
    }
    let expiry_clause = if include_expired {
        ""
    } else {
        " AND (effective_from_ms IS NULL OR effective_from_ms <= ?1) AND (effective_until_ms IS NULL OR ?1 < effective_until_ms) AND (expires_at_ms IS NULL OR ?1 < expires_at_ms)"
    };
    let mut eligible = HashSet::with_capacity(candidate_ids.len());
    for chunk in candidate_ids.chunks(RECALL_ELIGIBILITY_ID_CHUNK) {
        let placeholders = (0..chunk.len())
            .map(|i| format!("?{}", i + 2))
            .collect::<Vec<_>>()
            .join(",");
        let query = format!(
            "SELECT id FROM memories WHERE id IN ({placeholders}) AND NOT EXISTS (SELECT 1 FROM cortex_recall_suppression_v1 s WHERE s.memory_id=memories.id AND s.suppressed=1) {authority_clause} AND ((lifecycle_state='active' AND superseded_by IS NULL) OR (lifecycle_state='superseded' AND superseded_by IS NOT NULL AND effective_until_ms IS NOT NULL AND ?1 < effective_until_ms)){expiry_clause}"
        );
        let mut statement = connection.prepare(&query)?;
        let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
        params.push(&as_of_ms);
        for id in chunk {
            params.push(id);
        }
        let rows = statement.query_map(params.as_slice(), |row| row.get::<_, String>(0))?;
        for row in rows {
            eligible.insert(row?);
        }
    }
    Ok(eligible)
}

fn expired_curation_ids_on(
    connection: &rusqlite::Connection,
    as_of_ms: i64,
) -> rusqlite::Result<HashSet<String>> {
    connection
        .prepare(
            "SELECT id FROM memories
             WHERE authority IN ('A1','A2','A3','A4','A5')
               AND lifecycle_state='active' AND superseded_by IS NULL
               AND ((effective_until_ms IS NOT NULL AND effective_until_ms <= ?1)
                 OR (expires_at_ms IS NOT NULL AND expires_at_ms <= ?1))",
        )?
        .query_map(rusqlite::params![as_of_ms], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<HashSet<_>>>()
}

fn db_path(db: &MemDb) -> Option<PathBuf> {
    db.lock()
        .query_row("PRAGMA database_list", [], |row| row.get::<_, String>(2))
        .ok()
        .and_then(|path| {
            let trimmed = path.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(trimmed))
            }
        })
}

pub(crate) fn workspace_root_for_store(db_path: Option<&Path>) -> Option<PathBuf> {
    let db_path = db_path?;
    db_path
        .ancestors()
        .find(|ancestor| ancestor.file_name().is_some_and(|name| name == "tools"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

pub fn operation_attribution_for_store(
    db_path: Option<&Path>,
) -> Result<OperationAttribution, String> {
    let Some(workspace_root) = workspace_root_for_store(db_path) else {
        let installation_id = rightkit_logs::identity::random_uuid();
        let service_instance_id = rightkit_logs::identity::random_uuid();
        return OperationAttribution::new(
            &installation_id,
            &service_instance_id,
            &format!("ws.{}", &content_hash("workspace.unknown")[..32]),
        )
        .map_err(|error| error.to_string());
    };
    let paths = crate::installation_identity::InstallationPaths::for_workspace(&workspace_root);
    let identity = crate::installation_identity::load_or_create_installation(&paths.identity)
        .map_err(|error| format!("load operation installation identity: {error}"))?;
    let service_instance_id = crate::service::resident_service_id()
        .map(str::to_owned)
        .or_else(|| crate::paths::host_env("SERVICE_INSTANCE_ID").ok())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(rightkit_logs::identity::random_uuid);
    let workspace_seed = crate::paths::host_env("WORKSPACE_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            workspace_root
                .file_name()
                .map(|value| value.to_string_lossy().to_ascii_lowercase())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "unknown".to_string())
        });
    OperationAttribution::new(
        &identity.installation_id,
        &service_instance_id,
        &format!("ws.{}", &content_hash(&workspace_seed)[..32]),
    )
    .map_err(|error| error.to_string())
}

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

impl MemoryStore {
    /// Backed by an ephemeral in-memory database (tests / no home dir).
    pub fn new() -> Self {
        Self::open(MemDb::open_in_memory())
    }

    /// Load persisted entries from `db` and write through to it.
    pub fn open(db: MemDb) -> Self {
        Self::try_open(db).unwrap_or_else(|e| panic!("memory registry load failed: {e}"))
    }

    pub fn try_open(db: MemDb) -> Result<Self, String> {
        let attribution = operation_attribution_for_store(db_path(&db).as_deref())?;
        Self::try_open_with_operation_attribution_mode(db, attribution, true, None)
    }

    pub fn try_open_with_embedder(db: MemDb, embedder: Arc<dyn Embedder>) -> Result<Self, String> {
        let attribution = operation_attribution_for_store(db_path(&db).as_deref())?;
        Self::try_open_with_operation_attribution_mode(db, attribution, true, Some(embedder))
    }

    pub fn try_open_lexical(db: MemDb) -> Result<Self, String> {
        let attribution = operation_attribution_for_store(db_path(&db).as_deref())?;
        Self::try_open_with_operation_attribution_mode(db, attribution, false, None)
    }

    pub fn open_with_operation_attribution(db: MemDb, attribution: OperationAttribution) -> Self {
        Self::try_open_with_operation_attribution(db, attribution)
            .unwrap_or_else(|error| panic!("memory registry load failed: {error}"))
    }

    pub fn try_open_with_operation_attribution(
        db: MemDb,
        attribution: OperationAttribution,
    ) -> Result<Self, String> {
        Self::try_open_with_operation_attribution_mode(db, attribution, true, None)
    }

    fn try_open_with_operation_attribution_mode(
        db: MemDb,
        attribution: OperationAttribution,
        initialize_embedder: bool,
        supplied_embedder: Option<Arc<dyn Embedder>>,
    ) -> Result<Self, String> {
        let initialization_started = std::time::Instant::now();
        let schema_started = std::time::Instant::now();
        if initialize_embedder {
            crate::cortex_lifecycle::ensure_memory_schema(&db.lock())
                .map_err(|error| format!("Cortex lifecycle schema: {error}"))?;
        } else {
            let conn = db.lock();
            let version = rightkit_db::user_version(&conn)
                .map_err(|error| format!("Cortex schema version unreadable: {error}"))?;
            if version != rightkit_memory_store::memdb::LATEST_SCHEMA_VERSION {
                return Err(format!(
                    "Cortex schema version {version} is not readable by lexical owner (expected {})",
                    rightkit_memory_store::memdb::LATEST_SCHEMA_VERSION
                ));
            }
            conn.query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='memories'",
                [],
                |_| Ok(()),
            )
            .map_err(|error| format!("Cortex memories table unavailable: {error}"))?;
        }
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "cortex_store_initialization",
            "stage": "schema",
            "elapsedMs": schema_started.elapsed().as_millis() as u64,
        }));
        let mut registry = if initialize_embedder {
            MemoryRegistry::new_indexed()
        } else {
            MemoryRegistry::new()
        };
        let db_path = db_path(&db);
        let embedder_started = std::time::Instant::now();
        let (embedder, embedder_issue, writes_enabled) = if initialize_embedder {
            if let Some(embedder) = supplied_embedder {
                (embedder, None, true)
            } else {
                default_embedder()
            }
        } else {
            (
                Arc::new(HashEmbedder::new()) as Arc<dyn Embedder>,
                Some("foreground lexical owner: embedding backend not initialized".to_owned()),
                false,
            )
        };
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "cortex_store_initialization",
            "stage": "embedder",
            "elapsedMs": embedder_started.elapsed().as_millis() as u64,
            "requested": initialize_embedder,
        }));
        let hydration_started = std::time::Instant::now();
        {
            let conn = db.lock();
            type HydrationRow = (
                String,
                String,
                String,
                String,
                f64,
                String,
                i64,
                Option<Vec<u8>>,
                String,
                Option<String>,
            );
            let rows: Vec<HydrationRow> = conn
                .prepare(
                    "SELECT id, tier, content, keywords, score, created_at, access_count, embedding_q, scope_id, embed_model \
                     FROM memories",
                )
                .and_then(|mut stmt| {
                    stmt.query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, f64>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, i64>(6)?,
                            r.get::<_, Option<Vec<u8>>>(7)?,
                            r.get::<_, String>(8)?,
                            r.get::<_, Option<String>>(9)?,
                        ))
                    })
                    .and_then(|rows| rows.collect())
                })
                .map_err(|e| format!("registry row load failed: {e}"))?;
            let row_count = rows.len();
            let current_model = initialize_embedder.then(|| embedder.model_id());
            let mut foreign_model_rows = 0usize;
            for (
                id,
                tier,
                content,
                keywords,
                score,
                created_at,
                access_count,
                embedding_q,
                scope_id,
                embed_model,
            ) in rows
            {
                let foreign = matches!(
                    (current_model, embed_model.as_deref()),
                    (Some(current), Some(stored)) if stored != current
                );
                foreign_model_rows += usize::from(foreign);
                let embedding = match embedding_q {
                    Some(blob) => Some(quantized_blob_to_embedding(&blob).ok_or_else(|| {
                        format!("registry row {id:?} has invalid quantized embedding")
                    })?),
                    None => None,
                };
                let tier = serde_json::from_str(&tier)
                    .map_err(|e| format!("registry row {id:?} has invalid tier: {e}"))?;
                let keywords = serde_json::from_str(&keywords)
                    .map_err(|e| format!("registry row {id:?} has invalid keywords: {e}"))?;
                if access_count < 0 {
                    return Err(format!("registry row {id:?} has negative access_count"));
                }
                registry.insert(MemoryEntry {
                    id,
                    tier,
                    content,
                    keywords,
                    score,
                    created_at,
                    access_count: access_count as u32,
                    embedding: embedding.filter(|_| !foreign),
                    scope_id,
                });
            }
            crate::lifecycle_log::emit(serde_json::json!({
                "event": "cortex_store_initialization",
                "stage": "hydration",
                "elapsedMs": hydration_started.elapsed().as_millis() as u64,
                "rowCount": row_count,
                "foreignModelRows": foreign_model_rows,
            }));
        }
        let store = Self {
            registry: Arc::new(RwLock::new(registry)),
            db,
            db_path,
            embedder,
            query_embedding_cache: Arc::new(Mutex::new(QueryEmbeddingCache::default())),
            routing_policy: Arc::new(Mutex::new(RoutingPolicy::new())),
            effectiveness_history: Arc::new(Mutex::new(Vec::new())),
            pending_injections: Arc::new(Mutex::new(Vec::new())),
            last_route: Arc::new(Mutex::new(None)),
            last_recall_status: Arc::new(Mutex::new(None)),
            last_recall_lexical_mode: Arc::new(Mutex::new(None)),
            dream_status: Arc::new(Mutex::new(DreamStatus {
                agent_id: "dream-memory".into(),
                status: "idle".into(),
                model: DreamAgentPolicy::restricted().model,
                shell_allowed: false,
                read_count: 0,
                consolidated_count: 0,
                pruned_count: 0,
                quarantined_count: 0,
                duplicate_quarantined_count: 0,
            })),
            embedder_issue,
            writes_enabled,
            last_persist_error: Arc::new(Mutex::new(None)),
            operation_attribution: attribution,
        };
        if initialize_embedder && store.embedder.model_id() != "hash-256" {
            let embedder = store.embedder.clone();
            std::thread::Builder::new()
                .name("cortex-embedder-warmup".to_string())
                .spawn(move || {
                    let started = std::time::Instant::now();
                    crate::lifecycle_log::emit(serde_json::json!({
                        "event": "cortex_embedder_readiness",
                        "stage": "started",
                    }));
                    match embedder.try_embed_query("Membrane semantic readiness") {
                        Ok(_) => crate::lifecycle_log::emit(serde_json::json!({
                            "event": "cortex_embedder_readiness",
                            "stage": "ready",
                            "elapsedMs": started.elapsed().as_millis() as u64,
                        })),
                        Err(error) => crate::lifecycle_log::emit(serde_json::json!({
                            "event": "cortex_embedder_readiness",
                            "stage": "failed",
                            "elapsedMs": started.elapsed().as_millis() as u64,
                            "error": error,
                        })),
                    }
                })
                .map_err(|error| format!("start Cortex embedder warmup: {error}"))?;
        }
        crate::lifecycle_log::emit(serde_json::json!({
            "event": "cortex_store_initialization",
            "stage": "complete",
            "elapsedMs": initialization_started.elapsed().as_millis() as u64,
        }));
        Ok(store)
    }

    pub(crate) fn with_embedder(&self, embedder: Arc<dyn Embedder>) -> Self {
        Self {
            embedder,
            embedder_issue: None,
            ..self.clone()
        }
    }

    pub fn record_external_lifecycle(
        &self,
        context: &MemoryEventContext,
        operation: &str,
        outcome: ExternalOutcome<'_>,
        record: ExternalRecord<'_>,
        quantity: usize,
    ) -> Result<(), String> {
        let ExternalOutcome {
            stage,
            status,
            reason_code,
        } = outcome;
        let ExternalRecord {
            memory_id,
            scope_id,
            artifact_family,
            producer,
        } = record;
        if !matches!(operation, "read" | "write" | "update" | "delete")
            || !matches!(
                status,
                "success" | "empty" | "skipped" | "failed" | "timeout" | "unavailable"
            )
            || reason_code.trim().is_empty()
            || !crate::context_telemetry::registered_artifact_family(artifact_family)
            || !valid_registry_token(producer)
        {
            return Err("external lifecycle attribution is invalid".into());
        }
        let base_id = format!("external.{}", rightkit_logs::identity::random_uuid());
        let ts = crate::time::now_iso();
        let metadata = MemoryRecordMetadata {
            artifact_family: artifact_family.to_string(),
            producer: producer.to_string(),
            record_type: "external_attempt".to_string(),
        };
        let events = terminal_lifecycle_events(
            LifecycleBase {
                attribution: &self.operation_attribution,
                ts: &ts,
                context,
                metadata: &metadata,
                operation,
                scope_id,
                memory_id,
                quantity,
            },
            &base_id,
            stage,
            status,
            Some(reason_code),
        );
        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|error| {
            self.persist_error(format!("external lifecycle transaction failed: {error}"))
        })?;
        append_context_events_on(&tx, &ContextEventBatch { events }).map_err(|error| {
            self.persist_error(format!("external lifecycle append failed: {error}"))
        })?;
        tx.commit().map_err(|error| {
            self.persist_error(format!("external lifecycle commit failed: {error}"))
        })?;
        drop(conn);
        self.flush_event_outbox()?;
        Ok(())
    }

    fn persist_entry_with_record_on(
        &self,
        conn: &rusqlite::Connection,
        entry: &MemoryEntry,
        updated_at: &str,
        source_ids: &[String],
        metadata: &MemoryRecordMetadata,
    ) -> Result<(), String> {
        self.persist_entry_with_record_lifecycle_on(
            conn,
            entry,
            updated_at,
            source_ids,
            metadata,
            &MemoryLifecycleInputV1::default(),
        )
    }

    fn persist_entry_with_record_lifecycle_on(
        &self,
        conn: &rusqlite::Connection,
        entry: &MemoryEntry,
        updated_at: &str,
        source_ids: &[String],
        metadata: &MemoryRecordMetadata,
        lifecycle: &MemoryLifecycleInputV1,
    ) -> Result<(), String> {
        refuse_secret_material(&entry.content, &entry.keywords)?;
        lifecycle.validate()?;
        if !self.writes_enabled {
            let err = self.embedder_issue.clone().unwrap_or_else(|| {
                "memory writes disabled because the configured embedder is unavailable".into()
            });
            self.set_last_persist_error(err.clone());
            return Err(err);
        }
        let tier = serde_json::to_string(&entry.tier).unwrap_or_else(|_| "\"Episodic\"".into());
        let keywords = serde_json::to_string(&entry.keywords).unwrap_or_else(|_| "[]".into());
        let stored_producer: Option<String> = conn
            .query_row(
                "SELECT producer FROM memories WHERE id = ?1",
                rusqlite::params![entry.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| self.persist_error(format!("memory producer lookup failed: {e}")))?;
        if let Some(stored) = stored_producer {
            if crate::memory_provenance::is_reserved_producer(&stored)
                && !crate::memory_provenance::is_reserved_producer(&metadata.producer)
            {
                return Err(self.persist_error(format!(
                    "memory persist refused for {}: the row was pushed ({stored}) and only a push may rewrite it",
                    entry.id
                )));
            }
        }
        let source_ids = serde_json::to_string(source_ids)
            .map_err(|e| self.persist_error(format!("memory provenance encode failed: {e}")))?;
        let blob_q = entry.embedding.as_deref().map(embedding_to_quantized_blob);
        conn.execute(
            "INSERT INTO memories
                 (id, tier, content, keywords, score, created_at, updated_at, access_count, embedding_q, scope_id, content_hash, embed_model, source_ids, artifact_family, producer, record_type, authority, influence_class, effective_from_ms, effective_until_ms, expires_at_ms, review_after_ms, priority_class, confidence, confidence_basis, sensitivity, derivation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, COALESCE(?17, 'A2'), COALESCE(?18, 'reference'), ?19, ?20, ?21, ?22, COALESCE(?23, 'normal'), ?24, ?25, ?27, ?28)
             ON CONFLICT(id) DO UPDATE SET
                 tier=excluded.tier, content=excluded.content, keywords=excluded.keywords,
                 score=excluded.score, updated_at=excluded.updated_at,
                 embedding_q=excluded.embedding_q, scope_id=excluded.scope_id,
                 content_hash=excluded.content_hash, embed_model=excluded.embed_model,
                 source_ids=excluded.source_ids, artifact_family=excluded.artifact_family,
                 producer=excluded.producer, record_type=excluded.record_type,
                 authority=COALESCE(?17, memories.authority),
                 influence_class=COALESCE(?18, memories.influence_class),
                 effective_from_ms=COALESCE(excluded.effective_from_ms, memories.effective_from_ms),
                 effective_until_ms=COALESCE(excluded.effective_until_ms, memories.effective_until_ms),
                 expires_at_ms=COALESCE(excluded.expires_at_ms, memories.expires_at_ms),
                 review_after_ms=COALESCE(excluded.review_after_ms, memories.review_after_ms),
                 priority_class=CASE WHEN ?26 THEN excluded.priority_class ELSE memories.priority_class END,
                 confidence=COALESCE(excluded.confidence, memories.confidence),
                 confidence_basis=COALESCE(excluded.confidence_basis, memories.confidence_basis),
                 -- CTX-004: a re-write is an admission too; it re-binds the
                 -- classification from the evidence THIS write carries. It can
                 -- never leave (or restore) the unavailable marker on a live row.
                 sensitivity=excluded.sensitivity, derivation=excluded.derivation",
            rusqlite::params![
                entry.id,
                tier,
                entry.content,
                keywords,
                entry.score,
                entry.created_at,
                updated_at,
                entry.access_count as i64,
                blob_q,
                entry.scope_id,
                content_hash(&entry.content),
                self.embedder.model_id(),
                source_ids,
                metadata.artifact_family,
                metadata.producer,
                metadata.record_type,
                lifecycle.authority.as_deref(),
                lifecycle.influence_class.as_deref(),
                lifecycle.effective_from_ms,
                lifecycle.effective_until_ms,
                lifecycle.expires_at_ms,
                lifecycle.review_after_ms,
                lifecycle.priority_class.as_deref(),
                lifecycle.confidence,
                lifecycle.confidence_basis.as_deref(),
                lifecycle.priority_class.is_some(),
                classify_sensitivity(false),
                classify_derivation(metadata, lifecycle),
            ],
        )
        .map_err(|e| self.persist_error(format!("memory persist failed for {}: {e}", entry.id)))?;
        if entry.scope_id.starts_with("virtual:") {
            rightkit_memory_store::memdb::stamp_named_scopes_on(conn).map_err(|e| {
                self.persist_error(format!("memory scope stamp failed for {}: {e}", entry.id))
            })?;
        }
        if let Some(embedding) = entry.embedding.as_deref() {
            put_identified_vector(
                conn,
                &entry.id,
                &entry.scope_id,
                updated_at,
                &entry.content,
                self.embedder.model_id(),
                embedding,
            )
            .map_err(|e| self.persist_error(e))?;
        }
        conn.execute(
            "DELETE FROM deletions WHERE id = ?1",
            rusqlite::params![entry.id],
        )
        .map_err(|e| {
            self.persist_error(format!(
                "memory tombstone cleanup failed for {}: {e}",
                entry.id
            ))
        })?;
        conn.execute(
            "DELETE FROM links WHERE src_id = ?1",
            rusqlite::params![entry.id],
        )
        .map_err(|e| self.persist_error(format!("link cleanup failed for {}: {e}", entry.id)))?;
        for dst in crate::markdown::wikilinks(&entry.content) {
            conn.execute(
                "INSERT INTO links (src_id, dst_slug) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                rusqlite::params![entry.id, dst],
            )
            .map_err(|e| {
                self.persist_error(format!("link persist failed for {}: {e}", entry.id))
            })?;
        }
        self.sync_fts5_projection_on(conn, &entry.id)?;
        Ok(())
    }

    /// Makes the lexical index match the `memories` row, which may be gone.
    fn sync_fts5_projection_on(&self, conn: &rusqlite::Connection, id: &str) -> Result<(), String> {
        let row: Option<(String, String, String, String, String, String)> = conn
            .query_row(
                "SELECT record_type, scope_id, lifecycle_state, authority, content, keywords
                   FROM memories WHERE id = ?1",
                rusqlite::params![id],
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
            .optional()
            .map_err(|e| self.persist_error(format!("fts5 sync lookup failed for {id}: {e}")))?;
        let Some((record_type, scope_id, lifecycle, authority, content, keywords)) = row else {
            return rightkit_memory_store::Fts5Projection::new(conn)
                .delete(id)
                .map_err(|e| self.persist_error(format!("fts5 removal failed for {id}: {e}")));
        };
        rightkit_memory_store::Fts5Projection::new(conn)
            .upsert_within(&rightkit_memory_store::Fts5Document {
                record_id: id.to_string(),
                record_type,
                session_id: None,
                scope_id,
                lifecycle,
                authority,
                content,
                keywords,
            })
            .map_err(|e| self.persist_error(format!("fts5 sync failed for {id}: {e}")))
    }

    pub fn backfill_links(&self) -> (usize, usize) {
        let conn = self.db.lock();
        conn.execute("DELETE FROM links", []).unwrap_or_default();
        let rows: Vec<(String, String)> = match conn.prepare("SELECT id, content FROM memories") {
            Ok(mut stmt) => stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map(|it| it.flatten().collect())
                .unwrap_or_default(),
            Err(_) => return (0, 0),
        };
        let mut edges = 0usize;
        for (id, content) in &rows {
            for dst in crate::markdown::wikilinks(content) {
                if conn
                    .execute(
                        "INSERT INTO links (src_id, dst_slug) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
                        rusqlite::params![id, dst],
                    )
                    .unwrap_or(0)
                    > 0
                {
                    edges += 1;
                }
            }
        }
        let resolvable = conn
            .query_row(
                "SELECT COUNT(DISTINCT dst_slug) FROM links l \
                 WHERE EXISTS (SELECT 1 FROM memories m WHERE m.id = l.dst_slug OR m.id LIKE '%/' || l.dst_slug)",
                [],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0) as usize;
        (edges, resolvable)
    }

    pub fn linked_neighbors(
        &self,
        seed_ids: &[String],
        scopes: &[String],
        limit: usize,
    ) -> Vec<(MemoryEntry, f32)> {
        const NEIGHBOR_SCORE: f32 = 0.3;
        if seed_ids.is_empty() || limit == 0 {
            return Vec::new();
        }
        let slugs: Vec<(String, String)> = {
            let conn = self.db.lock();
            let mut stmt = match conn.prepare("SELECT dst_slug FROM links WHERE src_id = ?1") {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
            let mut out = Vec::new();
            for sid in seed_ids {
                if let Ok(rows) = stmt.query_map(rusqlite::params![sid], |r| r.get::<_, String>(0))
                {
                    out.extend(rows.flatten().map(|slug| (sid.clone(), slug)));
                }
            }
            out
        };
        if slugs.is_empty() {
            return Vec::new();
        }
        let reg = self.registry.read().unwrap_or_else(|e| e.into_inner());
        let seed_set: std::collections::HashSet<&String> = seed_ids.iter().collect();
        let mut graph = MemoryGraph::new();
        for sid in seed_ids {
            graph.add_node(diagnostic_node(sid));
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for (seed_id, slug) in &slugs {
            for scope in scopes {
                let cand_id = format!("{scope}/{slug}");
                if seed_set.contains(&cand_id) || !seen.insert(cand_id.clone()) {
                    continue;
                }
                if let Some(entry) = reg.get(&cand_id) {
                    graph.add_node(diagnostic_node(&cand_id));
                    graph.add_edge(MemoryEdge {
                        from: seed_id.clone(),
                        to: cand_id.clone(),
                        relation: "wikilink".to_string(),
                        created_at: String::new(),
                    });
                    out.push((entry.clone(), NEIGHBOR_SCORE));
                    break;
                }
            }
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    fn persist_entry(&self, entry: &MemoryEntry) -> Result<(), String> {
        self.persist_entry_with_metadata(entry, &MemoryRecordMetadata::default())
    }

    fn persist_entry_with_metadata(
        &self,
        entry: &MemoryEntry,
        metadata: &MemoryRecordMetadata,
    ) -> Result<(), String> {
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("memory transaction failed: {e}")))?;
        let existed = tx
            .query_row(
                "SELECT 1 FROM memories WHERE id = ?1",
                rusqlite::params![entry.id],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| self.persist_error(format!("memory event lookup failed: {e}")))?
            .is_some();
        self.persist_entry_with_record_on(&tx, entry, &crate::time::now_iso(), &[], metadata)?;
        log_memory_event(
            &self.operation_attribution,
            &tx,
            MemoryEvent {
                kind: if existed { "update" } else { "put" },
                memory_id: Some(&entry.id),
                scope_id: Some(&entry.scope_id),
                context: &MemoryEventContext::default(),
                quantity: 1,
                metadata: None,
            },
        )
        .map_err(|e| self.persist_error(format!("memory lifecycle event failed: {e}")))?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("memory commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.clear_last_persist_error();
        Ok(())
    }

    fn delete_entry(&self, id: &str, context: &MemoryEventContext) -> Result<(), String> {
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("memory delete transaction failed: {e}")))?;
        crate::cortex_lifecycle::migrate_agent_sources(&tx)
            .map_err(|e| self.persist_error(format!("memory delete schema upgrade failed: {e}")))?;
        let snapshot = tx
            .query_row(
                "SELECT scope_id, artifact_family, producer, record_type
                   FROM memories WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        MemoryRecordMetadata {
                            artifact_family: row.get(1)?,
                            producer: row.get(2)?,
                            record_type: row.get(3)?,
                        },
                    ))
                },
            )
            .optional()
            .map_err(|e| {
                self.persist_error(format!("memory delete lookup failed for {id}: {e}"))
            })?;
        purge_identified_vector(&tx, id).map_err(|e| self.persist_error(e))?;
        tx.execute("DELETE FROM memories WHERE id = ?1", rusqlite::params![id])
            .map_err(|e| self.persist_error(format!("memory delete failed for {id}: {e}")))?;
        self.sync_fts5_projection_on(&tx, id)?;
        // Link targets are words out of the deleted text.
        tx.execute("DELETE FROM links WHERE src_id = ?1", rusqlite::params![id])
            .map_err(|e| self.persist_error(format!("link cleanup failed for {id}: {e}")))?;
        tx.execute(
            "INSERT INTO deletions (id, deleted_at) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET deleted_at=excluded.deleted_at",
            rusqlite::params![id, crate::time::now_iso()],
        )
        .map_err(|e| {
            self.persist_error(format!("memory deletion tombstone failed for {id}: {e}"))
        })?;
        if let Some((scope_id, metadata)) = snapshot.as_ref() {
            log_memory_event(
                &self.operation_attribution,
                &tx,
                MemoryEvent {
                    kind: "delete",
                    memory_id: Some(id),
                    scope_id: Some(scope_id),
                    context,
                    quantity: 1,
                    metadata: Some(metadata),
                },
            )
            .map_err(|e| self.persist_error(format!("memory delete event failed for {id}: {e}")))?;
        }
        tx.commit()
            .map_err(|e| self.persist_error(format!("memory delete commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        let _ = self
            .registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        self.clear_last_persist_error();
        Ok(())
    }

    pub fn dream_now(&self, today: &str) -> Result<DreamStatus, String> {
        self.dream_now_observed(today, &MemoryEventContext::new("curate"))
    }

    pub fn dream_now_observed(
        &self,
        today: &str,
        context: &MemoryEventContext,
    ) -> Result<DreamStatus, String> {
        self.dream_now_inner(today, context, None)
            .map(|(status, _)| status)
    }

    pub fn dream_now_guarded(
        &self,
        today: &str,
        guard: &crate::background_review::CurateGuard,
    ) -> Result<
        (
            DreamStatus,
            Vec<crate::background_review::ReviewGuardRefusal>,
        ),
        String,
    > {
        self.dream_now_inner(today, &MemoryEventContext::new("curate"), Some(guard))
    }

    fn dream_now_inner(
        &self,
        today: &str,
        context: &MemoryEventContext,
        guard: Option<&crate::background_review::CurateGuard>,
    ) -> Result<
        (
            DreamStatus,
            Vec<crate::background_review::ReviewGuardRefusal>,
        ),
        String,
    > {
        let policy = DreamAgentPolicy::restricted();
        let as_of_ms = crate::time::now_millis() as i64;
        let eligible_ids = self.recall_eligible_ids_at(as_of_ms, false);
        let entries = self
            .registry
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .all()
            .into_iter()
            .filter(|entry| eligible_ids.contains(&entry.id))
            .cloned()
            .collect::<Vec<_>>();
        let expected_corpus = dream_registry_digest(&entries)?;
        // Adapt records are sealed: consolidating one would rewrite its text.
        let sealed: HashSet<String> = {
            let conn = self.db.lock();
            let mut statement = conn
                .prepare("SELECT id FROM memories WHERE artifact_family='adapt'")
                .map_err(|e| self.persist_error(format!("dream adapt lookup failed: {e}")))?;
            let ids: HashSet<String> = statement
                .query_map([], |row| row.get(0))
                .and_then(Iterator::collect)
                .map_err(|e| self.persist_error(format!("dream adapt lookup failed: {e}")))?;
            ids
        };
        *self
            .dream_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = DreamStatus {
            agent_id: "dream-memory".into(),
            status: "running".into(),
            model: policy.model.clone(),
            shell_allowed: policy.shell_allowed,
            read_count: entries.len(),
            consolidated_count: 0,
            pruned_count: 0,
            quarantined_count: 0,
            duplicate_quarantined_count: 0,
        };

        if policy.shell_allowed {
            return Err("dream agent policy unexpectedly allows shell".into());
        }
        let mut refusals: Vec<crate::background_review::ReviewGuardRefusal> = Vec::new();
        let planned: Vec<MemoryEntry> = match guard {
            Some(guard) => {
                let unguarded = consolidate_dream_memories(&entries, today);
                for id in unguarded
                    .consolidated
                    .iter()
                    .flat_map(|item| item.source_ids.iter())
                    .chain(unguarded.duplicate_quarantine_ids.iter())
                    .chain(unguarded.quarantined_ids.iter())
                {
                    if guard.protected.contains(id)
                        && !refusals.iter().any(|refusal| {
                            matches!(refusal, crate::background_review::ReviewGuardRefusal::ProtectedTarget { memory_id, .. } if memory_id == id)
                        })
                    {
                        refusals.push(
                            crate::background_review::ReviewGuardRefusal::ProtectedTarget {
                                proposal_id: "curate".to_owned(),
                                memory_id: id.clone(),
                            },
                        );
                    }
                }
                entries
                    .iter()
                    .filter(|entry| !guard.protected.contains(&entry.id))
                    .cloned()
                    .collect()
            }
            None => entries.clone(),
        };
        let planned: Vec<MemoryEntry> = planned
            .into_iter()
            .filter(|entry| !sealed.contains(&entry.id))
            .collect();
        let mut plan = consolidate_dream_memories(&planned, today);
        let prepared_embeddings = plan
            .consolidated
            .iter()
            .map(|consolidated| {
                let content = consolidated.content.trim();
                if consolidated.id.is_empty() || content.is_empty() {
                    return Err("dream consolidation produced an empty id or content".into());
                }
                self.embed_for_write(content)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut consolidated_entries = Vec::with_capacity(plan.consolidated.len());
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| self.persist_error(format!("dream transaction failed: {e}")))?;
        let current_eligible = recall_eligible_ids_on(&tx, as_of_ms, false).map_err(|error| {
            self.persist_error(format!("dream eligibility lookup failed: {error}"))
        })?;
        let current_corpus = dream_database_digest(&tx, &current_eligible)?;
        if current_corpus != expected_corpus {
            let error = "memory DB changed while dream consolidation was preparing writes";
            self.dream_status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .status = format!("failed: {error}");
            return Err(error.into());
        }
        let expired_ids = expired_curation_ids_on(&tx, as_of_ms)
            .map_err(|error| self.persist_error(format!("dream expired lookup failed: {error}")))?;
        plan.quarantined_ids.extend(expired_ids.iter().cloned());
        plan.quarantined_ids.sort();
        plan.quarantined_ids.dedup();
        if let Some(guard) = guard {
            plan.quarantined_ids.retain(|id| {
                let keep = !guard.protected.contains(id);
                if !keep {
                    refusals.push(
                        crate::background_review::ReviewGuardRefusal::ProtectedTarget {
                            proposal_id: "curate".to_owned(),
                            memory_id: id.clone(),
                        },
                    );
                }
                keep
            });
        }
        let mut never_exposed = Vec::with_capacity(plan.quarantined_ids.len());
        for id in &plan.quarantined_ids {
            if expired_ids.contains(id) {
                never_exposed.push(id.clone());
                continue;
            }
            let exposure = tx
                .query_row(
                    "SELECT m.inject_count,
                            EXISTS(
                                SELECT 1 FROM memory_event_log e
                                WHERE e.memory_id = m.id
                                  AND e.event_kind IN ('put', 'update', 'curate_consolidate')
                            )
                     FROM memories m WHERE m.id = ?1",
                    rusqlite::params![id],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
                )
                .optional()
                .map_err(|e| {
                    self.persist_error(format!("dream exposure lookup failed for {id}: {e}"))
                })?
                .unwrap_or((0, false));
            if exposure.0 == 0 && exposure.1 {
                never_exposed.push(id.clone());
            }
        }
        plan.quarantined_ids = never_exposed;
        if let Some(guard) = guard {
            let touched: std::collections::BTreeSet<&str> = plan
                .consolidated
                .iter()
                .map(|item| item.id.as_str())
                .chain(plan.duplicate_quarantine_ids.iter().map(String::as_str))
                .chain(plan.quarantined_ids.iter().map(String::as_str))
                .collect();
            if !guard
                .ledger
                .is_cleared(crate::background_review::CURATE_ROUTE)
            {
                let mut lines: Vec<String> = Vec::new();
                for item in &plan.consolidated {
                    lines.push(
                        serde_json::json!({
                            "route": crate::background_review::CURATE_ROUTE,
                            "kind": "consolidate",
                            "id": item.id,
                            "sources": item.source_ids,
                        })
                        .to_string(),
                    );
                }
                for (kind, ids) in [
                    ("quarantine_duplicate", &plan.duplicate_quarantine_ids),
                    ("quarantine_low_effectiveness", &plan.quarantined_ids),
                ] {
                    for id in ids {
                        lines.push(
                            serde_json::json!({
                                "route": crate::background_review::CURATE_ROUTE,
                                "kind": kind,
                                "id": id,
                            })
                            .to_string(),
                        );
                    }
                }
                guard
                    .record_dry_run(&lines)
                    .map_err(|error| self.persist_error(format!("curate dry run: {error}")))?;
                refusals.push(crate::background_review::ReviewGuardRefusal::DryRunOnly {
                    route: crate::background_review::CURATE_ROUTE.to_owned(),
                });
                let status = DreamStatus {
                    agent_id: "dream-memory".into(),
                    status: "dry_run".into(),
                    model: policy.model,
                    shell_allowed: policy.shell_allowed,
                    read_count: entries.len(),
                    consolidated_count: 0,
                    pruned_count: 0,
                    quarantined_count: 0,
                    duplicate_quarantined_count: 0,
                };
                *self
                    .dream_status
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = status.clone();
                return Ok((status, refusals));
            }
            if let Err(refusal) = crate::background_review::check_touched_breaker(
                touched.len(),
                entries.len(),
                guard.percent,
            ) {
                let reason = format!("{}: {refusal:?}", refusal.code());
                self.dream_status
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .status = format!("failed: {reason}");
                return Err(reason);
            }
        }
        for (consolidated, embedding) in plan.consolidated.iter().zip(prepared_embeddings) {
            let content = consolidated.content.trim();
            let (access, created_at, mut metadata) = tx
                .query_row(
                    "SELECT access_count, created_at, artifact_family, producer, record_type
                       FROM memories WHERE id = ?1",
                    rusqlite::params![consolidated.id],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            MemoryRecordMetadata {
                                artifact_family: r.get(2)?,
                                producer: r.get(3)?,
                                record_type: r.get(4)?,
                            },
                        ))
                    },
                )
                .map_err(|e| {
                    self.persist_error(format!(
                        "dream counter load failed for {}: {e}",
                        consolidated.id
                    ))
                })?;
            let entry = MemoryEntry {
                id: consolidated.id.clone(),
                tier: MemoryTier::Semantic,
                embedding: Some(embedding),
                content: content.to_string(),
                keywords: consolidated.keywords.clone(),
                score: 0.9,
                created_at,
                access_count: access as u32,
                scope_id: consolidated.scope_id.clone(),
            };
            let updated_at = crate::time::now_iso();
            // A pushed row keeps its producer: only a push may replace it.
            if !crate::memory_provenance::is_reserved_producer(&metadata.producer) {
                metadata.producer = "dream_memory".to_string();
            }
            self.persist_entry_with_record_on(
                &tx,
                &entry,
                &updated_at,
                &consolidated.source_ids,
                &metadata,
            )?;
            log_memory_event(
                &self.operation_attribution,
                &tx,
                MemoryEvent {
                    kind: "curate_consolidate",
                    memory_id: Some(&entry.id),
                    scope_id: Some(&entry.scope_id),
                    context,
                    quantity: 1,
                    metadata: Some(&metadata),
                },
            )
            .map_err(|e| {
                self.persist_error(format!(
                    "dream consolidate event failed for {}: {e}",
                    entry.id
                ))
            })?;
            consolidated_entries.push(entry);
        }
        if !plan.duplicate_quarantine_ids.is_empty() || !plan.quarantined_ids.is_empty() {
            crate::cortex_lifecycle::migrate_agent_sources(&tx).map_err(|e| {
                self.persist_error(format!("quarantine schema upgrade failed: {e}"))
            })?;
        }
        for (id, reason, event_kind, fail_prefix) in plan
            .duplicate_quarantine_ids
            .iter()
            .map(|id| {
                (
                    id,
                    "duplicate_consolidated",
                    "curate_quarantine_duplicate",
                    "dream duplicate quarantine",
                )
            })
            .chain(plan.quarantined_ids.iter().map(|id| {
                (
                    id,
                    "low_effectiveness",
                    "curate_quarantine",
                    "dream quarantine",
                )
            }))
        {
            let snapshot = tx
                .query_row(
                    "SELECT scope_id, artifact_family, producer, record_type
                       FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            MemoryRecordMetadata {
                                artifact_family: row.get(1)?,
                                producer: row.get(2)?,
                                record_type: row.get(3)?,
                            },
                        ))
                    },
                )
                .optional()
                .map_err(|e| {
                    self.persist_error(format!("{fail_prefix} lookup failed for {id}: {e}"))
                })?;
            let quarantined_at = crate::time::now_iso();
            tx.execute(
                "INSERT INTO memory_quarantine
                    (id, tier, content, keywords, score, created_at, updated_at, access_count,
                     embedding_q, scope_id, inject_count, content_hash, embed_model,
                     source_ids, authority, influence_class, lifecycle_state, effective_from_ms,
                     effective_until_ms, expires_at_ms, review_after_ms, superseded_by,
                     priority_class, confidence, confidence_basis, quarantined_at, reason,
                     sensitivity, derivation, artifact_family, producer, record_type)
                 SELECT id, tier, content, keywords, score, created_at, updated_at, access_count,
                        embedding_q, scope_id, inject_count, content_hash, embed_model,
                        source_ids, authority, influence_class, lifecycle_state, effective_from_ms,
                        effective_until_ms, expires_at_ms, review_after_ms, superseded_by,
                        priority_class, confidence, confidence_basis, ?2, ?3,
                        -- CTX-004: quarantining is a disposition change, not a
                        -- lineage change. Sensitivity is re-bound conservatively
                        -- to `restricted` (the row is now withheld from recall);
                        -- `derivation` carries the row's existing lineage
                        -- forward verbatim rather than being re-guessed.
                        ?4, derivation, artifact_family, producer, record_type
                   FROM memories WHERE id = ?1
                 ON CONFLICT(id) DO UPDATE SET
                    tier=excluded.tier, content=excluded.content, keywords=excluded.keywords,
                    score=excluded.score, created_at=excluded.created_at,
                    updated_at=excluded.updated_at, access_count=excluded.access_count,
                    embedding_q=excluded.embedding_q,
                    scope_id=excluded.scope_id, inject_count=excluded.inject_count,
                    content_hash=excluded.content_hash, embed_model=excluded.embed_model,
                    source_ids=excluded.source_ids, authority=excluded.authority,
                    influence_class=excluded.influence_class, lifecycle_state=excluded.lifecycle_state,
                    effective_from_ms=excluded.effective_from_ms, effective_until_ms=excluded.effective_until_ms,
                    expires_at_ms=excluded.expires_at_ms, review_after_ms=excluded.review_after_ms,
                    superseded_by=excluded.superseded_by, priority_class=excluded.priority_class,
                    confidence=excluded.confidence, confidence_basis=excluded.confidence_basis,
                    quarantined_at=excluded.quarantined_at,
                    reason=excluded.reason,
                    sensitivity=excluded.sensitivity, derivation=excluded.derivation,
                    artifact_family=excluded.artifact_family, producer=excluded.producer,
                    record_type=excluded.record_type",
                rusqlite::params![id, quarantined_at, reason, classify_sensitivity(true)],
            )
            .map_err(|e| {
                self.persist_error(format!("{fail_prefix} persist failed for {id}: {e}"))
            })?;
            purge_identified_vector(&tx, id).map_err(|e| self.persist_error(e))?;
            tx.execute("DELETE FROM memories WHERE id = ?1", rusqlite::params![id])
                .map_err(|e| {
                    self.persist_error(format!("{fail_prefix} removal failed for {id}: {e}"))
                })?;
            self.sync_fts5_projection_on(&tx, id)?;
            if let Some((scope_id, metadata)) = snapshot.as_ref() {
                log_memory_event(
                    &self.operation_attribution,
                    &tx,
                    MemoryEvent {
                        kind: event_kind,
                        memory_id: Some(id.as_str()),
                        scope_id: Some(scope_id),
                        context,
                        quantity: 1,
                        metadata: Some(metadata),
                    },
                )
                .map_err(|e| {
                    self.persist_error(format!("{fail_prefix} event failed for {id}: {e}"))
                })?;
            }
        }
        tx.commit()
            .map_err(|e| self.persist_error(format!("dream commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        {
            let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
            for id in &plan.duplicate_quarantine_ids {
                registry.remove(id);
            }
            for id in &plan.quarantined_ids {
                registry.remove(id);
            }
            for entry in consolidated_entries {
                registry.insert(entry);
            }
        }

        let status = DreamStatus {
            agent_id: "dream-memory".into(),
            status: "completed".into(),
            model: policy.model,
            shell_allowed: policy.shell_allowed,
            read_count: entries.len(),
            consolidated_count: plan.consolidated.len(),
            pruned_count: 0,
            quarantined_count: plan.quarantined_ids.len(),
            duplicate_quarantined_count: plan.duplicate_quarantine_ids.len(),
        };
        *self
            .dream_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = status.clone();
        Ok((status, refusals))
    }

    /// Latest DreamStatus for the agent roster surface.
    #[allow(dead_code)]
    pub fn dream_status(&self) -> DreamStatus {
        self.dream_status.lock().unwrap().clone()
    }

    pub fn quarantined_ids(&self) -> Vec<String> {
        let conn = self.db.lock();
        let mut ids = conn
            .prepare("SELECT id FROM memory_quarantine ORDER BY id")
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap_or_default();
        ids.sort();
        ids
    }

    pub fn restore_quarantined(&self, id: &str) -> Result<bool, String> {
        let lock = MtimeLock::acquire(self.db_path.clone());
        lock.verify()?;
        let recorded_metadata = self
            .db
            .lock()
            .query_row(
                "SELECT artifact_family, producer, record_type
                   FROM memory_quarantine WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| {
                self.persist_error(format!(
                    "quarantine restore metadata lookup failed: {error}"
                ))
            })?
            .and_then(|recorded| match recorded {
                (Some(artifact_family), Some(producer), Some(record_type)) => {
                    Some(MemoryRecordMetadata {
                        artifact_family,
                        producer,
                        record_type,
                    })
                }
                _ => None,
            });
        // A row quarantined without them has only the event log to go by.
        let logged_metadata = self
            .db
            .lock_events()
            .query_row(
                "SELECT artifact_family, producer FROM context_event_log
                  WHERE artifact_id=?1 ORDER BY seq DESC LIMIT 1",
                rusqlite::params![stable_artifact_id(id)],
                |row| {
                    Ok(MemoryRecordMetadata {
                        artifact_family: row.get(0)?,
                        producer: row.get(1)?,
                        record_type: "memory".to_string(),
                    })
                },
            )
            .optional()
            .map_err(|error| {
                self.persist_error(format!(
                    "quarantine restore metadata lookup failed: {error}"
                ))
            })?
            .unwrap_or_default();
        let restored_metadata = recorded_metadata.unwrap_or(logged_metadata);

        let quarantine_origin: Option<(String, String, String, String, String)> = self
            .db
            .lock()
            .query_row(
                "SELECT content, scope_id, tier, source_ids, reason
                   FROM memory_quarantine WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                    ))
                },
            )
            .optional()
            .map_err(|error| {
                self.persist_error(format!(
                    "quarantine restore lookup failed for {id}: {error}"
                ))
            })?;
        let Some((content, scope_id, tier_json, source_ids_json, reason)) = quarantine_origin
        else {
            return Ok(false);
        };
        if reason.starts_with("admission_conflict:") {
            let name = id
                .strip_prefix(&format!("{scope_id}/"))
                .unwrap_or(id)
                .to_string();
            let taken: Option<String> = self
                .db
                .lock()
                .query_row(
                    "SELECT content FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| {
                    self.persist_error(format!("quarantine restore lookup failed for {id}: {e}"))
                })?;
            if taken.is_some_and(|taken| taken != content) {
                return Err(format!(
                    "{id} was not restored: another text is stored under that id and would be \
                     replaced; both are unchanged"
                ));
            }
            let tier: MemoryTier = serde_json::from_str(&tier_json).map_err(|e| {
                self.persist_error(format!("quarantine restore tier invalid for {id}: {e}"))
            })?;
            let source_ids: Vec<String> = serde_json::from_str(&source_ids_json).map_err(|e| {
                self.persist_error(format!(
                    "quarantine restore source_ids invalid for {id}: {e}"
                ))
            })?;
            let context = MemoryEventContext::new("quarantine_restore");
            let now = crate::time::now_iso();
            let disposition = self.try_admit_idempotent_observed(
                PutRecord {
                    name: &name,
                    content: &content,
                    scope: &scope_id,
                    tier,
                },
                &now,
                &source_ids,
                &context,
                &MemoryLifecycleInputV1::default(),
                AdmitOptions {
                    supplied_metadata: Some(&restored_metadata),
                    reviewed: true,
                    ..AdmitOptions::default()
                },
            )?;
            if !matches!(
                disposition,
                AdmissionDispositionV1::ConflictQuarantined { .. }
            ) {
                self.db
                    .lock()
                    .execute(
                        "DELETE FROM memory_quarantine WHERE id = ?1",
                        rusqlite::params![id],
                    )
                    .map_err(|e| {
                        self.persist_error(format!("quarantine cleanup failed for {id}: {e}"))
                    })?;
            }
            self.db
                .lock()
                .execute("DELETE FROM deletions WHERE id = ?1", rusqlite::params![id])
                .map_err(|e| {
                    self.persist_error(format!("quarantine tombstone cleanup failed for {id}: {e}"))
                })?;
            return Ok(true);
        }

        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|e| {
            self.persist_error(format!("quarantine restore transaction failed: {e}"))
        })?;
        let restored = tx
            .execute(
                "INSERT INTO memories
                    (id, tier, content, keywords, score, created_at, updated_at, access_count,
                     embedding_q, scope_id, inject_count, content_hash, embed_model,
                     source_ids, authority, influence_class, lifecycle_state, effective_from_ms,
                     effective_until_ms, expires_at_ms, review_after_ms, superseded_by,
                     priority_class, confidence, confidence_basis, sensitivity, derivation)
                 SELECT id, tier, content, keywords, score, created_at, updated_at, access_count,
                        embedding_q, scope_id, inject_count, content_hash, embed_model,
                        source_ids, authority, influence_class, lifecycle_state, effective_from_ms,
                        effective_until_ms, expires_at_ms, review_after_ms, superseded_by,
                        priority_class, confidence, confidence_basis,
                        -- CTX-004: leaving quarantine lifts the disposition-based
                        -- restriction, so sensitivity re-binds through the same
                        -- classifier (?2). Derivation is rewritten below to record
                        -- the promotion, keeping the row's prior lineage inside it.
                        ?2, derivation
                   FROM memory_quarantine WHERE id = ?1
                 ON CONFLICT(id) DO NOTHING",
                rusqlite::params![id, classify_sensitivity(false)],
            )
            .map_err(|e| self.persist_error(format!("quarantine restore failed for {id}: {e}")))?;
        if restored == 0 {
            return Ok(false);
        }
        let prior_derivation: String = tx
            .query_row(
                "SELECT derivation FROM memories WHERE id=?1",
                rusqlite::params![id],
                |row| row.get(0),
            )
            .map_err(|e| {
                self.persist_error(format!(
                    "quarantine restore derivation read failed for {id}: {e}"
                ))
            })?;
        let promoted_derivation = serde_json::json!({
            "kind": "promoted_from_quarantine",
            "prior": serde_json::from_str::<serde_json::Value>(&prior_derivation)
                .unwrap_or(serde_json::Value::String(prior_derivation.clone())),
        })
        .to_string();
        tx.execute(
            "UPDATE memories SET artifact_family=?2, producer=?3, record_type=?4, derivation=?5 WHERE id=?1",
            rusqlite::params![
                id,
                restored_metadata.artifact_family,
                restored_metadata.producer,
                restored_metadata.record_type,
                promoted_derivation,
            ],
        )
        .map_err(|error| {
            self.persist_error(format!(
                "quarantine restore metadata failed for {id}: {error}"
            ))
        })?;
        rightkit_memory_store::memdb::stamp_named_scopes_on(&tx).map_err(|error| {
            self.persist_error(format!("quarantine restore scope failed for {id}: {error}"))
        })?;
        tx.execute(
            "DELETE FROM memory_quarantine WHERE id = ?1",
            rusqlite::params![id],
        )
        .map_err(|e| self.persist_error(format!("quarantine cleanup failed for {id}: {e}")))?;
        tx.execute("DELETE FROM deletions WHERE id = ?1", rusqlite::params![id])
            .map_err(|e| {
                self.persist_error(format!("quarantine tombstone cleanup failed for {id}: {e}"))
            })?;
        self.sync_fts5_projection_on(&tx, id)?;
        let context = MemoryEventContext::new("quarantine_restore");
        let scope_id = tx
            .query_row(
                "SELECT scope_id FROM memories WHERE id = ?1",
                rusqlite::params![id],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| {
                self.persist_error(format!("restored scope lookup failed for {id}: {e}"))
            })?;
        log_memory_event(
            &self.operation_attribution,
            &tx,
            MemoryEvent {
                kind: "quarantine_restore",
                memory_id: Some(id),
                scope_id: Some(&scope_id),
                context: &context,
                quantity: 1,
                metadata: Some(&restored_metadata),
            },
        )
        .map_err(|e| {
            self.persist_error(format!("quarantine restore event failed for {id}: {e}"))
        })?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("quarantine restore commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;

        let restored_entry = {
            let conn = self.db.lock();
            let row = conn
                .query_row(
                    "SELECT id, tier, content, keywords, score, created_at, access_count,
                            embedding_q, scope_id
                       FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, f64>(4)?,
                            row.get::<_, String>(5)?,
                            row.get::<_, i64>(6)?,
                            row.get::<_, Option<Vec<u8>>>(7)?,
                            row.get::<_, String>(8)?,
                        ))
                    },
                )
                .optional()
                .map_err(|e| format!("restored memory {id} reload failed: {e}"))?
                .ok_or_else(|| format!("restored memory {id} disappeared after commit"))?;
            let (
                id,
                tier,
                content,
                keywords,
                score,
                created_at,
                access_count,
                embedding_q,
                scope_id,
            ) = row;
            if access_count < 0 {
                return Err(format!("restored memory {id} has negative access_count"));
            }
            let embedding = match embedding_q {
                Some(blob) => Some(quantized_blob_to_embedding(&blob).ok_or_else(|| {
                    format!("restored memory {id} has invalid quantized embedding")
                })?),
                None => None,
            };
            MemoryEntry {
                id: id.clone(),
                tier: serde_json::from_str(&tier)
                    .map_err(|e| format!("restored memory {id} has invalid tier: {e}"))?,
                content,
                keywords: serde_json::from_str(&keywords)
                    .map_err(|e| format!("restored memory {id} has invalid keywords: {e}"))?,
                score,
                created_at,
                access_count: access_count as u32,
                embedding,
                scope_id,
            }
        };
        self.registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(restored_entry);
        self.clear_last_persist_error();
        Ok(true)
    }

    /// Record the experience of a finished run.
    pub fn record_run(&self, goal: &str, succeeded: bool, summary: &str) {
        let outcome = if succeeded {
            "succeeded"
        } else {
            "did not complete"
        };
        let content = format!("Goal \"{goal}\" {outcome}. {summary}");
        let entry = MemoryEntry {
            id: format!(
                "mem-{}-{}",
                crate::time::now_millis(),
                MEM_SEQ.fetch_add(1, Ordering::Relaxed)
            ),
            tier: MemoryTier::Episodic,
            embedding: Some(self.embedder.embed(&content)),
            content,
            keywords: keywords_of(goal),
            // Successful runs are more worth remembering than failed ones.
            score: if succeeded { 1.0 } else { 0.3 },
            created_at: crate::time::now_iso(),
            access_count: 0,
            // P2 will thread the active project; default 'global' until then.
            scope_id: rightkit_memory_core::default_scope(),
        };
        if self.persist_entry(&entry).is_ok() {
            self.registry
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(entry);
        }

        let injected = std::mem::take(&mut *self.pending_injections.lock().unwrap());
        if !injected.is_empty() {
            if let Err(error) = self.record_outcomes(&injected, succeeded) {
                stderr_line!("[memory] task outcome event failed: {error}");
            }
            let mut history = self.effectiveness_history.lock().unwrap();
            for entry_id in injected {
                history.push(MemoryUsageRecord::legacy(entry_id, true, succeeded));
            }
            evict_effectiveness_history(&mut history, EFFECTIVENESS_HISTORY_CAP);
        }

        if let Some((features, tier)) = self.last_route.lock().unwrap().take() {
            let cost = match tier {
                RetrievalTier::Low => 1.0,
                RetrievalTier::Mid => 2.0,
                RetrievalTier::High => 5.0,
            };
            self.routing_policy
                .lock()
                .unwrap()
                .reward(&features, tier, succeeded, cost);
        }
    }

    fn record_outcomes(&self, ids: &[String], succeeded: bool) -> Result<(), String> {
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("outcome transaction failed: {e}")))?;
        let context = MemoryEventContext::default();
        for id in ids {
            let scope_id = tx
                .query_row(
                    "SELECT scope_id FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| self.persist_error(format!("outcome scope load failed: {e}")))?;
            if let Some(scope_id) = scope_id.as_deref() {
                log_memory_event(
                    &self.operation_attribution,
                    &tx,
                    MemoryEvent {
                        kind: if succeeded {
                            "outcome_success"
                        } else {
                            "outcome_failure"
                        },
                        memory_id: Some(id),
                        scope_id: Some(scope_id),
                        context: &context,
                        quantity: 1,
                        metadata: None,
                    },
                )
                .map_err(|e| self.persist_error(format!("outcome event failed: {e}")))?;
            }
        }
        tx.commit()
            .map_err(|e| self.persist_error(format!("outcome commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.clear_last_persist_error();
        Ok(())
    }

    pub fn record_feedback(&self, rec: &FeedbackRecord) -> Result<(), String> {
        self.record_feedback_observed(rec, &MemoryEventContext::default())
    }

    fn resolve_cited_verdict(
        &self,
        rec: &FeedbackRecord,
        canonical_trace: &str,
        legacy_artifact_id: &str,
        memory_artifact_id: &str,
        provider_artifact_id: &str,
    ) -> Result<bool, String> {
        let verdict_ref = match rec.verdict_ref.as_deref().map(str::trim) {
            Some(r) if !r.is_empty() => r,
            _ => return Ok(false),
        };
        let resolves = self
            .db
            .lock_events()
            .query_row(
                "SELECT 1 FROM context_event_log
                   WHERE event_id = ?1 AND phase = 'verdict.recorded' AND status = 'success'
                     AND trace_id = ?2
                     AND (artifact_id IN (?3, ?4, ?5) OR artifact_sha256 = ?6)
                  LIMIT 1",
                rusqlite::params![
                    verdict_ref,
                    canonical_trace,
                    legacy_artifact_id,
                    memory_artifact_id,
                    provider_artifact_id,
                    rec.content_sha256,
                ],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| self.persist_error(format!("verdict resolution lookup failed: {e}")))?
            .is_some();
        if !resolves {
            return Ok(false);
        }
        let already_consumed_elsewhere = self
            .db
            .lock()
            .query_row(
                "SELECT 1 FROM context_feedback
                   WHERE verdict_ref = ?1 AND verified = 1 AND candidate_id != ?2
                  LIMIT 1",
                rusqlite::params![verdict_ref, rec.candidate_id],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| self.persist_error(format!("verdict reuse lookup failed: {e}")))?
            .is_some();
        Ok(!already_consumed_elsewhere)
    }

    fn record_feedback_observed(
        &self,
        rec: &FeedbackRecord,
        context: &MemoryEventContext,
    ) -> Result<(), String> {
        rec.validate()?;
        let canonical_trace = opaque_correlation_token(&rec.trace_id, "trace");
        let legacy_artifact_id = stable_artifact_id(&rec.candidate_id);
        let full_digest = content_hash(&rec.candidate_id);
        let memory_artifact_id = format!("memory.{full_digest}");
        let provider_artifact_id = format!("artifact.{full_digest}");
        if rec.source == FeedbackSource::CitedVerdict
            && !self.resolve_cited_verdict(
                rec,
                &canonical_trace,
                &legacy_artifact_id,
                &memory_artifact_id,
                &provider_artifact_id,
            )?
        {
            return Err(format!(
                "feedback: cited-verdict row for candidate {:?} has an unresolvable verdict_ref {:?}; refusing to persist (MEM-024 fail-closed)",
                rec.candidate_id, rec.verdict_ref
            ));
        }
        let feedback_target = self
            .db
            .lock_events()
            .query_row(
                "SELECT event_id, artifact_id, artifact_family, producer
                   FROM context_event_log
                  WHERE trace_id=?1 AND artifact_id IN (?2, ?3, ?4)
                    AND phase IN ('block.delivered','candidate.admitted','candidate.retrieved')
                  ORDER BY CASE phase
                    WHEN 'block.delivered' THEN 0
                    WHEN 'candidate.admitted' THEN 1
                    ELSE 2 END, seq DESC LIMIT 1",
                rusqlite::params![
                    canonical_trace,
                    legacy_artifact_id,
                    memory_artifact_id,
                    provider_artifact_id
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| self.persist_error(format!("feedback link lookup failed: {error}")))?;
        let artifact_id = feedback_target
            .as_ref()
            .map(|target| target.1.clone())
            .unwrap_or(legacy_artifact_id);
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|error| self.persist_error(format!("feedback transaction failed: {error}")))?;
        let ts = crate::time::now_iso();
        tx.execute(
            "INSERT INTO context_feedback
                 (trace_id, candidate_id, content_sha256, outcome, verified, verdict_ref, scope_id, ts)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(trace_id, candidate_id) DO UPDATE SET
                 content_sha256=excluded.content_sha256, outcome=excluded.outcome,
                 verified=excluded.verified, verdict_ref=excluded.verdict_ref,
                 scope_id=excluded.scope_id, ts=excluded.ts",
            rusqlite::params![
                canonical_trace,
                rec.candidate_id,
                rec.content_sha256,
                outcome_str(rec.outcome),
                rec.verified() as i64,
                rec.verdict_ref,
                rec.scope_id,
                ts,
            ],
        )
        .map_err(|e| self.persist_error(format!("feedback upsert failed: {e}")))?;
        let metadata = if let Some(target) = feedback_target.as_ref() {
            MemoryRecordMetadata {
                artifact_family: target.2.clone(),
                producer: target.3.clone(),
                record_type: "memory".to_string(),
            }
        } else {
            metadata_for_on(&tx, &rec.candidate_id).map_err(|error| {
                self.persist_error(format!("feedback metadata load failed: {error}"))
            })?
        };
        let event_id = format!("feedback.{}", rightkit_logs::identity::random_uuid());
        let event = ContextEvent {
            schema_version: 1,
            event_id: event_id.clone(),
            ts,
            installation_id: self.operation_attribution.installation_id.clone(),
            service_instance_id: self.operation_attribution.service_instance_id.clone(),
            workspace_id: self.operation_attribution.workspace_id.clone(),
            client: registry_token(&context.surface, "unknown"),
            client_version: None,
            producer: registry_token(&metadata.producer, "manual"),
            producer_version: None,
            session_id: normalized_session(context),
            turn_id: None,
            trace_id: canonical_trace.clone(),
            span_id: opaque_correlation_token(&event_id, "span"),
            parent_span_id: None,
            artifact_family: registry_token(&metadata.artifact_family, "memory"),
            provider: "cortex".to_string(),
            provider_version: Some(crate::paths::HOST_BUILD.to_string()),
            release_generation: Some(crate::release_identity::release_generation()),
            phase: "feedback.recorded".to_string(),
            operation: "evaluate".to_string(),
            status: "success".to_string(),
            reason_code: Some(outcome_str(rec.outcome).to_string()),
            scope_id: Some(opaque_token(&rec.scope_id, "scope")),
            artifact_id: Some(artifact_id.clone()),
            artifact_sha256: (rec.content_sha256.len() == 64
                && rec
                    .content_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit()))
            .then(|| rec.content_sha256.to_ascii_lowercase()),
            traffic_class: "production".to_string(),
            policy_version: None,
            policy_activation_sha256: None,
            cohort: None,
            task_class: None,
            source_generation: None,
            duration_ms: None,
            quantity: Some(1),
            token_count: None,
            char_count: None,
            meta: None,
            measurements: vec![ContextEventMeasurement {
                name: "verified".to_string(),
                value: MeasurementValue::Boolean(rec.verified()),
                unit: "boolean".to_string(),
            }],
            links: feedback_target
                .as_ref()
                .map(|target| ContextEventLink {
                    relation: "feedback_for".to_string(),
                    target_event_id: target.0.clone(),
                })
                .into_iter()
                .collect(),
        };
        let mut events = vec![event];
        if rec.verified() {
            let value_event_id = format!("value.{}", rightkit_logs::identity::random_uuid());
            let (phase, status, reason_code) = match rec.outcome {
                Outcome::Used => ("candidate.used", "success", None),
                Outcome::Ignored => ("candidate.ignored", "success", None),
                Outcome::Contradicted => (
                    "candidate.contradicted",
                    "contradicted",
                    Some("verified_contradiction".to_string()),
                ),
            };
            events.push(ContextEvent {
                schema_version: 1,
                event_id: value_event_id.clone(),
                ts: crate::time::now_iso(),
                installation_id: self.operation_attribution.installation_id.clone(),
                service_instance_id: self.operation_attribution.service_instance_id.clone(),
                workspace_id: self.operation_attribution.workspace_id.clone(),
                client: registry_token(&context.surface, "unknown"),
                client_version: None,
                producer: registry_token(&metadata.producer, "manual"),
                producer_version: None,
                session_id: normalized_session(context),
                turn_id: None,
                trace_id: canonical_trace.clone(),
                span_id: opaque_correlation_token(&value_event_id, "span"),
                parent_span_id: Some(opaque_correlation_token(&event_id, "span")),
                artifact_family: registry_token(&metadata.artifact_family, "memory"),
                provider: "cortex".to_string(),
                provider_version: Some(crate::paths::HOST_BUILD.to_string()),
                release_generation: Some(crate::release_identity::release_generation()),
                phase: phase.to_string(),
                operation: "evaluate".to_string(),
                status: status.to_string(),
                reason_code,
                scope_id: Some(opaque_token(&rec.scope_id, "scope")),
                artifact_id: Some(artifact_id.clone()),
                artifact_sha256: (rec.content_sha256.len() == 64
                    && rec
                        .content_sha256
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit()))
                .then(|| rec.content_sha256.to_ascii_lowercase()),
                traffic_class: "production".to_string(),
                policy_version: None,
                policy_activation_sha256: None,
                cohort: None,
                task_class: None,
                source_generation: None,
                duration_ms: None,
                quantity: Some(1),
                token_count: None,
                char_count: None,
                meta: None,
                measurements: Vec::new(),
                links: feedback_target
                    .as_ref()
                    .map(|target| ContextEventLink {
                        relation: "outcome_for".to_string(),
                        target_event_id: target.0.clone(),
                    })
                    .into_iter()
                    .collect(),
            });
        }
        append_context_events_on(&tx, &ContextEventBatch { events })
            .map_err(|error| self.persist_error(format!("feedback telemetry failed: {error}")))?;
        tx.commit()
            .map_err(|error| self.persist_error(format!("feedback commit failed: {error}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.clear_last_persist_error();
        Ok(())
    }

    /// BM07: admit a durable `supports`/`contradicts`/`derived_from` edge
    /// between two already-persisted memories, in one transaction opened and
    /// committed here.
    ///
    /// This finishes the CTX-017 residual: `supersedes` already had a
    /// same-transaction durable path (`apply_lifecycle_input_on` below, which
    /// records the `supersedes` edge alongside the supersession it
    /// describes); `supports`/`contradicts`/`derived_from` were structurally
    /// admissible in `rightkit_memory_store::memdb` — the schema, admission gate and
    /// traversal filter all already existed — but no production caller ever
    /// durably ingested one, so they were convergence-ready but not durably
    /// traversable. `relation` must be one of those three (use
    /// `apply_lifecycle_input_on`'s `supersedes` path to retire a fact — this
    /// method never changes `memories.lifecycle_state`). Both endpoints must
    /// already exist in the same scope, so an edge to a target this write
    /// cannot see is refused rather than silently dropped, and self-reference
    /// is refused so an edge can never assert a relation to itself.
    pub fn record_evidence_relation(
        &self,
        source_id: &str,
        target_id: &str,
        relation: &str,
        provenance_producer: &str,
    ) -> Result<(), String> {
        if !matches!(relation, "supports" | "contradicts" | "derived_from") {
            return Err(format!(
                "record_evidence_relation only admits supports/contradicts/derived_from, not {relation}"
            ));
        }
        if source_id == target_id {
            return Err(format!("{relation} cannot reference self"));
        }
        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|error| {
            self.persist_error(format!("evidence relation transaction failed: {error}"))
        })?;
        let source_scope: Option<String> = tx
            .query_row(
                "SELECT scope_id FROM memories WHERE id=?1",
                rusqlite::params![source_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some(source_scope) = source_scope else {
            return Err(format!("{relation} source is missing"));
        };
        let target_scope: Option<String> = tx
            .query_row(
                "SELECT scope_id FROM memories WHERE id=?1",
                rusqlite::params![target_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some(target_scope) = target_scope else {
            return Err(format!("{relation} target is missing"));
        };
        if source_scope != target_scope {
            return Err(format!("{relation} must remain in one scope"));
        }
        let provenance_ref = format!(
            "evidence-relation-{}",
            &content_hash(&format!("{source_id}:{relation}:{target_id}"))[..32]
        );
        rightkit_memory_store::memdb::MemDb::record_canonical_relation_on(
            &tx,
            &rightkit_memory_store::memdb::CanonicalRelationEdge {
                source_id: source_id.to_string(),
                target_id: target_id.to_string(),
                relation: relation.to_string(),
                provenance_producer: provenance_producer.to_string(),
                provenance_ref,
                created_at: crate::time::now_iso(),
            },
        )
        .map_err(|rejection| format!("{relation} relation rejected: {}", rejection.code()))?;
        tx.commit().map_err(|error| {
            self.persist_error(format!("evidence relation commit failed: {error}"))
        })?;
        drop(conn);
        self.clear_last_persist_error();
        Ok(())
    }

    /// Insights were once named after their detector family. Such a row that
    /// holds the issue now written under its own id is superseded by it.
    fn supersede_family_named_insight_on(
        &self,
        tx: &rusqlite::Transaction<'_>,
        replacement: &MemoryEntry,
        item: &MemoryBatchItem,
        context: &MemoryEventContext,
    ) -> Result<(), String> {
        let family = serde_json::from_str::<serde_json::Value>(&item.content)
            .ok()
            .and_then(|issue| issue["payload"]["family"].as_str().map(str::to_owned));
        let Some(family) = family else {
            return Ok(());
        };
        let old_id = format!("{}/{family}", replacement.scope_id);
        let old: Option<String> = tx
            .query_row(
                "SELECT content FROM memories WHERE id=?1 AND id<>?2
                    AND artifact_family='adapt' AND record_type='insight_issue'
                    AND lifecycle_state='active' AND superseded_by IS NULL",
                rusqlite::params![old_id, replacement.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let same_issue = old
            .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
            .is_some_and(|issue| issue["issue_id"].as_str() == Some(item.item_id.as_str()));
        if !same_issue {
            return Ok(());
        }
        self.apply_lifecycle_input_on(
            tx,
            replacement,
            &MemoryLifecycleInputV1 {
                supersedes: Some(old_id),
                ..item.lifecycle.clone()
            },
            context,
        )
    }

    fn apply_lifecycle_input_on(
        &self,
        tx: &rusqlite::Transaction<'_>,
        replacement: &MemoryEntry,
        lifecycle: &MemoryLifecycleInputV1,
        context: &MemoryEventContext,
    ) -> Result<(), String> {
        let Some(subject_id) = lifecycle.supersedes.as_deref() else {
            return Ok(());
        };
        if subject_id == replacement.id {
            return Err("lifecycle supersedes cannot reference self".into());
        }
        let subject: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT scope_id, lifecycle_state, superseded_by FROM memories WHERE id=?1",
                rusqlite::params![subject_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        let Some((scope, state, successor)) = subject else {
            return Err("lifecycle supersedes target is missing".into());
        };
        if scope != replacement.scope_id {
            return Err("lifecycle supersedes must remain in one scope".into());
        }
        let effective_at = lifecycle
            .effective_from_ms
            .unwrap_or_else(|| crate::time::now_millis() as i64);
        let event_id = format!(
            "lifecycle-put-{}",
            &content_hash(&format!("{subject_id}:{}:{effective_at}", replacement.id))[..32]
        );
        let event = MemoryLifecycleEventV1::superseded(
            event_id.clone(),
            subject_id,
            &replacement.id,
            &replacement.scope_id,
            effective_at,
            &context.surface,
            "A1",
            "lifecycle_input",
            "lifecycle_input",
        );
        let meta = serde_json::to_string(&event).map_err(|error| error.to_string())?;
        if state == "superseded" && successor.as_deref() == Some(replacement.id.as_str()) {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT meta FROM memory_event_log WHERE event_uid=?1",
                    rusqlite::params![event_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| error.to_string())?;
            return if existing.as_deref() == Some(meta.as_str()) {
                Ok(())
            } else {
                Err("lifecycle supersession conflicts with existing event".into())
            };
        }
        if state != "active" || successor.is_some() {
            return Err("lifecycle supersedes subject is not active".into());
        }
        let mut cursor = replacement.id.clone();
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(cursor.clone()) || cursor == subject_id {
                return Err("lifecycle supersedes cycle".into());
            }
            let next: Option<Option<String>> = tx
                .query_row(
                    "SELECT superseded_by FROM memories WHERE id=?1",
                    rusqlite::params![cursor],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| error.to_string())?;
            match next {
                Some(Some(next)) => cursor = next,
                Some(None) => break,
                None => return Err("lifecycle replacement is missing".into()),
            }
        }
        let updated = tx.execute(
            "UPDATE memories SET lifecycle_state='superseded', superseded_by=?1, effective_until_ms=?2 WHERE id=?3 AND lifecycle_state='active' AND superseded_by IS NULL",
            rusqlite::params![replacement.id, effective_at, subject_id],
        ).map_err(|error| error.to_string())?;
        if updated != 1 {
            return Err("lifecycle supersedes subject is not active".into());
        }
        rightkit_memory_store::memdb::MemDb::record_canonical_relation_on(
            tx,
            &rightkit_memory_store::memdb::CanonicalRelationEdge {
                source_id: replacement.id.clone(),
                target_id: subject_id.to_string(),
                relation: "supersedes".into(),
                provenance_producer: "cortex.lifecycle".into(),
                provenance_ref: event_id.clone(),
                created_at: crate::time::now_iso(),
            },
        )
        .map_err(|rejection| {
            format!(
                "lifecycle supersedes relation rejected: {}",
                rejection.code()
            )
        })?;
        tx.execute(
            "INSERT INTO memory_event_log (ts, event_kind, memory_id, surface, scope_id, quantity, meta, event_uid, installation_id, client, artifact_id, identity_status) VALUES (?1, 'superseded', ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, 'observed')",
            rusqlite::params![crate::time::now_iso(), subject_id, context.surface, replacement.scope_id, meta, event_id, self.operation_attribution.installation_id, context.surface, stable_artifact_id(subject_id)],
        ).map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn close_unresolved_deliveries(
        &self,
        observed_since: &str,
        observed_through: &str,
        max_deliveries: usize,
    ) -> Result<usize, String> {
        let valid_cutoff = |value: &str| {
            value.len() >= 20
                && value.len() <= 40
                && value.ends_with('Z')
                && value.contains('T')
                && value.bytes().all(|byte| {
                    byte.is_ascii_digit() || matches!(byte, b'-' | b':' | b'.' | b'T' | b'Z')
                })
        };
        if !valid_cutoff(observed_since) || !valid_cutoff(observed_through) {
            return Err("closure requires RFC3339 UTC observation bounds".to_string());
        }
        if observed_since >= observed_through {
            return Err("closure observation bounds must be increasing".to_string());
        }
        if !(1..=10_000).contains(&max_deliveries) {
            return Err("closure max_deliveries must be within 1..=10000".to_string());
        }

        let mut conn = self.db.lock_events();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("unknown closure transaction failed: {e}")))?;
        let mut statement = tx
            .prepare(
                "SELECT d.event_id,d.installation_id,d.service_instance_id,d.workspace_id,
                        d.client,d.client_version,d.producer,d.producer_version,d.session_id,
                        d.turn_id,d.trace_id,d.span_id,d.artifact_family,d.provider,d.provider_version,
                        d.release_generation,d.scope_id,d.artifact_id,d.artifact_sha256,
                        d.traffic_class,d.policy_version,d.policy_activation_sha256,d.cohort,d.task_class,
                        d.source_generation
                   FROM context_event_log d
                  WHERE d.phase='block.delivered' AND d.status='success'
                    AND d.traffic_class='production'
                    AND d.ts>=?1 AND d.ts<=?2
                    AND NOT EXISTS (
                        SELECT 1 FROM context_event_link link
                         WHERE link.target_event_id=d.event_id
                           AND link.relation='outcome_for'
                    )
                  ORDER BY d.seq ASC LIMIT ?",
            )
            .map_err(|e| self.persist_error(format!("unknown closure query prepare failed: {e}")))?;
        let deliveries = statement
            .query_map(
                rusqlite::params![
                    observed_since,
                    observed_through,
                    (max_deliveries + 1) as i64
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, Option<String>>(9)?,
                        row.get::<_, String>(10)?,
                        row.get::<_, String>(11)?,
                        row.get::<_, String>(12)?,
                        row.get::<_, String>(13)?,
                        row.get::<_, Option<String>>(14)?,
                        row.get::<_, Option<String>>(15)?,
                        row.get::<_, Option<String>>(16)?,
                        row.get::<_, Option<String>>(17)?,
                        row.get::<_, Option<String>>(18)?,
                        row.get::<_, String>(19)?,
                        row.get::<_, Option<String>>(20)?,
                        row.get::<_, Option<String>>(21)?,
                        row.get::<_, Option<String>>(22)?,
                        row.get::<_, Option<String>>(23)?,
                        row.get::<_, Option<i64>>(24)?,
                    ))
                },
            )
            .map_err(|e| self.persist_error(format!("unknown closure query failed: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| self.persist_error(format!("unknown closure row read failed: {e}")))?;
        drop(statement);
        if deliveries.len() > max_deliveries {
            return Err(format!(
                "closure delivery cap {max_deliveries} reached; rerun with a larger explicit bound"
            ));
        }
        let mut events = Vec::with_capacity(deliveries.len());
        for (
            delivery_id,
            installation_id,
            service_instance_id,
            workspace_id,
            client,
            client_version,
            producer,
            producer_version,
            session_id,
            turn_id,
            trace_id,
            delivery_span_id,
            artifact_family,
            provider,
            provider_version,
            release_generation,
            scope_id,
            artifact_id,
            artifact_sha256,
            traffic_class,
            policy_version,
            policy_activation_sha256,
            cohort,
            task_class,
            source_generation,
        ) in deliveries
        {
            let event_id = format!("value.{}", rightkit_logs::identity::random_uuid());
            events.push(ContextEvent {
                schema_version: 1,
                event_id: event_id.clone(),
                ts: crate::time::now_iso(),
                installation_id,
                service_instance_id,
                workspace_id,
                client,
                client_version,
                producer,
                producer_version,
                session_id,
                turn_id,
                trace_id,
                span_id: opaque_correlation_token(&event_id, "span"),
                parent_span_id: Some(delivery_span_id),
                artifact_family,
                provider,
                provider_version,
                release_generation,
                phase: "candidate.unknown".to_string(),
                operation: "evaluate".to_string(),
                status: "unknown".to_string(),
                reason_code: Some("observation_window_elapsed".to_string()),
                scope_id,
                artifact_id,
                artifact_sha256,
                traffic_class,
                policy_version,
                policy_activation_sha256,
                cohort,
                task_class,
                source_generation,
                duration_ms: None,
                quantity: Some(1),
                token_count: None,
                char_count: None,
                meta: None,
                measurements: Vec::new(),
                links: vec![ContextEventLink {
                    relation: "outcome_for".to_string(),
                    target_event_id: delivery_id,
                }],
            });
        }
        if events.is_empty() {
            tx.commit().map_err(|e| {
                self.persist_error(format!("unknown closure empty commit failed: {e}"))
            })?;
            self.clear_last_persist_error();
            return Ok(0);
        }
        append_context_events_on(
            &tx,
            &ContextEventBatch {
                events: events.clone(),
            },
        )
        .map_err(|error| {
            self.persist_error(format!("unknown closure telemetry failed: {error}"))
        })?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("unknown closure commit failed: {e}")))?;
        self.clear_last_persist_error();
        Ok(events.len())
    }

    /// Map a `(candidate_id, outcome, verified)` DB triple into a gate record. Unverified rows
    /// carry `verified: false`, so the gate skips them from ranking automatically.
    fn feedback_row_to_record(
        candidate_id: String,
        outcome: &str,
        verified: bool,
    ) -> Option<MemoryUsageRecord> {
        let outcome = parse_outcome(outcome).ok()?;
        Some(MemoryUsageRecord {
            entry_id: candidate_id,
            injected: true,
            task_succeeded: matches!(outcome, Outcome::Used),
            outcome: Some(outcome),
            verified,
        })
    }

    /// Load ALL persisted per-candidate feedback (metrics/tests). For the recall hot path use the
    /// bounded [`Self::feedback_rows_for`] instead — a full-table scan every recall does not scale.
    pub fn feedback_rows_from_db(&self) -> Vec<MemoryUsageRecord> {
        let conn = self.db.lock();
        let mut stmt =
            match conn.prepare("SELECT candidate_id, outcome, verified FROM context_feedback") {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
            ))
        });
        rows.into_iter()
            .flatten()
            .flatten()
            .filter_map(|(id, outcome, verified)| {
                Self::feedback_row_to_record(id, &outcome, verified)
            })
            .collect()
    }

    pub fn ingest_skills(&self, workspace: &Path) -> (usize, usize, usize) {
        let skills_dir = workspace.join("tools").join("skills");
        let args = [
            OsStr::new("-C"),
            workspace.as_os_str(),
            OsStr::new("ls-files"),
            OsStr::new("--"),
            OsStr::new("tools/skills/"),
        ];
        let options = rightkit_child_process::RunOptions::new(std::time::Duration::from_secs(30))
            .stdout_cap(16 * 1024 * 1024)
            .stderr_cap(16 * 1024 * 1024);
        let Ok(out) = rightkit_child_process::run("git", args, &options) else {
            return (0, 0, 0);
        };
        if out.timed_out {
            return (0, 0, 0);
        }
        let listing = String::from_utf8_lossy(&out.stdout.bytes);
        let mut ingested = 0usize;
        let mut skipped = 0usize;
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let conn = self.db.lock();
        for rel in listing.lines() {
            let rel = rel.trim().replace('\\', "/");
            let Some(rest) = rel.strip_prefix("tools/skills/") else {
                continue;
            };
            let mut parts = rest.splitn(2, '/');
            let (Some(name), Some("SKILL.md")) = (parts.next(), parts.next()) else {
                continue;
            };
            let Ok(body) = std::fs::read_to_string(skills_dir.join(name).join("SKILL.md")) else {
                skipped += 1;
                continue;
            };
            let sha = content_hash(&body);
            let desc = skill_frontmatter_description(&body);
            let ok = conn
                .execute(
                    "INSERT INTO skills (name, description, body, body_sha256, resources, updated_at)
                     VALUES (?1, ?2, ?3, ?4, '[]', ?5)
                     ON CONFLICT(name) DO UPDATE SET description=excluded.description,
                         body=excluded.body, body_sha256=excluded.body_sha256,
                         updated_at=excluded.updated_at",
                    rusqlite::params![name, desc, body, sha, crate::time::now_iso()],
                )
                .is_ok();
            if ok {
                ingested += 1;
                seen.insert(name.to_string());
            } else {
                skipped += 1
            }
        }
        let mut pruned = 0usize;
        if ingested > 0 {
            let existing: Vec<String> = conn
                .prepare("SELECT name FROM skills")
                .and_then(|mut stmt| {
                    stmt.query_map([], |row| row.get::<_, String>(0))
                        .map(|rows| rows.filter_map(Result::ok).collect())
                })
                .unwrap_or_default();
            for name in existing {
                if !seen.contains(&name)
                    && conn
                        .execute("DELETE FROM skills WHERE name=?1", rusqlite::params![name])
                        .is_ok()
                {
                    pruned += 1;
                }
            }
        }
        (ingested, skipped, pruned)
    }

    pub fn ingest_skill_library(&self, library_root: &Path) -> Result<SkillLibraryIngest, String> {
        let entries = read_skill_library(library_root)?;
        let mut report = SkillLibraryIngest {
            library_version: entries.version.clone(),
            manifest_sha256: entries.manifest_sha256.clone(),
            ..SkillLibraryIngest::default()
        };
        let mut seen: HashSet<String> = HashSet::new();
        let conn = self.db.lock();
        for entry in &entries.skills {
            let Some(body) = entry.verified_body(library_root) else {
                report.refused.push(entry.id.clone());
                seen.insert(entry.id.clone());
                continue;
            };
            let resources = serde_json::json!([{
                "kind": "skill-library",
                "id": entry.id,
                "version": entry.version,
                "digest": entry.digest,
                "path": entry.path,
                "libraryVersion": entries.version,
            }])
            .to_string();
            let stored = conn
                .execute(
                    "INSERT INTO skills (name, description, body, body_sha256, resources, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(name) DO UPDATE SET description=excluded.description,
                         body=excluded.body, body_sha256=excluded.body_sha256,
                         resources=excluded.resources, updated_at=excluded.updated_at",
                    rusqlite::params![
                        entry.id,
                        entry.description,
                        body,
                        content_hash(&body),
                        resources,
                        crate::time::now_iso()
                    ],
                )
                .is_ok();
            if stored {
                report.ingested += 1;
                seen.insert(entry.id.clone());
            } else {
                report.refused.push(entry.id.clone());
            }
        }
        if report.ingested > 0 {
            let existing: Vec<String> = conn
                .prepare("SELECT name FROM skills")
                .and_then(|mut stmt| {
                    stmt.query_map([], |row| row.get::<_, String>(0))
                        .map(|rows| rows.filter_map(Result::ok).collect())
                })
                .unwrap_or_default();
            for name in existing {
                if !seen.contains(&name)
                    && conn
                        .execute("DELETE FROM skills WHERE name=?1", rusqlite::params![name])
                        .is_ok()
                {
                    report.pruned += 1;
                }
            }
        }
        Ok(report)
    }

    pub fn skill_from_db(&self, name: &str) -> Option<(String, String)> {
        self.db
            .lock()
            .query_row(
                "SELECT body, body_sha256 FROM skills WHERE name = ?1",
                rusqlite::params![name],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn skills_snapshot(&self) -> Result<SkillsSnapshot, String> {
        let conn = self.db.lock();
        let mut statement = conn
            .prepare("SELECT name, description, body_sha256, resources FROM skills ORDER BY name")
            .map_err(|error| format!("prepare skills snapshot: {error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|error| format!("read skills snapshot: {error}"))?;
        let mut hasher = Sha256Hasher::new();
        let mut skills = Vec::new();
        for row in rows {
            let (name, description, body_sha256, resources) =
                row.map_err(|error| format!("read skills snapshot row: {error}"))?;
            for field in [&name, &body_sha256, &resources] {
                hasher.update(&(field.len() as u64).to_be_bytes());
                hasher.update(field.as_bytes());
            }
            skills.push(SkillIndexEntry {
                name,
                description,
                body_hash: body_sha256,
            });
        }
        Ok(SkillsSnapshot {
            schema_version: 1,
            generation: format!("sha256:{}", hasher.finalize()),
            skills,
        })
    }

    pub fn skills_generation(&self) -> Result<String, String> {
        self.skills_snapshot().map(|snapshot| snapshot.generation)
    }

    pub fn search_skills(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<CortexResultPage<SkillIndexEntry>, String> {
        let terms = query
            .split(|character: char| !character.is_alphanumeric())
            .filter(|term| !term.is_empty())
            .map(str::to_ascii_lowercase)
            .collect::<Vec<_>>();
        let conn = self.db.lock();
        let mut statement = conn
            .prepare("SELECT name, description, body, body_sha256 FROM skills ORDER BY name")
            .map_err(|error| format!("prepare skill search: {error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|error| format!("search skill index: {error}"))?;
        let mut ranked = Vec::new();
        for row in rows {
            let (name, description, body, body_hash) =
                row.map_err(|error| format!("decode skill search row: {error}"))?;
            let name_lower = name.to_ascii_lowercase();
            let description_lower = description.to_ascii_lowercase();
            let body_lower = body.to_ascii_lowercase();
            let score = if terms.is_empty() {
                1usize
            } else {
                terms
                    .iter()
                    .map(|term| {
                        usize::from(name_lower.contains(term)) * 8
                            + usize::from(description_lower.contains(term)) * 4
                            + usize::from(body_lower.contains(term))
                    })
                    .sum()
            };
            if score > 0 {
                ranked.push((
                    score,
                    SkillIndexEntry {
                        name,
                        description,
                        body_hash,
                    },
                ));
            }
        }
        ranked.sort_by(|left, right| {
            right
                .0
                .cmp(&left.0)
                .then_with(|| left.1.name.cmp(&right.1.name))
        });
        let considered = ranked.len();
        let take = limit.min(considered);
        let items = ranked
            .into_iter()
            .take(take)
            .map(|(_, entry)| entry)
            .collect::<Vec<_>>();
        let dropped = considered.saturating_sub(items.len());
        let completeness = if dropped == 0 {
            CortexCompletenessV1::exact(considered, items.len(), 0)
        } else {
            CortexCompletenessV1::lower_bound(
                "ceiling_truncated",
                items.len().saturating_add(1),
                items.len(),
                1,
            )
        };
        Ok(CortexResultPage {
            schema_version: 1,
            items,
            completeness,
        })
    }

    pub fn skill_read_bounded(
        &self,
        name: &str,
        max_chars: usize,
        privacy_values: &BTreeMap<String, String>,
    ) -> Result<SkillResolvedRead, String> {
        if name.is_empty()
            || name.len() > 128
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(format!("invalid skill name: {name:?}"));
        }
        if max_chars == 0 {
            return Err("skill read max_chars must be greater than zero".to_owned());
        }
        let (stored, stored_body_hash) = self
            .skill_from_db(name)
            .ok_or_else(|| format!("skill not found: {name}"))?;
        let (resolved, restored_privacy_values, unresolved_privacy_values) =
            restore_skill_privacy_placeholders(&stored, privacy_values);
        let resolved_chars = resolved.chars().count();
        let body = resolved.chars().take(max_chars).collect::<String>();
        let truncated = resolved_chars > max_chars;
        let mut completeness = if truncated {
            CortexCompletenessV1::lower_bound(
                "content_truncated",
                max_chars.saturating_add(1),
                max_chars,
                1,
            )
        } else {
            CortexCompletenessV1::exact(resolved_chars, resolved_chars, 0)
        };
        if unresolved_privacy_values > 0 {
            completeness.state = CortexCompletenessState::LowerBound;
            completeness.counts_exact = false;
            completeness
                .causes
                .push("privacy_value_unavailable".to_owned());
        }
        Ok(SkillResolvedRead {
            schema_version: 1,
            name: name.to_owned(),
            resolved_body_hash: content_hash(&body),
            body,
            stored_body_hash,
            restored_privacy_values,
            unresolved_privacy_values,
            completeness,
        })
    }

    pub fn content_sha256(&self, id: &str) -> Option<String> {
        let reg = self.registry.read().unwrap_or_else(|e| e.into_inner());
        reg.get(id).map(|e| content_hash(&e.content))
    }

    fn record_observed_feedback(
        &self,
        id: &str,
        content: &str,
        outcome: Outcome,
        scope_id: &str,
        context: &MemoryEventContext,
    ) {
        let Some(trace_id) = context
            .trace_id
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        let rec = FeedbackRecord {
            trace_id: trace_id.to_string(),
            candidate_id: id.to_string(),
            content_sha256: content_hash(content),
            outcome,
            source: FeedbackSource::ObservedAction,
            verdict_ref: None,
            scope_id: scope_id.to_string(),
        };
        if let Err(e) = self.record_feedback_observed(&rec, context) {
            stderr_line!("[memory] observed feedback capture failed for {id}: {e}");
        }
    }

    pub fn gate_history_for(&self, candidates: &[&MemoryEntry]) -> Vec<MemoryUsageRecord> {
        if candidates.is_empty() {
            return Vec::new();
        }
        let current_sha: std::collections::HashMap<&str, String> = candidates
            .iter()
            .map(|c| (c.id.as_str(), content_hash(&c.content)))
            .collect();
        let ids: Vec<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
        let conn = self.db.lock();
        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT candidate_id, outcome, verified, content_sha256 FROM context_feedback \
             WHERE qualified_experiment_id IS NOT NULL AND EXISTS (\
                 SELECT 1 FROM learning_promotion_receipt r \
                  WHERE r.experiment_id = context_feedback.qualified_experiment_id \
                    AND r.disposition = 'qualified'\
             ) AND candidate_id IN ({placeholders})"
        );
        let mut stmt = match conn.prepare(&sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
                row.get::<_, String>(3)?,
            ))
        });
        rows.into_iter()
            .flatten()
            .flatten()
            .filter_map(|(id, outcome, verified, sha)| {
                let outcome = parse_outcome(&outcome).ok()?;
                if verified
                    && outcome == Outcome::Contradicted
                    && current_sha
                        .get(id.as_str())
                        .map(|s| *s != sha)
                        .unwrap_or(true)
                {
                    return None;
                }
                Some(MemoryUsageRecord {
                    entry_id: id,
                    injected: true,
                    task_succeeded: matches!(outcome, Outcome::Used),
                    outcome: Some(outcome),
                    verified,
                })
            })
            .collect()
    }

    /// Load persisted feedback ONLY for the candidate ids under consideration this recall. Bounded
    /// by the candidate slate (≈ `limit * 3`), not the table size — the `idx_context_feedback_candidate`
    /// index serves the `IN (...)` lookup. This is what the `EffectivenessGate` reads on the hot path
    /// so it sees verified vetoes across restarts without an O(table) scan per recall.
    pub fn feedback_rows_for(&self, candidate_ids: &[String]) -> Vec<MemoryUsageRecord> {
        if candidate_ids.is_empty() {
            return Vec::new();
        }
        let conn = self.db.lock();
        let placeholders = std::iter::repeat_n("?", candidate_ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT candidate_id, outcome, verified FROM context_feedback \
             WHERE candidate_id IN ({placeholders})"
        );
        let mut stmt = match conn.prepare(&sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = stmt.query_map(rusqlite::params_from_iter(candidate_ids.iter()), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
            ))
        });
        rows.into_iter()
            .flatten()
            .flatten()
            .filter_map(|(id, outcome, verified)| {
                Self::feedback_row_to_record(id, &outcome, verified)
            })
            .collect()
    }

    /// Add a manually curated durable memory entry.
    pub fn remember(&self, content: &str, keywords: Vec<String>) -> MemoryEntry {
        let trimmed = content.trim();
        let keywords = if keywords.is_empty() {
            keywords_of(trimmed)
        } else {
            keywords
                .into_iter()
                .map(|k| k.trim().to_lowercase())
                .filter(|k| !k.is_empty())
                .collect()
        };
        let entry = MemoryEntry {
            id: format!(
                "mem-manual-{}-{}",
                crate::time::now_millis(),
                MEM_SEQ.fetch_add(1, Ordering::Relaxed)
            ),
            tier: MemoryTier::Semantic,
            embedding: Some(self.embedder.embed(trimmed)),
            content: trimmed.to_string(),
            keywords,
            score: 1.0,
            created_at: crate::time::now_iso(),
            access_count: 0,
            // P2 will thread the active project; default 'global' until then.
            scope_id: rightkit_memory_core::default_scope(),
        };
        if self.persist_entry(&entry).is_ok() {
            self.registry
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(entry.clone());
        }
        entry
    }

    pub fn remember_with(
        &self,
        content: &str,
        keywords: Vec<String>,
        name: Option<&str>,
        scope: Option<&str>,
        tier: Option<MemoryTier>,
    ) -> Result<MemoryEntry, String> {
        self.remember_placed(
            content,
            keywords,
            name,
            scope,
            tier,
            MemoryRecordMetadata::default(),
        )
    }

    pub fn remember_with_provenance(
        &self,
        content: &str,
        keywords: Vec<String>,
        name: Option<&str>,
        scope: Option<&str>,
        tier: Option<MemoryTier>,
        provenance: crate::memory_provenance::Provenance,
    ) -> Result<MemoryEntry, String> {
        self.remember_placed(
            content,
            keywords,
            name,
            scope,
            tier,
            MemoryRecordMetadata {
                producer: provenance.producer().into(),
                ..MemoryRecordMetadata::default()
            },
        )
    }

    pub fn provenance_labels(
        &self,
        ids: &[&str],
    ) -> std::collections::HashMap<String, &'static str> {
        let conn = self.db.lock();
        let mut labels = std::collections::HashMap::new();
        for id in ids {
            let producer = conn
                .query_row(
                    "SELECT producer FROM memories WHERE id = ?1",
                    rusqlite::params![*id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten();
            if let Some(producer) = producer {
                labels.insert(
                    (*id).to_owned(),
                    crate::memory_provenance::label_of(&producer),
                );
            }
        }
        labels
    }

    fn remember_placed(
        &self,
        content: &str,
        keywords: Vec<String>,
        name: Option<&str>,
        scope: Option<&str>,
        tier: Option<MemoryTier>,
        metadata: MemoryRecordMetadata,
    ) -> Result<MemoryEntry, String> {
        let trimmed = content.trim();
        refuse_secret_material(trimmed, &keywords)?;
        let keywords = if keywords.is_empty() {
            keywords_of(trimmed)
        } else {
            keywords
                .into_iter()
                .map(|k| k.trim().to_lowercase())
                .filter(|k| !k.is_empty())
                .collect()
        };
        let scope_id = scope
            .map(str::trim)
            .filter(|scope| !scope.is_empty())
            .map(crate::scope::normalize_scope)
            .unwrap_or_else(rightkit_memory_core::default_scope);
        let id = match name.map(str::trim).filter(|name| !name.is_empty()) {
            Some(name) => format!("{scope_id}/{name}"),
            None => format!(
                "mem-manual-{}-{}",
                crate::time::now_millis(),
                MEM_SEQ.fetch_add(1, Ordering::Relaxed)
            ),
        };
        let entry = MemoryEntry {
            id,
            tier: tier.unwrap_or(MemoryTier::Semantic),
            embedding: Some(self.embed_for_write(trimmed)?),
            content: content.to_string(),
            keywords,
            score: 1.0,
            created_at: crate::time::now_iso(),
            access_count: 0,
            scope_id,
        };
        self.persist_entry_with_metadata(&entry, &metadata)?;
        self.registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(entry.clone());
        Ok(entry)
    }

    pub fn remember_consolidated(
        &self,
        id: &str,
        content: &str,
        keywords: Vec<String>,
        score: f64,
        scope: Option<&str>,
    ) -> Option<MemoryEntry> {
        let id = sanitize_memory_id(id);
        let trimmed = content.trim();
        if id.is_empty() || trimmed.is_empty() {
            return None;
        }
        let keywords = if keywords.is_empty() {
            keywords_of(trimmed)
        } else {
            keywords
                .into_iter()
                .map(|k| k.trim().to_lowercase())
                .filter(|k| !k.is_empty())
                .collect()
        };
        let entry = MemoryEntry {
            id,
            tier: MemoryTier::Semantic,
            embedding: Some(self.embed_for_write(trimmed).ok()?),
            content: trimmed.to_string(),
            keywords,
            score: score.clamp(0.0, 1.0),
            created_at: crate::time::now_iso(),
            access_count: 0,
            scope_id: scope
                .map(str::trim)
                .filter(|scope| !scope.is_empty())
                .map(crate::scope::normalize_scope)
                .unwrap_or_else(rightkit_memory_core::default_scope),
        };
        if self.persist_entry(&entry).is_err() {
            return None;
        }
        self.registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(entry.clone());
        Some(entry)
    }

    pub fn entries(&self, limit: usize) -> Vec<MemoryEntry> {
        let mut entries = self
            .registry
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .all()
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        entries.truncate(limit);
        entries
    }

    /// Content-free artifact dimensions for a bounded candidate slate. One prepared statement
    /// and one DB lock keep this additive provider lookup local and cheap.
    pub fn artifact_dimensions(&self, memory_ids: &[String]) -> HashMap<String, (String, String)> {
        if memory_ids.is_empty() {
            return HashMap::new();
        }
        let conn = self.db.lock();
        let Ok(mut statement) =
            conn.prepare("SELECT artifact_family, producer FROM memories WHERE id=?1")
        else {
            return HashMap::new();
        };
        memory_ids
            .iter()
            .filter_map(|memory_id| {
                statement
                    .query_row(rusqlite::params![memory_id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .optional()
                    .ok()
                    .flatten()
                    .map(|dimensions| (memory_id.clone(), dimensions))
            })
            .collect()
    }

    /// BM07: durable traversal of every canonical evidence relation
    /// (`supports`/`contradicts`/`supersedes`/`derived_from`) sourced at
    /// `id`, classified by `rightkit_memory_core::relation_category` into
    /// `Replacement`/`Enrichment`/`Derivation`/`Observation`. Returns only
    /// relations traversable as live evidence — a resolved target that is
    /// lifecycle-eligible at read time — so a `derived_from` edge is never
    /// handed back mixed in with direct `supports`/`contradicts`
    /// observations, and a stale/dangling edge never leaks in as live
    /// evidence. Reads through the durable store directly, so this survives
    /// process restart and reflects exactly what is on disk.
    pub fn evidence_relations_from(
        &self,
        id: &str,
    ) -> Result<
        Vec<(
            rightkit_memory_core::RelationCategory,
            rightkit_memory_store::memdb::StoredRelation,
        )>,
        String,
    > {
        Ok(self
            .db
            .traversable_relations_from(id)?
            .into_iter()
            .filter_map(|stored| {
                rightkit_memory_core::relation_category(&stored.edge.relation)
                    .map(|category| (category, stored))
            })
            .collect())
    }

    fn canonical_supersedes_edges(&self, ids: &HashSet<String>) -> Vec<(String, String)> {
        if ids.is_empty() {
            return Vec::new();
        }
        let rows: Vec<(String, String)> = {
            let conn = self.db.lock();
            let mut rows: Vec<(String, String)> = conn
                .prepare(
                    "SELECT target_id, source_id FROM memory_relation WHERE relation='supersedes'",
                )
                .and_then(|mut statement| {
                    statement
                        .query_map([], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                        })
                        .map(|it| it.flatten().collect::<Vec<_>>())
                })
                .unwrap_or_default();
            let legacy: Vec<(String, String)> = match conn
                .prepare("SELECT id, superseded_by FROM memories WHERE superseded_by IS NOT NULL")
            {
                Ok(mut statement) => statement
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .map(|it| it.flatten().collect())
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            rows.extend(legacy);
            rows
        };
        let mut graph = MemoryGraph::new();
        for id in ids {
            graph.add_node(diagnostic_node(id));
        }
        rows.into_iter()
            .filter(|(old, new)| ids.contains(old) && ids.contains(new))
            .filter(|(old, new)| {
                graph
                    .add_canonical_edge(MemoryEdge {
                        from: old.clone(),
                        to: new.clone(),
                        relation: "supersedes".to_string(),
                        created_at: String::new(),
                    })
                    .is_ok()
            })
            .collect()
    }

    pub fn relationship_graph(&self, neighbors: usize, min_cosine: f32) -> RelationshipGraph {
        const MAX_GRAPH_NODES: usize = 512;
        let mut entries = self
            .registry
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .all()
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| left.id.cmp(&right.id));
        let total_entries = entries.len();
        entries.truncate(MAX_GRAPH_NODES);
        let (counters, counter_read_failed) = match self.try_list(None) {
            Ok(rows) => (
                rows.into_iter()
                    .map(|(id, _tier, _chars, access, inject)| (id, (access, inject)))
                    .collect::<std::collections::HashMap<_, _>>(),
                false,
            ),
            Err(_) => (std::collections::HashMap::new(), true),
        };
        let nodes = entries
            .iter()
            .map(|entry| {
                let (access, inject) = counters.get(&entry.id).copied().unwrap_or((0, 0));
                let activity = access.max(0) as u32 + inject.max(0) as u32;
                RelationshipGraphNode {
                    id: entry.id.clone(),
                    tier: format!("{:?}", entry.tier),
                    scope: entry.scope_id.clone(),
                    state: if access > 0 {
                        "fetched"
                    } else if inject > 0 {
                        "preview-only"
                    } else {
                        "dormant"
                    }
                    .to_string(),
                    weight: (1 + (u32::BITS - (1 + activity).leading_zeros() - 1)).min(9),
                }
            })
            .collect();
        let mut pairs = std::collections::BTreeMap::<(String, String), f32>::new();
        for (index, entry) in entries.iter().enumerate() {
            let Some(embedding) = entry.embedding.as_deref() else {
                continue;
            };
            let mut ranked = entries
                .iter()
                .enumerate()
                .filter_map(|(other_index, other)| {
                    if index == other_index {
                        return None;
                    }
                    other.embedding.as_deref().map(|other_embedding| {
                        (
                            rightkit_embed::cosine_similarity(embedding, other_embedding),
                            other_index,
                        )
                    })
                })
                .filter(|(score, _)| score.is_finite() && *score >= min_cosine)
                .collect::<Vec<_>>();
            ranked.sort_by(|left, right| {
                right
                    .0
                    .partial_cmp(&left.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| entries[left.1].id.cmp(&entries[right.1].id))
            });
            for (score, other_index) in ranked.into_iter().take(neighbors) {
                let (source, target) = if entry.id < entries[other_index].id {
                    (entry.id.clone(), entries[other_index].id.clone())
                } else {
                    (entries[other_index].id.clone(), entry.id.clone())
                };
                pairs
                    .entry((source, target))
                    .and_modify(|existing| *existing = existing.max(score))
                    .or_insert(score);
            }
        }
        let mut completeness = if total_entries > entries.len() {
            CortexCompletenessV1::lower_bound(
                "node_ceiling_truncated",
                entries.len().saturating_add(1),
                entries.len(),
                1,
            )
        } else {
            CortexCompletenessV1::exact(total_entries, entries.len(), 0)
        };
        if counter_read_failed {
            completeness.state = CortexCompletenessState::LowerBound;
            completeness.counts_exact = false;
            completeness.causes.push("counter_read_failed".to_owned());
        }
        if entries.len() > neighbors.saturating_add(1) {
            completeness.state = CortexCompletenessState::LowerBound;
            completeness.counts_exact = false;
            completeness
                .causes
                .push("neighbor_ceiling_applied".to_owned());
        }
        let ids_in_graph: HashSet<String> = entries.iter().map(|entry| entry.id.clone()).collect();
        let supersedes_edges = self.canonical_supersedes_edges(&ids_in_graph);
        RelationshipGraph {
            schema_version: 2,
            nodes,
            edges: pairs
                .into_iter()
                .map(|((source, target), score)| RelationshipGraphEdge {
                    source,
                    target,
                    kind: "semantic".to_string(),
                    score,
                })
                .chain(
                    supersedes_edges
                        .into_iter()
                        .map(|(source, target)| RelationshipGraphEdge {
                            source,
                            target,
                            kind: "supersedes".to_string(),
                            score: 1.0,
                        }),
                )
                .collect(),
            completeness,
        }
    }

    pub fn relationship_graph_json(
        &self,
        neighbors: usize,
        min_cosine: f32,
        anonymous: bool,
    ) -> serde_json::Value {
        let graph = self.relationship_graph(neighbors, min_cosine);
        if !anonymous {
            return serde_json::to_value(graph).unwrap_or_else(|_| {
                serde_json::json!({
                    "schema_version": 2,
                    "error": "relationship_graph_serialization_failed",
                    "completeness": CortexCompletenessV1::lower_bound(
                        "serialization_failed", 0, 0, 0
                    )
                })
            });
        }
        let mut nodes = graph.nodes;
        nodes.sort_by_key(|node| {
            let mut hasher = Sha256Hasher::new();
            hasher.update(node.id.as_bytes());
            hasher.finalize_bytes()
        });
        let indices = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (node.id.clone(), index))
            .collect::<std::collections::HashMap<_, _>>();
        let mut scope_hashes = nodes
            .iter()
            .map(|node| sha256_bytes(node.scope.as_bytes()))
            .collect::<Vec<_>>();
        scope_hashes.sort();
        scope_hashes.dedup();
        let clusters = scope_hashes
            .iter()
            .enumerate()
            .map(|(index, digest)| (digest.clone(), index))
            .collect::<std::collections::HashMap<_, _>>();
        let anonymous_nodes = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let digest = sha256_bytes(node.scope.as_bytes());
                serde_json::json!({
                    "i": index,
                    "tier": node.tier.to_lowercase(),
                    "state": node.state,
                    "weight": node.weight,
                    "cluster": clusters[&digest],
                })
            })
            .collect::<Vec<_>>();
        let mut anonymous_edges = graph
            .edges
            .iter()
            .filter_map(|edge| {
                let source = *indices.get(&edge.source)?;
                let target = *indices.get(&edge.target)?;
                Some(serde_json::json!({
                    "s": source.min(target),
                    "t": source.max(target),
                    "kind": edge.kind,
                }))
            })
            .collect::<Vec<_>>();
        anonymous_edges.sort_by_key(|edge| {
            (
                edge.get("s").and_then(|value| value.as_u64()).unwrap_or(0),
                edge.get("t").and_then(|value| value.as_u64()).unwrap_or(0),
            )
        });
        serde_json::json!({
            "schema_version": 2,
            "nodes": anonymous_nodes,
            "edges": anonymous_edges,
            "completeness": graph.completeness,
        })
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<MemoryEntry> {
        let qvec = self.embed_query_cached(query);
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        MemoryRetriever::retrieve_hybrid(&registry, query, Some(&qvec), limit)
            .into_iter()
            .cloned()
            .collect()
    }

    /// Explicit retrieval arm for native qualification/replay.  This is a
    /// read-only projection through the production Cortex retriever.
    pub fn search_with_arm(
        &self,
        query: &str,
        limit: usize,
        arm: rightkit_memory_core::retriever::RetrievalArm,
    ) -> Vec<MemoryEntry> {
        let qvec = self.embed_query_cached(query);
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        rightkit_memory_core::MemoryRetriever::retrieve_with_arm(
            &registry,
            arm,
            query,
            Some(&qvec),
            limit,
        )
        .into_iter()
        .cloned()
        .collect()
    }

    pub fn recall_scored_with_arm(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        arm: rightkit_memory_core::retriever::RetrievalArm,
    ) -> Vec<(MemoryEntry, f32)> {
        self.recall_scored_with_arm_at(
            query,
            limit,
            scopes,
            arm,
            crate::time::now_millis() as i64,
            false,
        )
    }

    pub fn recall_scored_with_arm_at(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        arm: rightkit_memory_core::retriever::RetrievalArm,
        as_of_ms: i64,
        include_expired: bool,
    ) -> Vec<(MemoryEntry, f32)> {
        let qvec = self.embed_query_cached(query);
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        let eligible =
            (!scopes.is_empty()).then_some(scopes.iter().map(String::as_str).collect::<Vec<_>>());
        let fetch = limit.saturating_mul(4).max(limit.saturating_add(16));
        let candidates: Vec<&MemoryEntry> =
            rightkit_memory_core::MemoryRetriever::retrieve_with_arm(
                &registry,
                arm,
                query,
                Some(&qvec),
                fetch,
            );
        let candidate_ids: Vec<String> = candidates.iter().map(|entry| entry.id.clone()).collect();
        let lifecycle_ok = {
            let conn = self.db.lock();
            lifecycle_visible_ids_among(&conn, as_of_ms, include_expired, &candidate_ids, "")
                .unwrap_or_default()
        };
        candidates
            .into_iter()
            .filter(|entry| lifecycle_ok.contains(&entry.id))
            .filter(|entry| {
                eligible
                    .as_ref()
                    .is_none_or(|scopes| scopes.contains(&entry.scope_id.as_str()))
            })
            .take(limit)
            .map(|entry| {
                let score = entry
                    .embedding
                    .as_deref()
                    .map(|v| rightkit_embed::cosine_similarity(v, &qvec))
                    .unwrap_or(0.0);
                (entry.clone(), score)
            })
            .collect()
    }

    /// Deterministic tombstone qualification against isolated in-memory state.
    pub fn qualification_tombstone() -> serde_json::Value {
        let store = Self::new();
        let id = store.put(
            "qualification-tombstone",
            "tombstone probe",
            "global",
            MemoryTier::Semantic,
        );
        let deleted = store.delete(&id);
        let eligible = store.recall_eligible_ids_at(crate::time::now_millis() as i64, false);
        serde_json::json!({
            "probe": "tombstone",
            "status": if deleted && !eligible.contains(&id) { "pass" } else { "fail" },
            "deleted": deleted,
            "eligible_after_delete": eligible.contains(&id),
        })
    }

    pub fn qualification_lc03(name: &str) -> serde_json::Value {
        let store = Self::new();
        match name {
            "deadline-cancellation" => {
                let token = CancellationToken::new();
                token.cancel();
                let (hits, _, completeness) = store.recall_scored_detailed_timed_cancellable(
                    "qualification",
                    5,
                    &[],
                    false,
                    &token,
                );
                serde_json::json!({"probe":name,"status":if hits.is_empty() && completeness.causes.iter().any(|cause|cause=="cancelled") {"pass"} else {"fail"},"cancelled":hits.is_empty(),"causes":completeness.causes})
            }
            "scope-isolation" => {
                let left = store
                    .try_put(
                        "left",
                        "scope-isolation token",
                        "scope-left",
                        MemoryTier::Semantic,
                    )
                    .is_ok();
                let right = store
                    .try_put(
                        "right",
                        "scope-isolation token",
                        "scope-right",
                        MemoryTier::Semantic,
                    )
                    .is_ok();
                let hits = store.recall_scored_with_arm(
                    "scope-isolation token",
                    10,
                    &["scope-left".into()],
                    rightkit_memory_core::retriever::RetrievalArm::LexicalOnly,
                );
                serde_json::json!({"probe":name,"status":if left&&right&&hits.iter().all(|(entry,_)|entry.scope_id=="scope-left")&&hits.iter().any(|(entry,_)|entry.id=="scope-left/left") {"pass"} else {"fail"},"visibleScopes":hits.iter().map(|(entry,_)|entry.scope_id.clone()).collect::<Vec<_>>()})
            }
            "deduplicated-work" => {
                let first = store
                    .try_put(
                        "dedup",
                        "same production work",
                        "dedup-scope",
                        MemoryTier::Semantic,
                    )
                    .ok();
                let second = store
                    .try_put(
                        "dedup-copy",
                        "same production work",
                        "dedup-scope",
                        MemoryTier::Semantic,
                    )
                    .ok();
                serde_json::json!({"probe":name,"status":if first.is_some()&&second.as_ref()==first.as_ref(){"pass"}else{"fail"},"firstId":first,"secondId":second,"deduplicated":first.is_some()&&second.as_ref()==first.as_ref()})
            }
            _ => {
                serde_json::json!({"probe":name,"status":"unsupported","reason":"not an LC03 store scenario"})
            }
        }
    }

    pub fn last_recall_status(&self) -> Option<String> {
        self.last_recall_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn last_recall_lexical_mode(&self) -> Option<String> {
        self.last_recall_lexical_mode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn recall_eligible_ids_at(&self, as_of_ms: i64, include_expired: bool) -> HashSet<String> {
        let conn = self.db.lock();
        recall_eligible_ids_on(&conn, as_of_ms, include_expired).unwrap_or_default()
    }

    fn recall_eligible_ids_among_at(
        &self,
        candidate_ids: &[String],
        as_of_ms: i64,
        include_expired: bool,
    ) -> HashSet<String> {
        let conn = self.db.lock();
        recall_eligible_ids_among(&conn, as_of_ms, include_expired, candidate_ids)
            .unwrap_or_default()
    }

    pub fn lifecycle_json_for(&self, id: &str) -> Result<serde_json::Value, String> {
        let conn = self.db.lock();
        conn.query_row(
            "SELECT effective_from_ms, effective_until_ms, expires_at_ms, review_after_ms,
                    priority_class, confidence, confidence_basis, lifecycle_state, superseded_by
             FROM memories WHERE id=?1",
            rusqlite::params![id],
            |row| {
                Ok(serde_json::json!({
                    "effectiveFromMs": row.get::<_, Option<i64>>(0)?,
                    "effectiveUntilMs": row.get::<_, Option<i64>>(1)?,
                    "expiresAtMs": row.get::<_, Option<i64>>(2)?,
                    "reviewAfterMs": row.get::<_, Option<i64>>(3)?,
                    "priorityClass": row.get::<_, String>(4)?,
                    "confidence": row.get::<_, Option<f64>>(5)?,
                    "confidenceBasis": row.get::<_, Option<String>>(6)?,
                    "state": row.get::<_, String>(7)?,
                    "supersededBy": row.get::<_, Option<String>>(8)?,
                }))
            },
        )
        .map_err(|error| format!("lifecycle lookup failed for {id}: {error}"))
    }

    fn fts5_table_present(&self, conn: &rusqlite::Connection) -> Result<bool, String> {
        let sql: Option<String> = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name=?1",
                rusqlite::params![rightkit_memory_store::FTS5_TABLE],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("cortex_fts5 probe failed: {e}"))?;
        match sql {
            None => Ok(false),
            Some(sql) if sql.to_ascii_lowercase().contains("using fts5") => Ok(true),
            Some(_) => Err("cortex_fts5 exists but is not an FTS5 virtual table".into()),
        }
    }

    fn fts5_lexical_hits(&self, query: &str, limit: usize) -> Option<Vec<LexicalHit>> {
        let conn = self.db.lock();
        match self.fts5_table_present(&conn) {
            Ok(false) => {
                *self
                    .last_recall_lexical_mode
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some("degraded:missing_table".to_string());
                None
            }
            Err(error) => {
                self.persist_error(format!("cortex_fts5 degraded: {error}"));
                *self
                    .last_recall_lexical_mode
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(format!("degraded:corrupt:{error}"));
                None
            }
            Ok(true) => {
                match rightkit_memory_store::Fts5Projection::new(&conn)
                    .search(query, None, None, None, limit, 0)
                {
                    Ok(hits) => {
                        *self
                            .last_recall_lexical_mode
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            Some("fts5".to_string());
                        Some(
                            hits.into_iter()
                                .map(|hit| LexicalHit::new(hit.record_id, hit.score))
                                .collect(),
                        )
                    }
                    Err(error) => {
                        self.persist_error(format!("cortex_fts5 search failed: {error}"));
                        *self
                            .last_recall_lexical_mode
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                            Some(format!("degraded:search_error:{error}"));
                        None
                    }
                }
            }
        }
    }

    pub fn recall_lexical_bounded(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> (Vec<(MemoryEntry, f32)>, CortexCompletenessV1) {
        if limit == 0 {
            return (Vec::new(), CortexCompletenessV1::exact(0, 0, 0));
        }
        let registry = self
            .registry
            .read()
            .unwrap_or_else(|error| error.into_inner());
        let mut ranked = self
            .fts5_lexical_hits(query, limit.saturating_mul(4).max(64))
            .map(|hits| {
                hits.into_iter()
                    .filter_map(|hit| {
                        let entry = registry.get(&hit.record_id)?;
                        if !scopes.is_empty()
                            && !scopes.iter().any(|scope| scope == &entry.scope_id)
                        {
                            return None;
                        }
                        Some((entry.clone(), hit.score as f32))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| {
                let terms = rightkit_memory_core::MemoryRetriever::query_terms(query);
                registry
                    .all()
                    .into_iter()
                    .filter_map(|entry| {
                        if !scopes.is_empty()
                            && !scopes.iter().any(|scope| scope == &entry.scope_id)
                        {
                            return None;
                        }
                        let score =
                            rightkit_memory_core::MemoryRetriever::score_entry(entry, &terms)
                                as f32;
                        (score > 0.0).then(|| (entry.clone(), score))
                    })
                    .collect()
            });
        let eligible = self.lexical_eligible_ids(&ranked);
        ranked.retain(|(entry, _)| eligible.contains(&entry.id));
        ranked.sort_by(|left, right| {
            right
                .1
                .partial_cmp(&left.1)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        finish_lexical_recall(ranked, limit, None)
    }

    fn lexical_eligible_ids(&self, ranked: &[(MemoryEntry, f32)]) -> HashSet<String> {
        let candidate_ids = ranked
            .iter()
            .map(|(entry, _)| entry.id.clone())
            .collect::<Vec<_>>();
        recall_eligible_ids_among(
            &self.db.lock(),
            crate::time::now_millis() as i64,
            false,
            &candidate_ids,
        )
        .unwrap_or_default()
    }

    pub fn recall_lexical_bounded_explicit(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> (Vec<(MemoryEntry, f32)>, CortexCompletenessV1) {
        if limit == 0 {
            return (Vec::new(), CortexCompletenessV1::exact(0, 0, 0));
        }
        let in_scope = |entry: &MemoryEntry| {
            scopes.is_empty() || scopes.iter().any(|scope| scope == &entry.scope_id)
        };
        let registry = self
            .registry
            .read()
            .unwrap_or_else(|error| error.into_inner());
        let fts = self.fts5_lexical_hits(query, limit.saturating_mul(4).max(64));
        let fts_unavailable = fts.is_none();
        let mut ranked: Vec<(MemoryEntry, f32)> = fts
            .unwrap_or_default()
            .into_iter()
            .filter_map(|hit| {
                let entry = registry.get(&hit.record_id)?;
                in_scope(entry).then(|| (entry.clone(), hit.score as f32))
            })
            .collect();
        let eligible = self.lexical_eligible_ids(&ranked);
        ranked.retain(|(entry, _)| eligible.contains(&entry.id));
        let mut fallback = false;
        if ranked.is_empty() {
            fallback = true;
            let terms = rightkit_memory_core::MemoryRetriever::query_terms(query);
            let all = registry.len().max(1);
            ranked = rightkit_memory_core::retriever::MemoryRetriever::retrieve_with_arm(
                &registry,
                rightkit_memory_core::retriever::RetrievalArm::LexicalOnly,
                query,
                None,
                all,
            )
            .into_iter()
            .filter(|entry| in_scope(entry))
            .map(|entry| {
                let matched =
                    rightkit_memory_core::MemoryRetriever::score_entry(entry, &terms) - entry.score;
                (entry.clone(), matched.round().max(1.0) as f32)
            })
            .collect();
            let eligible = self.lexical_eligible_ids(&ranked);
            ranked.retain(|(entry, _)| eligible.contains(&entry.id));
            *self
                .last_recall_lexical_mode
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(if fts_unavailable {
                "scan_fallback:fts_unavailable".to_owned()
            } else {
                "scan_fallback:fts_empty".to_owned()
            });
        } else {
            ranked.sort_by(|left, right| {
                right
                    .1
                    .partial_cmp(&left.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| left.0.id.cmp(&right.0.id))
            });
        }
        finish_lexical_recall(
            ranked,
            limit,
            fallback.then_some(LEXICAL_SCAN_FALLBACK_CAUSE),
        )
    }

    pub fn recall_scored(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> Vec<(MemoryEntry, f32)> {
        self.recall_scored_at(
            query,
            limit,
            scopes,
            crate::time::now_millis() as i64,
            false,
        )
    }

    pub fn recall_scored_at(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        as_of_ms: i64,
        include_expired: bool,
    ) -> Vec<(MemoryEntry, f32)> {
        self.recall_scored_detailed_timed_at(
            query,
            limit,
            scopes,
            RecallWindow {
                as_of_ms,
                include_expired,
                graph_enabled: None,
            },
            None,
        )
        .0
        .into_iter()
        .map(|hit| (hit.entry, hit.score))
        .collect()
    }

    pub fn recall_scored_timed(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> (Vec<(MemoryEntry, f32)>, RecallStageElapsed) {
        let (hits, elapsed, _) = self.recall_scored_detailed_timed_at(
            query,
            limit,
            scopes,
            RecallWindow {
                as_of_ms: crate::time::now_millis() as i64,
                include_expired: false,
                graph_enabled: None,
            },
            None,
        );
        let hits = hits.into_iter().map(|hit| (hit.entry, hit.score)).collect();
        (hits, elapsed)
    }

    pub fn recall_scored_detailed(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> Vec<ScoredRecallHit> {
        self.recall_scored_detailed_timed_at(
            query,
            limit,
            scopes,
            RecallWindow {
                as_of_ms: crate::time::now_millis() as i64,
                include_expired: false,
                graph_enabled: None,
            },
            None,
        )
        .0
    }

    pub fn recall_scored_detailed_timed_cancellable(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        graph_enabled: bool,
        cancellation: &CancellationToken,
    ) -> (
        Vec<ScoredRecallHit>,
        RecallStageElapsed,
        CortexCompletenessV1,
    ) {
        self.recall_scored_detailed_timed_at(
            query,
            limit,
            scopes,
            RecallWindow {
                as_of_ms: crate::time::now_millis() as i64,
                include_expired: false,
                graph_enabled: Some(graph_enabled),
            },
            Some(cancellation),
        )
    }

    fn recall_scored_detailed_timed_at(
        &self,
        query: &str,
        limit: usize,
        scopes: &[String],
        window: RecallWindow,
        cancellation: Option<&CancellationToken>,
    ) -> (
        Vec<ScoredRecallHit>,
        RecallStageElapsed,
        CortexCompletenessV1,
    ) {
        let RecallWindow {
            as_of_ms,
            include_expired,
            graph_enabled,
        } = window;
        *self
            .last_recall_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        *self
            .last_recall_lexical_mode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        let mut elapsed = RecallStageElapsed::default();
        if limit == 0 {
            return (Vec::new(), elapsed, CortexCompletenessV1::exact(0, 0, 0));
        }
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            return (
                Vec::new(),
                elapsed,
                CortexCompletenessV1::lower_bound("cancelled", 0, 0, 0),
            );
        }
        let link_enabled = !scopes.is_empty() && graph_enabled.unwrap_or(true);
        let link_slots = if link_enabled && limit > 1 {
            (limit / 5).clamp(1, 8).min(limit - 1)
        } else {
            0
        };
        let direct_limit = limit - link_slots;
        let candidate_limit = limit.saturating_mul(4).max(limit);
        let embed_started = Instant::now();
        let qvec = self.embed_query_cached(query);
        elapsed.embed_ms = embed_started.elapsed().as_secs_f64() * 1000.0;
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            return (
                Vec::new(),
                elapsed,
                CortexCompletenessV1::lower_bound("cancelled", 0, 0, 0),
            );
        }
        let lock_started = Instant::now();
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        let lock_ms = lock_started.elapsed().as_secs_f64() * 1000.0;
        let recall_started = Instant::now();
        let fts5_lexical = self.fts5_lexical_hits(query, candidate_limit.saturating_mul(4).max(64));
        let mut direct_candidates: Vec<(MemoryEntry, f32)> = if scopes.is_empty() {
            let retrieved = if let Some(lexical_hits) = fts5_lexical.as_ref() {
                MemoryRetriever::retrieve_hybrid_with_lexical_hits(
                    &registry,
                    lexical_hits,
                    Some(&qvec),
                    candidate_limit,
                    None,
                )
            } else {
                MemoryRetriever::retrieve_hybrid_indexed(
                    &registry,
                    query,
                    Some(&qvec),
                    candidate_limit,
                    None,
                )
            };
            retrieved
                .into_iter()
                .map(|e| {
                    let cos = e
                        .embedding
                        .as_deref()
                        .map(|emb| rightkit_embed::cosine_similarity(&qvec, emb))
                        .unwrap_or(0.0);
                    (e.clone(), cos)
                })
                .collect()
        } else {
            let mut ranked = Vec::<(usize, MemoryEntry, f32)>::new();
            let mut seen = std::collections::HashSet::<String>::new();
            let per_scope_limit = candidate_limit.max(SCOPED_CANDIDATE_FLOOR);
            for (scope_rank, scope) in scopes.iter().enumerate() {
                if cancellation.is_some_and(CancellationToken::is_cancelled) {
                    break;
                }
                let scope_filter = [scope.as_str()];
                let retrieved = if let Some(lexical_hits) = fts5_lexical.as_ref() {
                    MemoryRetriever::retrieve_hybrid_with_lexical_hits(
                        &registry,
                        lexical_hits,
                        Some(&qvec),
                        per_scope_limit,
                        Some(&scope_filter),
                    )
                } else {
                    MemoryRetriever::retrieve_hybrid_indexed(
                        &registry,
                        query,
                        Some(&qvec),
                        per_scope_limit,
                        Some(&scope_filter),
                    )
                };
                for e in retrieved {
                    if !seen.insert(e.id.clone()) {
                        continue;
                    }
                    let cos = e
                        .embedding
                        .as_deref()
                        .map(|emb| rightkit_embed::cosine_similarity(&qvec, emb))
                        .unwrap_or(0.0);
                    ranked.push((scope_rank, e.clone(), cos));
                }
            }
            let chain_len = scopes.len();
            ranked.sort_by(|a, b| {
                let a_scope_bonus =
                    chain_len.saturating_sub(a.0 + 1) as f32 * SCOPE_CHAIN_SOFT_BONUS;
                let b_scope_bonus =
                    chain_len.saturating_sub(b.0 + 1) as f32 * SCOPE_CHAIN_SOFT_BONUS;
                let a_score = a.2 + a_scope_bonus;
                let b_score = b.2 + b_scope_bonus;
                b_score
                    .partial_cmp(&a_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            ranked
                .into_iter()
                .take(candidate_limit)
                .map(|(_, entry, cos)| (entry, cos))
                .collect()
        };
        elapsed.recall_ms = lock_ms + recall_started.elapsed().as_secs_f64() * 1000.0;
        let candidate_ids = direct_candidates
            .iter()
            .map(|(entry, _)| entry.id.clone())
            .collect::<Vec<_>>();
        let observed_considered = candidate_ids.len();
        let eligible_ids =
            self.recall_eligible_ids_among_at(&candidate_ids, as_of_ms, include_expired);
        let confidence_abstained =
            !candidate_ids.is_empty() && candidate_ids.iter().all(|id| !eligible_ids.contains(id));
        direct_candidates.retain(|(entry, _)| eligible_ids.contains(&entry.id));
        let rank_started = Instant::now();
        if scopes.is_empty() {
            direct_candidates
                .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            direct_candidates.truncate(candidate_limit);
        }
        drop(registry);

        for (entry, score) in &mut direct_candidates {
            *score = utility_recall_score(entry, *score);
        }
        direct_candidates
            .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        let direct_refs = direct_candidates
            .iter()
            .map(|(entry, _)| entry)
            .collect::<Vec<_>>();
        let mut history = self
            .effectiveness_history
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        history.extend(self.gate_history_for(&direct_refs));
        let gate = EffectivenessGate::default();
        direct_candidates.retain(|(entry, _)| gate.should_inject(&history, &entry.id));

        let mut hits = direct_candidates
            .iter()
            .take(direct_limit)
            .cloned()
            .collect::<Vec<_>>();
        let mut linked_ids = std::collections::HashSet::<String>::new();
        let cancelled_before_graph = cancellation.is_some_and(CancellationToken::is_cancelled);
        if link_slots > 0 && !cancelled_before_graph {
            let seed_ids = hits
                .iter()
                .map(|(entry, _)| entry.id.clone())
                .collect::<Vec<_>>();
            let mut seen = seed_ids
                .iter()
                .cloned()
                .collect::<std::collections::HashSet<_>>();
            let linked = self.linked_neighbors(&seed_ids, scopes, link_slots.saturating_mul(4));
            let linked_refs = linked.iter().map(|(entry, _)| entry).collect::<Vec<_>>();
            history.extend(self.gate_history_for(&linked_refs));
            let linked_candidate_ids = linked
                .iter()
                .map(|(entry, _)| entry.id.clone())
                .collect::<Vec<_>>();
            let linked_eligible_ids =
                self.recall_eligible_ids_among_at(&linked_candidate_ids, as_of_ms, include_expired);
            for (entry, score) in linked {
                if !linked_eligible_ids.contains(&entry.id) {
                    continue;
                }
                let score = utility_recall_score(&entry, score);
                if gate.should_inject(&history, &entry.id) && seen.insert(entry.id.clone()) {
                    linked_ids.insert(entry.id.clone());
                    hits.push((entry, score));
                }
                if hits.len() >= limit {
                    break;
                }
            }
        }
        let mut seen = hits
            .iter()
            .map(|(entry, _)| entry.id.clone())
            .collect::<std::collections::HashSet<_>>();
        for (entry, score) in direct_candidates.into_iter().skip(direct_limit) {
            if hits.len() >= limit {
                break;
            }
            if seen.insert(entry.id.clone()) {
                hits.push((entry, score));
            }
        }
        let hits: Vec<ScoredRecallHit> = hits
            .into_iter()
            .map(|(entry, score)| ScoredRecallHit {
                origin: if linked_ids.contains(&entry.id) {
                    "link"
                } else {
                    "semantic"
                },
                entry,
                score,
            })
            .collect();
        if confidence_abstained && hits.is_empty() {
            *self
                .last_recall_status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some("insufficient_confidence".to_string());
        }
        elapsed.rank_ms = rank_started.elapsed().as_secs_f64() * 1000.0;
        let completeness = if cancelled_before_graph
            || cancellation.is_some_and(CancellationToken::is_cancelled)
        {
            CortexCompletenessV1::lower_bound(
                "cancelled",
                observed_considered,
                hits.len(),
                observed_considered.saturating_sub(hits.len()),
            )
        } else if observed_considered > hits.len() {
            CortexCompletenessV1::lower_bound(
                if hits.len() >= limit {
                    "ceiling_truncated"
                } else {
                    "candidate_filtered_or_truncated"
                },
                observed_considered,
                hits.len(),
                observed_considered.saturating_sub(hits.len()),
            )
        } else {
            CortexCompletenessV1::exact(observed_considered, hits.len(), 0)
        };
        (hits, elapsed, completeness)
    }

    pub fn scopes(&self) -> Vec<String> {
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());
        let mut s: Vec<String> = registry.all().iter().map(|e| e.scope_id.clone()).collect();
        s.sort();
        s.dedup();
        s
    }

    fn retrieval_tier_for(&self, goal: &str) -> RetrievalTier {
        let features = RoutingPolicy::features(goal);
        self.routing_policy
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .route(&features)
    }

    pub fn context_for(&self, goal: &str, limit: usize) -> Option<String> {
        *self
            .last_recall_status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        let terms = keywords_of(goal);
        let eval_gate = MemoryRetrievalEvalGate::default();
        let effectiveness_gate = EffectivenessGate::default();
        let mut token_accounting = ContextTokenAccounting::new(MEMORY_TOKEN_BUDGET);
        let tier = self.retrieval_tier_for(goal);
        *self
            .last_route
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((RoutingPolicy::features(goal), tier));
        let qvec = self.embed_query_cached(goal);
        let registry = self.registry.read().unwrap_or_else(|e| e.into_inner());

        let candidates = match tier {
            RetrievalTier::Low => MemoryRetriever::retrieve(&registry, goal, limit * 3),
            RetrievalTier::Mid => {
                MemoryRetriever::retrieve_hybrid(&registry, goal, Some(&qvec), limit * 2)
            }
            RetrievalTier::High => {
                MemoryRetriever::retrieve_hybrid(&registry, goal, Some(&qvec), limit * 3)
            }
        }
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
        drop(registry);

        let candidate_ids = candidates
            .iter()
            .map(|entry| entry.id.clone())
            .collect::<Vec<_>>();
        let eligible_ids = self.recall_eligible_ids_among_at(
            &candidate_ids,
            crate::time::now_millis() as i64,
            false,
        );
        let confidence_abstained =
            !candidate_ids.is_empty() && candidate_ids.iter().all(|id| !eligible_ids.contains(id));
        let filtered = eval_gate
            .filter(candidates.iter().collect())
            .into_iter()
            .filter(|entry| eligible_ids.contains(&entry.id))
            .cloned()
            .collect::<Vec<_>>();
        if confidence_abstained {
            *self
                .last_recall_status
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some("insufficient_confidence".to_string());
        }
        let mut effectiveness_history = self
            .effectiveness_history
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let filtered_refs = filtered.iter().collect::<Vec<_>>();
        effectiveness_history.extend(self.gate_history_for(&filtered_refs));

        let relevant: Vec<&MemoryEntry> = filtered
            .iter()
            .filter(|h| effectiveness_gate.should_inject(&effectiveness_history, &h.id))
            .filter(|h| {
                let content = h.content.to_lowercase();
                let lexical = terms.iter().any(|t| {
                    content.contains(t.as_str())
                        || h.keywords.iter().any(|k| k.eq_ignore_ascii_case(t))
                });
                let semantic = h
                    .embedding
                    .as_deref()
                    .map(|e| rightkit_embed::cosine_similarity(e, &qvec) >= SEMANTIC_THRESHOLD)
                    .unwrap_or(false);
                lexical || semantic
            })
            .collect();

        let mut block_entries = Vec::new();
        for entry in relevant.into_iter().take(limit) {
            if token_accounting.would_exceed(&entry.content) {
                break;
            }
            token_accounting.add(&entry.content);
            block_entries.push(entry);
        }

        if block_entries.is_empty() {
            None
        } else {
            let ids = block_entries
                .iter()
                .map(|entry| entry.id.clone())
                .collect::<Vec<_>>();
            *self
                .pending_injections
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = ids.clone();
            let block = block_entries
                .into_iter()
                .map(|h| format!("- {}\n", h.content))
                .collect::<String>();
            if let Err(error) =
                self.record_injections_observed(&ids, &MemoryEventContext::default())
            {
                stderr_line!("[memory] context injection event failed: {error}");
            }
            Some(block)
        }
    }

    pub fn context(&self, goal: &str) -> Option<String> {
        self.context_for(goal, RETRIEVE_LIMIT)
    }

    pub fn len(&self) -> usize {
        self.registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn log_recall_to(
        &self,
        sink: crate::memdb::RecallLogSink,
        row: &crate::memdb::RecallLog<'_>,
    ) -> Result<(), String> {
        let crate::memdb::RecallLog {
            ts,
            client,
            session_id,
            trace_id,
            ..
        } = *row;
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
        self.db.log_recall_to(
            sink,
            &crate::memdb::RecallLog {
                client: Some(client),
                session_id: Some(&session_id),
                trace_id: Some(&trace_id),
                installation_id: Some(&self.operation_attribution.installation_id),
                service_instance_id: Some(&self.operation_attribution.service_instance_id),
                turn_id: Some(&turn_id),
                ..*row
            },
        )
    }

    /// Record one recall's full-corpus-vs-injected-skeleton size for the savings report
    /// (`membrane cli metrics`). Best-effort: never fails the recall it's measuring.
    ///
    /// 2026-07-09 (add-now plan, Phase 1): `client`/`session_id`/`cwd_scope`/`hook_event`/
    /// `trace_id`/`client_visibility` are optional attribution fields — when None the DB
    /// backfills client='unknown' and the rest as NULL (so older CLI/test call sites still
    /// compile and produce useful 'unknown'-bucketed rows for the metric).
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
            crate::memdb::RecallLogSink::Production,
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
        sink: crate::memdb::RecallLogSink,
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

    pub fn client_recall_counts(&self) -> Vec<(String, u64)> {
        self.db.client_recall_counts()
    }

    pub fn assign_context_policy(
        &self,
        session_id: &str,
        surface: &str,
        policy_version: &str,
        control_pct: u8,
        task_class: &str,
    ) -> Result<String, String> {
        let session_id = session_id.trim();
        let surface = surface.trim();
        let policy_version = policy_version.trim();
        let task_class = task_class.trim();
        if session_id.is_empty() || surface.is_empty() || policy_version.is_empty() {
            return Err("session_id, surface, and policy_version are required".into());
        }
        if control_pct > 100 {
            return Err("control_pct must be between 0 and 100".into());
        }
        if session_id.chars().count() > 160
            || surface.chars().count() > 64
            || policy_version.chars().count() > 80
        {
            return Err("policy assignment identifier too long".into());
        }
        let mut hash = Sha256Hasher::new();
        hash.update(policy_version.as_bytes());
        hash.update(&[0]);
        hash.update(surface.as_bytes());
        hash.update(&[0]);
        hash.update(session_id.as_bytes());
        let digest = hash.finalize_bytes();
        let mut prefix = [0u8; 8];
        prefix.copy_from_slice(&digest[..8]);
        let bucket = u64::from_be_bytes(prefix) % 100;
        let cohort = if bucket < u64::from(control_pct) {
            "control"
        } else {
            "candidate"
        };
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| format!("policy assignment transaction failed: {e}"))?;
        tx.execute(
            "INSERT OR IGNORE INTO context_policy_assignment
             (session_id, surface, policy_version, cohort, assigned_at, task_class)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                session_id,
                surface,
                policy_version,
                cohort,
                crate::time::now_iso(),
                if task_class.is_empty() {
                    "unknown"
                } else {
                    task_class
                },
            ],
        )
        .map_err(|e| format!("policy assignment insert failed: {e}"))?;
        let persisted = tx
            .query_row(
                "SELECT cohort FROM context_policy_assignment
                 WHERE session_id=?1 AND surface=?2 AND policy_version=?3",
                rusqlite::params![session_id, surface, policy_version],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| format!("policy assignment load failed: {e}"))?;
        tx.commit()
            .map_err(|e| format!("policy assignment commit failed: {e}"))?;
        Ok(persisted)
    }

    pub fn register_learning_experiment(
        &self,
        request: &LearningExperimentV1,
    ) -> Result<String, String> {
        let hash_ok = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        };
        if request.schema_version != 1
            || !valid_opaque_id(&request.experiment_id, 160)
            || !valid_opaque_id(&request.policy_version, 80)
            || !valid_registry_token(&request.task_class)
            || !hash_ok(&request.policy_activation_sha256)
            || request.observed_since >= request.observed_through
            || !request.observed_since.ends_with('Z')
            || !request.observed_through.ends_with('Z')
            || !(1..=5_000).contains(&request.min_per_cohort)
            || !(-10_000..=10_000).contains(&request.min_effect_bps)
            || request.targets.is_empty()
            || request.targets.len() > 64
        {
            return Err("learning experiment is invalid or unbounded".into());
        }
        let mut ids = HashSet::new();
        if request.targets.iter().any(|target| {
            target.memory_id.trim().is_empty()
                || target.memory_id.len() > 512
                || target.memory_id.chars().any(char::is_control)
                || !hash_ok(&target.content_sha256)
                || target.delta_micros == 0
                || !(-1_000_000..=1_000_000).contains(&target.delta_micros)
                || !ids.insert(target.memory_id.as_str())
        }) {
            return Err("learning update target is invalid or duplicated".into());
        }
        let canonical = serde_json::to_string(request).map_err(|e| e.to_string())?;
        let request_sha256 = content_hash(&canonical);
        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT request_sha256 FROM learning_experiment WHERE experiment_id=?1",
                [&request.experiment_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(existing) = existing {
            return if existing == request_sha256 {
                Ok(existing)
            } else {
                Err("learning experiment id conflicts with prior request".into())
            };
        }
        for target in &request.targets {
            let (content, stored): (String, Option<String>) = tx
                .query_row(
                    "SELECT content,content_hash FROM memories WHERE id=?1",
                    [&target.memory_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|_| format!("learning target missing: {}", target.memory_id))?;
            if stored.unwrap_or_else(|| content_hash(&content)) != target.content_sha256 {
                return Err(format!(
                    "learning target hash mismatch: {}",
                    target.memory_id
                ));
            }
        }
        tx.execute(
            "INSERT INTO learning_experiment VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            rusqlite::params![
                request.experiment_id,
                request_sha256,
                request.policy_version,
                request.policy_activation_sha256,
                request.task_class,
                request.observed_since,
                request.observed_through,
                request.min_per_cohort,
                request.min_effect_bps,
                crate::time::now_iso()
            ],
        )
        .map_err(|e| e.to_string())?;
        for (ordinal, target) in request.targets.iter().enumerate() {
            tx.execute(
                "INSERT INTO learning_update_target VALUES (?1,?2,?3,?4,?5)",
                rusqlite::params![
                    request.experiment_id,
                    ordinal as i64,
                    target.memory_id,
                    target.content_sha256,
                    target.delta_micros
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(request_sha256)
    }

    pub fn learning_promotion_receipt(
        &self,
        experiment_id: &str,
    ) -> Result<Option<LearningPromotionReceiptV1>, String> {
        self.db.lock().query_row(
            "SELECT evidence_sha256,control_count,control_success,candidate_count,candidate_success,effect_bps,disposition,reason_code,applied_count FROM learning_promotion_receipt WHERE experiment_id=?1",
            [experiment_id], |row| Ok(LearningPromotionReceiptV1 { schema_version:1, experiment_id:experiment_id.into(), evidence_sha256:row.get(0)?, control_count:row.get::<_,i64>(1)? as u32, control_success:row.get::<_,i64>(2)? as u32, candidate_count:row.get::<_,i64>(3)? as u32, candidate_success:row.get::<_,i64>(4)? as u32, effect_bps:row.get::<_,i64>(5)? as i32, disposition:row.get(6)?, reason_code:row.get(7)?, applied_count:row.get::<_,i64>(8)? as u32 })).optional().map_err(|e| e.to_string())
    }

    pub fn qualify_learning_experiment(
        &self,
        experiment_id: &str,
    ) -> Result<LearningPromotionReceiptV1, String> {
        if let Some(receipt) = self.learning_promotion_receipt(experiment_id)? {
            return Ok(receipt);
        }
        let (
            request_sha256,
            policy,
            activation,
            task,
            since,
            through,
            min_n,
            margin,
            created,
            targets,
        ) = {
            let conn = self.db.lock();
            let row = conn.query_row("SELECT request_sha256,policy_version,policy_activation_sha256,task_class,observed_since,observed_through,min_per_cohort,min_effect_bps,created_at FROM learning_experiment WHERE experiment_id=?1", [experiment_id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,i64>(6)?,r.get::<_,i64>(7)?,r.get::<_,String>(8)?))).map_err(|_| "learning experiment not found".to_string())?;
            let targets = conn.prepare("SELECT memory_id,content_sha256,delta_micros FROM learning_update_target WHERE experiment_id=?1 ORDER BY ordinal").and_then(|mut s| s.query_map([experiment_id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()).map_err(|e| e.to_string())?;
            (
                row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, row.8, targets,
            )
        };
        if through > crate::time::now_iso() {
            return Err("learning observation window is still open".into());
        }
        let artifact_ids = targets
            .iter()
            .flat_map(|(id, _, _)| {
                let digest = content_hash(id);
                [
                    stable_artifact_id(id),
                    format!("memory.{digest}"),
                    format!("artifact.{digest}"),
                ]
            })
            .collect::<HashSet<_>>();
        let mut evidence = vec![request_sha256];
        let mut candidate_traces = Vec::new();
        let mut counts = [0_i64; 4];
        if created <= since {
            let events = self.db.lock_events();
            let mut statement = events.prepare("SELECT v.event_id,v.canonical_sha256,v.trace_id,v.cohort,v.reason_code,o.event_id FROM context_event_log v JOIN context_event_link vl ON vl.event_id=v.event_id AND vl.relation='verdict_for' JOIN context_event_log o ON o.event_id=vl.target_event_id AND o.trace_id=v.trace_id AND o.phase='turn.outcome' AND o.status='success' AND o.provider IN ('live','audit') AND o.producer IN ('live','audit') AND o.traffic_class='production' AND o.ts>=?1 AND o.ts<=?2 AND o.policy_version=v.policy_version AND o.policy_activation_sha256=v.policy_activation_sha256 AND o.task_class=v.task_class AND o.cohort=v.cohort AND o.reason_code=v.reason_code WHERE v.phase='verdict.recorded' AND v.status='success' AND v.provider IN ('live','audit') AND v.producer IN ('live','audit') AND v.traffic_class='production' AND v.ts>=?1 AND v.ts<=?2 AND v.policy_version=?3 AND v.policy_activation_sha256=?4 AND v.task_class=?5 AND v.cohort IN ('control','candidate') AND EXISTS(SELECT 1 FROM context_event_log a WHERE a.trace_id=v.trace_id AND a.phase='policy.assigned' AND a.status='success' AND a.provider='policy' AND a.producer='policy' AND a.traffic_class='production' AND a.ts>=?1 AND a.ts<=?2 AND a.policy_version=v.policy_version AND a.policy_activation_sha256=v.policy_activation_sha256 AND a.cohort=v.cohort AND a.task_class=v.task_class) AND EXISTS(SELECT 1 FROM context_event_log x WHERE x.trace_id=v.trace_id AND x.phase='policy.exposed' AND x.status='success' AND x.provider='policy' AND x.producer='policy' AND x.traffic_class='production' AND x.ts>=?1 AND x.ts<=?2 AND x.policy_version=v.policy_version AND x.policy_activation_sha256=v.policy_activation_sha256 AND x.cohort=v.cohort AND x.task_class=v.task_class) ORDER BY v.event_id LIMIT 10001").map_err(|e| e.to_string())?;
            let rows = statement
                .query_map(
                    rusqlite::params![since, through, policy, activation, task],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                        ))
                    },
                )
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?;
            if rows.len() > 10_000 {
                return Err("learning evidence exceeds 10000 observations".into());
            }
            let mut seen = HashSet::new();
            for (event_id, canonical, trace, cohort, outcome, outcome_id) in rows {
                if !seen.insert(trace.clone()) {
                    return Err("learning evidence has duplicate verdict trace".into());
                }
                if cohort == "candidate" {
                    let mut chain = events.prepare("SELECT e.phase,e.event_id,e.canonical_sha256,e.artifact_id FROM context_event_log e WHERE e.trace_id=?1 AND e.phase IN ('candidate.retrieved','candidate.admitted','block.delivered','candidate.used') AND e.status='success' AND e.traffic_class='production' AND e.provider='live' AND e.producer='live' AND e.policy_version=?2 AND e.policy_activation_sha256=?3 AND e.task_class=?4 AND e.cohort=?5 AND e.ts>=?6 AND e.ts<=?7 ORDER BY e.event_id").map_err(|e| e.to_string())?;
                    let chain = chain
                        .query_map(
                            rusqlite::params![
                                &trace, policy, activation, task, cohort, since, through
                            ],
                            |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, String>(1)?,
                                    r.get::<_, String>(2)?,
                                    r.get::<_, Option<String>>(3)?,
                                ))
                            },
                        )
                        .map_err(|e| e.to_string())?
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map_err(|e| e.to_string())?;
                    let complete = artifact_ids.iter().any(|artifact| {
                        let id = |phase| chain.iter().find(|row| row.0 == phase && row.3.as_deref() == Some(artifact)).map(|row| row.1.as_str());
                        let Some((retrieved,admitted,delivered,used)) = id("candidate.retrieved").zip(id("candidate.admitted")).zip(id("block.delivered").zip(id("candidate.used"))).map(|((a,b),(c,d))|(a,b,c,d)) else { return false; };
                        let linked = |source:&str, relation:&str, target:&str| events.query_row("SELECT EXISTS(SELECT 1 FROM context_event_link WHERE event_id=?1 AND relation=?2 AND target_event_id=?3)",rusqlite::params![source,relation,target],|r|r.get::<_,bool>(0)).unwrap_or(false);
                        linked(admitted,"candidate_of",retrieved) && linked(used,"observed_use_of",delivered) && linked(&outcome_id,"outcome_for",delivered)
                    });
                    if !complete {
                        continue;
                    }
                    candidate_traces.push(trace.clone());
                    counts[2] += 1;
                    counts[3] += (outcome == "task_succeeded") as i64;
                    for row in chain {
                        evidence.push(format!("{}:{}", row.1, row.2));
                    }
                } else {
                    counts[0] += 1;
                    counts[1] += (outcome == "task_succeeded") as i64;
                }
                evidence.push(format!("{event_id}:{canonical}"));
            }
        }
        evidence.sort();
        let evidence_sha256 = content_hash(&evidence.join("\n"));
        let effect = if counts[0] > 0 && counts[2] > 0 {
            (((counts[3] * counts[0] - counts[1] * counts[2]) * 10_000) / (counts[0] * counts[2]))
                as i32
        } else {
            0
        };
        let (disposition, reason) = if created > since {
            ("rejected", "experiment_not_preregistered")
        } else if counts[0] < min_n || counts[2] < min_n {
            ("rejected", "insufficient_cohort_evidence")
        } else if effect < margin as i32 {
            ("rejected", "controlled_margin_not_met")
        } else {
            ("qualified", "controlled_comparison_passed")
        };
        let applied = if disposition == "qualified" {
            targets.len() as u32
        } else {
            0
        };
        let receipt = LearningPromotionReceiptV1 {
            schema_version: 1,
            experiment_id: experiment_id.into(),
            evidence_sha256,
            control_count: counts[0] as u32,
            control_success: counts[1] as u32,
            candidate_count: counts[2] as u32,
            candidate_success: counts[3] as u32,
            effect_bps: effect,
            disposition: disposition.into(),
            reason_code: reason.into(),
            applied_count: applied,
        };
        let mut conn = self.db.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut new_scores = Vec::new();
        if disposition == "qualified" {
            for (id, expected, delta) in &targets {
                let (content, stored, score): (String, Option<String>, f64) = tx
                    .query_row(
                        "SELECT content,content_hash,score FROM memories WHERE id=?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .map_err(|_| format!("learning target missing: {id}"))?;
                if stored.unwrap_or_else(|| content_hash(&content)) != *expected {
                    return Err(format!("learning target hash changed: {id}"));
                }
                let score = (score + (*delta as f64 / 1_000_000.0)).clamp(0.0, 1.0);
                tx.execute(
                    "UPDATE memories SET score=?2,updated_at=?3 WHERE id=?1",
                    rusqlite::params![id, score, crate::time::now_iso()],
                )
                .map_err(|e| e.to_string())?;
                new_scores.push((id.clone(), score));
            }
            for trace in &candidate_traces {
                tx.execute("UPDATE context_feedback SET qualified_experiment_id=?2 WHERE trace_id=?1 AND verified=1",rusqlite::params![trace,experiment_id]).map_err(|e|e.to_string())?;
            }
        }
        tx.execute(
            "INSERT INTO learning_promotion_receipt VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            rusqlite::params![
                experiment_id,
                receipt.evidence_sha256,
                counts[0],
                counts[1],
                counts[2],
                counts[3],
                effect,
                disposition,
                reason,
                applied,
                crate::time::now_iso()
            ],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        if !new_scores.is_empty() {
            let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
            for (id, score) in new_scores {
                if let Some(mut entry) = registry.remove(&id) {
                    entry.score = score;
                    registry.insert(entry);
                }
            }
        }
        Ok(receipt)
    }

    pub fn recall_metrics(&self) -> Option<crate::memdb::RecallMetrics> {
        self.db.recall_metrics()
    }

    pub fn record_use(&self, id: &str) -> Result<u32, String> {
        self.record_use_observed(id, &MemoryEventContext::default())
    }

    pub fn record_use_observed(
        &self,
        id: &str,
        context: &MemoryEventContext,
    ) -> Result<u32, String> {
        let scope_id = self
            .registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|entry| entry.scope_id.clone())
            .ok_or_else(|| format!("memory {id:?} not found"))?;
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("memory use transaction failed: {e}")))?;
        let new_count = tx
            .query_row(
                "UPDATE memories SET access_count = access_count + 1 WHERE id = ?1
                 RETURNING access_count",
                rusqlite::params![id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|e| {
                self.persist_error(format!("memory access_count update failed for {id}: {e}"))
            })? as u32;
        log_memory_event(
            &self.operation_attribution,
            &tx,
            MemoryEvent {
                kind: "get",
                memory_id: Some(id),
                scope_id: Some(&scope_id),
                context,
                quantity: 1,
                metadata: None,
            },
        )
        .map_err(|e| self.persist_error(format!("memory get event failed for {id}: {e}")))?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("memory use commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        {
            let mut reg = self.registry.write().unwrap_or_else(|e| e.into_inner());
            let mut entry = reg.remove(id).ok_or_else(|| {
                self.persist_error(format!("memory {id:?} missing from registry"))
            })?;
            entry.access_count = new_count;
            reg.insert(entry);
        }
        self.clear_last_persist_error();
        Ok(new_count)
    }

    pub fn activity_json(&self, n: usize) -> serde_json::Value {
        let recalls: Vec<serde_json::Value> = self
            .db
            .recent_recalls(n)
            .into_iter()
            .map(|recall| {
                let candidates = serde_json::from_str::<serde_json::Value>(&recall.candidate_hits)
                    .unwrap_or_else(|_| serde_json::json!([]));
                let admitted = serde_json::from_str::<serde_json::Value>(&recall.admitted_hits)
                    .unwrap_or_else(|_| serde_json::json!([]));
                serde_json::json!({"ts": recall.ts, "scope": recall.scope,
                                   "query_chars": recall.query_chars,
                                   "hits": recall.hit_count,
                                   "injected_chars": recall.injected_chars,
                                   "traffic_class": recall.traffic_class,
                                   "candidate_hits": candidates,
                                   "admitted_hits": admitted})
            })
            .collect();
        serde_json::json!({ "recalls": recalls })
    }

    pub fn embedder_dim(&self) -> usize {
        self.embedder.dim()
    }

    pub fn taste_delivery_inventory(&self) -> Result<TasteDeliveryInventoryV1, String> {
        use rightkit_adapt::record::{InfluenceClass, LifecycleState, RecordClass};

        let now = crate::time::now_millis() as i64;
        let conn = self.db.lock();
        let memory_ids = conn
            .prepare(
                "SELECT id FROM memories
                  WHERE artifact_family='adapt' AND record_type='taste_preference'",
            )
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<HashSet<_>>>()
            })
            .map_err(|error| self.persist_error(format!("Taste identity query failed: {error}")))?;
        let mut statement = conn
            .prepare(
                "SELECT id,content,scope_id,lifecycle_state,influence_class,authority
                   FROM memories
                  WHERE artifact_family='adapt' AND record_type='taste_preference'
                  ORDER BY CASE
                    WHEN lifecycle_state='active' AND influence_class='behavioral_directive' THEN 0
                    WHEN lifecycle_state='active' THEN 1
                    ELSE 2
                  END, id
                  LIMIT ?1",
            )
            .map_err(|error| self.persist_error(format!("Taste query prepare failed: {error}")))?;
        let mut rows = statement
            .query_map(
                rusqlite::params![(MAX_TASTE_DELIVERY_CANDIDATES + 1) as i64],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .map_err(|error| self.persist_error(format!("Taste query failed: {error}")))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| self.persist_error(format!("Taste row read failed: {error}")))?;
        if rows.len() > MAX_TASTE_DELIVERY_CANDIDATES {
            if rows
                .last()
                .is_some_and(|r| r.3 == "active" && r.4 == "behavioral_directive")
            {
                return Err(
                    "taste_inventory_limit_exceeded: scoped inventory paging required".into(),
                );
            }
            rows.truncate(MAX_TASTE_DELIVERY_CANDIDATES);
        }
        let candidate_ids = rows.iter().map(|row| row.0.clone()).collect::<Vec<_>>();
        let eligible_ids =
            recall_eligible_ids_among(&conn, now, false, &candidate_ids).map_err(|error| {
                self.persist_error(format!("Taste lifecycle query failed: {error}"))
            })?;
        let mut candidates = Vec::with_capacity(rows.len());
        let mut bindings = BTreeMap::new();
        let mut record_versions = BTreeMap::new();
        for (memory_id, content, scope_id, lifecycle, influence, authority) in rows {
            let parsed = serde_json::from_str::<rightkit_adapt::manifest::ManifestRecord>(&content);
            let fallback_id = memory_id
                .rsplit_once('/')
                .map(|(_, name)| name)
                .unwrap_or(memory_id.as_str())
                .to_string();
            let (
                record_id,
                rule,
                class,
                dimensions,
                machine_binding,
                authority_tier,
                semantic_verified,
                counterfactual,
            ) = match parsed {
                Ok(record) => {
                    record_versions.insert(record.id.clone(), record.payload_sha256.clone());
                    let counterfactual = record
                        .evidence_contexts
                        .iter()
                        .find_map(|context| context.counterfactual.clone());
                    let class = RecordClass::parse(&record.record_type);
                    let dimensions = rightkit_adapt::scope::ScopeDimensions::normalize(
                        &record.scope_dimensions.0,
                    );
                    let sealed = record.semantic_payload.as_ref().and_then(|payload| {
                        rightkit_adapt::manifest::verify_manifest_record_seal(
                            &record,
                            &payload.canonical_pool_sha256,
                        )
                        .ok()
                    });
                    let envelope_matches_seal = sealed.is_some_and(|payload| {
                        let expected_tier = if scope_id == "global" {
                            rightkit_adapt::authority::PrecedenceTier::ExplicitGlobalUserPreference
                        } else {
                            rightkit_adapt::authority::PrecedenceTier::ExplicitScopedUserPreference
                        };
                        payload.scope == record.scope
                            && payload.scope_dimensions == dimensions.clone().unwrap_or_default()
                            && payload.record_class == class
                            && payload.authority_tier == expected_tier
                            && payload.influence_class
                                == match influence.as_str() {
                                    "behavioral_directive" => InfluenceClass::BehavioralDirective,
                                    "provisional" => InfluenceClass::Provisional,
                                    _ => InfluenceClass::ReferenceOnly,
                                }
                    });
                    let machine_binding =
                        sealed.and_then(|payload| payload.machine_binding.clone());
                    let authority_tier = sealed
                        .map(|payload| payload.authority_tier)
                        .unwrap_or(rightkit_adapt::authority::PrecedenceTier::ProvisionalCandidate);
                    let verified = record.status == "accepted"
                        && record.id == fallback_id
                        && crate::scope::normalize_scope(&record.scope) == scope_id
                        && record.payload_sha256
                            == rightkit_adapt::manifest::payload_sha256(&record)
                        && class.is_some()
                        && dimensions.is_ok()
                        && authority == "A2"
                        && envelope_matches_seal;
                    (
                        record.id,
                        record.rule,
                        class.unwrap_or(RecordClass::StandingPreference),
                        dimensions.unwrap_or_default(),
                        machine_binding,
                        authority_tier,
                        verified,
                        counterfactual,
                    )
                }
                Err(_) => (
                    fallback_id,
                    String::new(),
                    RecordClass::StandingPreference,
                    rightkit_adapt::scope::ScopeDimensions::default(),
                    None,
                    rightkit_adapt::authority::PrecedenceTier::ProvisionalCandidate,
                    false,
                    None,
                ),
            };
            if bindings
                .insert(record_id.clone(), (memory_id.clone(), scope_id.clone()))
                .is_some()
            {
                return Err(format!(
                    "Taste delivery record id is duplicated: {record_id}"
                ));
            }
            let lifecycle_state =
                LifecycleState::parse(&lifecycle).unwrap_or(LifecycleState::Candidate);
            let influence_class = match influence.as_str() {
                "behavioral_directive" => InfluenceClass::BehavioralDirective,
                "provisional" => InfluenceClass::Provisional,
                _ => InfluenceClass::ReferenceOnly,
            };
            candidates.push(rightkit_adapt::delivery::PreferenceDeliveryCandidateV1 {
                record_id,
                rule,
                class,
                scope: scope_id,
                scope_dimensions: dimensions,
                machine_binding,
                authority_tier,
                lifecycle_state,
                lifecycle_eligible: eligible_ids.contains(&memory_id),
                influence_class,
                semantic_verified,
                counterfactual,
            });
        }
        Ok(TasteDeliveryInventoryV1 {
            candidates,
            memory_ids,
            bindings,
            record_versions,
        })
    }

    pub fn taste_gate1_review_context(
        &self,
    ) -> Result<rightkit_adapt::proposal::Gate1ReviewContextV1, String> {
        self.taste_gate1_review_context_excluding(&BTreeMap::new())
    }

    pub fn taste_gate1_review_context_excluding(
        &self,
        excluded_record_payloads: &BTreeMap<String, String>,
    ) -> Result<rightkit_adapt::proposal::Gate1ReviewContextV1, String> {
        let conn = self.db.lock();
        self.taste_gate1_review_context_excluding_on(&conn, excluded_record_payloads)
    }

    fn taste_gate1_review_context_excluding_on(
        &self,
        conn: &rusqlite::Connection,
        excluded_record_payloads: &BTreeMap<String, String>,
    ) -> Result<rightkit_adapt::proposal::Gate1ReviewContextV1, String> {
        let mut statement = conn
            .prepare(
                "SELECT id,content,scope_id,lifecycle_state,authority,influence_class
                   FROM memories
                  WHERE artifact_family='adapt' AND record_type='taste_preference'
                    AND lifecycle_state NOT IN ('retired','deprecated','superseded')
                  ORDER BY id LIMIT ?1",
            )
            .map_err(|error| {
                self.persist_error(format!("Taste Gate 1 query prepare failed: {error}"))
            })?;
        let rows = statement
            .query_map(
                rusqlite::params![(MAX_TASTE_DELIVERY_CANDIDATES + 1) as i64],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .map_err(|error| self.persist_error(format!("Taste Gate 1 query failed: {error}")))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!("Taste Gate 1 row read failed: {error}"))
            })?;
        if rows.len() > MAX_TASTE_DELIVERY_CANDIDATES {
            return Err(format!(
                "Taste Gate 1 inventory cap {MAX_TASTE_DELIVERY_CANDIDATES} exceeded"
            ));
        }

        let mut canonical_records = Vec::with_capacity(rows.len());
        let mut canonical_record_ids = HashSet::with_capacity(rows.len());
        for (memory_id, content, scope_id, lifecycle, authority, influence_class) in rows {
            let record: rightkit_adapt::manifest::ManifestRecord = serde_json::from_str(&content)
                .map_err(|error| {
                self.persist_error(format!(
                    "Taste Gate 1 record {memory_id} is malformed: {error}"
                ))
            })?;
            let expected_id = memory_id
                .rsplit_once('/')
                .map(|(_, name)| name)
                .unwrap_or(memory_id.as_str());
            let dimensions =
                rightkit_adapt::scope::ScopeDimensions::normalize(&record.scope_dimensions.0)
                    .map_err(|error| {
                        self.persist_error(format!(
                            "Taste Gate 1 record {memory_id} has malformed scope: {error}"
                        ))
                    })?;
            let semantic = record.semantic_payload.as_ref().ok_or_else(|| {
                self.persist_error(format!(
                    "Taste Gate 1 record {memory_id} lacks a semantic seal"
                ))
            })?;
            let sealed = rightkit_adapt::manifest::verify_manifest_record_seal(
                &record,
                &semantic.canonical_pool_sha256,
            )
            .map_err(|error| {
                self.persist_error(format!(
                    "Taste Gate 1 record {memory_id} has an invalid seal: {error}"
                ))
            })?
            .clone();
            let expected_authority = match sealed.authority_tier {
                rightkit_adapt::authority::PrecedenceTier::CurrentExplicitUserInstruction
                | rightkit_adapt::authority::PrecedenceTier::SafetyOrganizationPolicy
                | rightkit_adapt::authority::PrecedenceTier::ExplicitRepositoryPolicy => "A1",
                rightkit_adapt::authority::PrecedenceTier::ExplicitScopedUserPreference
                | rightkit_adapt::authority::PrecedenceTier::ExplicitGlobalUserPreference => "A2",
                rightkit_adapt::authority::PrecedenceTier::InferredScopedUserPreference
                | rightkit_adapt::authority::PrecedenceTier::InferredGlobalUserPreference => "A3",
                rightkit_adapt::authority::PrecedenceTier::TrustedImportedPreference => "A4",
                rightkit_adapt::authority::PrecedenceTier::ProvisionalCandidate => "A5",
            };
            let expected_influence = match sealed.influence_class {
                rightkit_adapt::record::InfluenceClass::BehavioralDirective => {
                    "behavioral_directive"
                }
                rightkit_adapt::record::InfluenceClass::Provisional => "provisional",
                rightkit_adapt::record::InfluenceClass::ReferenceOnly => "reference",
            };
            if record.status != "accepted"
                || record.id != expected_id
                || crate::scope::normalize_scope(&record.scope) != scope_id
                || record.payload_sha256 != rightkit_adapt::manifest::payload_sha256(&record)
                || sealed.scope != record.scope
                || sealed.scope_dimensions != dimensions
                || authority != expected_authority
                || influence_class != expected_influence
            {
                return Err(self.persist_error(format!(
                    "Taste Gate 1 record {memory_id} failed canonical binding"
                )));
            }
            if !canonical_record_ids.insert(record.id.clone()) {
                return Err(self.persist_error(format!(
                    "Taste Gate 1 record id is duplicated: {}",
                    record.id
                )));
            }
            if excluded_record_payloads
                .get(&record.id)
                .is_some_and(|payload| payload == &record.payload_sha256)
            {
                continue;
            }
            canonical_records.push(rightkit_adapt::proposal::CanonicalTasteRecordV1 {
                stored_rule: rightkit_adapt::authority::StoredRule {
                    id: record.id,
                    rule: record.rule,
                    scope: record.scope,
                    lifecycle_state: lifecycle,
                },
                payload_sha256: record.payload_sha256,
                semantic_digest: record.semantic_digest,
                semantic_payload: sealed,
                authority_manifest_sha256: record.authority_manifest_sha256,
                validator_receipt_id: record.validator_receipt_id,
                validator_receipt_sha256: record.validator_receipt_sha256,
                current_authority: authority,
                current_influence_class: influence_class,
            });
        }
        Ok(
            rightkit_adapt::proposal::Gate1ReviewContextV1::from_verified_canonical_inventory(
                canonical_records,
            ),
        )
    }

    pub fn persist_taste_delivery_receipts(
        &self,
        inventory: &TasteDeliveryInventoryV1,
        receipts: &[rightkit_adapt::delivery::PreferenceDeliveryReceiptV1],
        attribution: &TasteDeliveryAttributionV1,
    ) -> Result<(), String> {
        let session = if attribution.session_id.trim().is_empty() {
            format!("system-session:{}", attribution.client)
        } else {
            attribution.session_id.clone()
        };
        let trace = if attribution.trace_id.trim().is_empty() {
            format!("taste-delivery:{}:{}", session, attribution.client)
        } else {
            attribution.trace_id.clone()
        };
        let mut events = Vec::with_capacity(receipts.len());
        for receipt in receipts {
            let Some((memory_id, scope_id)) = inventory.bindings.get(&receipt.record_id) else {
                return Err(format!(
                    "Taste receipt has no stored binding: {}",
                    receipt.record_id
                ));
            };
            events.push(ContextEvent {
                schema_version: 1,
                event_id: receipt.receipt_id.clone(),
                ts: receipt.timestamp.clone(),
                installation_id: self.operation_attribution.installation_id.clone(),
                service_instance_id: self.operation_attribution.service_instance_id.clone(),
                workspace_id: self.operation_attribution.workspace_id.clone(),
                client: registry_token(&attribution.client, "unknown"),
                client_version: None,
                producer: "adapt_native".into(),
                producer_version: Some(crate::paths::HOST_BUILD.into()),
                session_id: opaque_correlation_token(&session, "session"),
                turn_id: attribution
                    .turn_id
                    .as_deref()
                    .map(|turn| opaque_correlation_token(turn, "turn")),
                trace_id: opaque_correlation_token(&trace, "trace"),
                span_id: opaque_correlation_token(&receipt.receipt_id, "span"),
                parent_span_id: None,
                artifact_family: "adapt".into(),
                provider: "membrane".into(),
                provider_version: Some(crate::paths::HOST_BUILD.into()),
                release_generation: Some(crate::release_identity::release_generation()),
                phase: if receipt.selected {
                    "block.delivered".into()
                } else {
                    "candidate.filtered".into()
                },
                operation: "read".into(),
                status: if receipt.selected {
                    "success".into()
                } else {
                    "filtered".into()
                },
                reason_code: Some(receipt.applicability_reason.clone()),
                scope_id: Some(opaque_token(scope_id, "scope")),
                artifact_id: Some(stable_artifact_id(memory_id)),
                artifact_sha256: receipt.rendered_sha256.clone(),
                traffic_class: registry_token(&attribution.traffic_class, "production"),
                policy_version: None,
                policy_activation_sha256: None,
                cohort: None,
                task_class: None,
                source_generation: None,
                duration_ms: None,
                quantity: Some(i64::from(receipt.selected)),
                token_count: None,
                char_count: receipt
                    .rendered_chars
                    .and_then(|value| i64::try_from(value).ok()),
                meta: None,
                measurements: Vec::new(),
                links: Vec::new(),
            });
        }
        if events.is_empty() {
            return Ok(());
        }
        let mut conn = self.db.lock_events();
        let tx = conn.transaction().map_err(|error| {
            self.persist_error(format!("Taste receipt transaction failed: {error}"))
        })?;
        append_context_events_on(&tx, &ContextEventBatch { events }).map_err(|error| {
            self.persist_error(format!("Taste receipt persistence failed: {error}"))
        })?;
        tx.commit()
            .map_err(|error| self.persist_error(format!("Taste receipt commit failed: {error}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.clear_last_persist_error();
        Ok(())
    }

    pub fn db(&self) -> &crate::memdb::MemDb {
        &self.db
    }

    pub fn service_instance_id(&self) -> &str {
        &self.operation_attribution.service_instance_id
    }

    pub fn installation_id(&self) -> &str {
        &self.operation_attribution.installation_id
    }

    /// Opaque identity for the bound Cortex store. The path is only used to
    /// derive an identity; it is never exposed on a health response.
    pub fn cortex_store_id(&self) -> String {
        let binding = self
            .db_path
            .as_deref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                format!(
                    "memory:{}",
                    self.operation_attribution.workspace_id.as_str()
                )
            });
        crate::digest::digest_str(&binding)
    }

    pub fn apply_lifecycle_event(
        &self,
        event: &MemoryLifecycleEventV1,
    ) -> Result<(), MemoryLifecycleError> {
        let required = [
            ("event_id", event.event_id.as_str()),
            ("subject_id", event.subject_id.as_str()),
            ("replacement_id", event.replacement_id.as_str()),
            ("scope_id", event.scope_id.as_str()),
            ("actor", event.actor.as_str()),
            ("authority", event.authority.as_str()),
            ("reason_ref", event.reason_ref.as_str()),
            ("origin_event_uid", event.origin_event_uid.as_str()),
        ];
        if let Some((field, _)) = required.iter().find(|(_, value)| value.trim().is_empty()) {
            return Err(MemoryLifecycleError::Invalid(format!(
                "{field} is required"
            )));
        }
        if event.effective_at_ms < 0 {
            return Err(MemoryLifecycleError::Invalid(
                "effective_at_ms must be an integer Unix timestamp in milliseconds".into(),
            ));
        }
        if event.subject_id == event.replacement_id {
            return Err(MemoryLifecycleError::SelfSupersession);
        }

        let meta = serde_json::to_string(event)
            .map_err(|error| MemoryLifecycleError::Invalid(format!("serialize event: {error}")))?;
        let mut conn = self.db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let existing: Option<(String, Option<String>, Option<String>, String)> = tx
            .query_row(
                "SELECT event_kind, memory_id, scope_id, meta
                 FROM memory_event_log WHERE event_uid=?1",
                rusqlite::params![&event.event_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        if let Some((kind, memory_id, scope_id, existing_meta)) = existing {
            if kind == "superseded"
                && memory_id.as_deref() == Some(event.subject_id.as_str())
                && scope_id.as_deref() == Some(event.scope_id.as_str())
                && existing_meta == meta
            {
                return Ok(());
            }
            return Err(MemoryLifecycleError::EventConflict(event.event_id.clone()));
        }

        let subject: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT scope_id, lifecycle_state, superseded_by FROM memories WHERE id=?1",
                rusqlite::params![&event.subject_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((subject_scope, subject_state, subject_successor)) = subject else {
            return Err(MemoryLifecycleError::MissingSubject(
                event.subject_id.clone(),
            ));
        };
        let replacement_scope: Option<String> = tx
            .query_row(
                "SELECT scope_id FROM memories WHERE id=?1",
                rusqlite::params![&event.replacement_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(replacement_scope) = replacement_scope else {
            return Err(MemoryLifecycleError::MissingReplacement(
                event.replacement_id.clone(),
            ));
        };
        if subject_scope != event.scope_id || replacement_scope != event.scope_id {
            return Err(MemoryLifecycleError::CrossScope);
        }
        if subject_state != "active" || subject_successor.is_some() {
            return Err(MemoryLifecycleError::SubjectNotActive);
        }

        let mut cursor = event.replacement_id.clone();
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(cursor.clone()) || cursor == event.subject_id {
                return Err(MemoryLifecycleError::Cycle);
            }
            let next: Option<Option<String>> = tx
                .query_row(
                    "SELECT superseded_by FROM memories WHERE id=?1",
                    rusqlite::params![&cursor],
                    |row| row.get(0),
                )
                .optional()?;
            match next {
                Some(Some(next)) => cursor = next,
                Some(None) => break,
                None => {
                    return Err(MemoryLifecycleError::Invalid(
                        "replacement chain contains a missing memory".into(),
                    ));
                }
            }
        }

        let updated = tx.execute(
            "UPDATE memories
             SET lifecycle_state='superseded', superseded_by=?1, effective_until_ms=?2
             WHERE id=?3 AND lifecycle_state='active' AND superseded_by IS NULL",
            rusqlite::params![
                &event.replacement_id,
                event.effective_at_ms,
                &event.subject_id,
            ],
        )?;
        if updated != 1 {
            return Err(MemoryLifecycleError::SubjectNotActive);
        }
        tx.execute(
            "INSERT INTO memory_event_log
             (ts, event_kind, memory_id, surface, scope_id, quantity, meta, event_uid,
              installation_id, client, artifact_id, identity_status)
             VALUES (?1, 'superseded', ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, 'observed')",
            rusqlite::params![
                crate::time::now_iso(),
                &event.subject_id,
                &event.actor,
                &event.scope_id,
                meta,
                &event.event_id,
                &self.operation_attribution.installation_id,
                &event.actor,
                stable_artifact_id(&event.subject_id),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn execute_lifecycle_operation(
        &self,
        request: &MemoryLifecycleOperationV1,
        actor: &VerifiedMemoryActor,
    ) -> Result<MemoryLifecycleReceiptV1, String> {
        if request.memory_id.trim().is_empty() || request.reason_ref.trim().is_empty() {
            return Err("memory_id and reason_ref are required".into());
        }
        if request
            .scope_id
            .as_deref()
            .is_some_and(|scope| scope.trim().is_empty())
        {
            return Err("scope_id cannot be empty".into());
        }
        let mut context = MemoryEventContext::new(&actor.origin)
            .with_session(&actor.session_id)
            .with_trace(&actor.trace_id);
        context.turn_id = Some(actor.trace_id.clone());
        let scope = request.scope_id.as_deref().unwrap_or("global");
        let expected = request.expected_content_sha256.as_deref();
        if let Some(expected) = expected {
            let actual: Option<String> = self
                .db
                .lock()
                .query_row(
                    "SELECT content_hash FROM memories WHERE id=?1",
                    rusqlite::params![&request.memory_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            if actual.as_deref() != Some(expected) {
                return Err("lifecycle hash guard failed".into());
            }
        }
        // Another one when the text of a create joins it.
        let mut memory_id = request.memory_id.clone();
        let (status, reversible) = match request.operation {
            MemoryLifecycleOperation::Supersede => {
                let replacement = request
                    .replacement_id
                    .as_deref()
                    .ok_or_else(|| "replacement_id is required for supersede".to_string())?;
                let event = MemoryLifecycleEventV1::superseded(
                    format!("lifecycle:{}:{}", actor.trace_id, request.memory_id),
                    &request.memory_id,
                    replacement,
                    scope,
                    crate::time::now_millis() as i64,
                    &actor.actor,
                    &actor.authority,
                    &request.reason_ref,
                    &actor.trace_id,
                );
                self.apply_lifecycle_event(&event)
                    .map_err(|e| e.to_string())?;
                ("superseded", true)
            }
            MemoryLifecycleOperation::Forget => {
                self.try_delete_observed(&request.memory_id, &context)?;
                ("forgotten", false)
            }
            MemoryLifecycleOperation::Restore => {
                if self.restore_quarantined(&request.memory_id)? {
                    ("restored", true)
                } else {
                    return Err("memory is not quarantined".into());
                }
            }
            MemoryLifecycleOperation::Review | MemoryLifecycleOperation::Explain => {
                if self
                    .db
                    .lock()
                    .query_row(
                        "SELECT 1 FROM memories WHERE id=?1 UNION ALL SELECT 1 FROM memory_quarantine WHERE id=?1 LIMIT 1",
                        rusqlite::params![&request.memory_id],
                        |_| Ok(()),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?
                    .is_none()
                {
                    return Err(format!("memory {:?} not found", request.memory_id));
                }
                (
                    if matches!(request.operation, MemoryLifecycleOperation::Explain) {
                        "explained"
                    } else {
                        "reviewed"
                    },
                    true,
                )
            }
            MemoryLifecycleOperation::Consolidate => {
                if !matches!(actor.authority.as_str(), "A1" | "A2") {
                    return Err("consolidation requires A1 or A2 authority".into());
                }
                ("consolidation_requested", true)
            }
            MemoryLifecycleOperation::Create | MemoryLifecycleOperation::Update => {
                let content = request
                    .content
                    .as_deref()
                    .ok_or_else(|| "content is required for create/update".to_string())?;
                let scope_id = request.scope_id.as_deref().unwrap_or("global");
                let tier = request.tier.unwrap_or(MemoryTier::Semantic);
                let id = request
                    .memory_id
                    .rsplit('/')
                    .next()
                    .unwrap_or(&request.memory_id);
                let own = format!("{}/{id}", crate::scope::normalize_scope(scope_id));
                memory_id = self.try_put_observed(id, content, scope_id, tier, &context)?;
                (
                    if memory_id != own {
                        "joined"
                    } else if matches!(request.operation, MemoryLifecycleOperation::Create) {
                        "created"
                    } else {
                        "updated"
                    },
                    true,
                )
            }
            MemoryLifecycleOperation::Quarantine => {
                let mut conn = self.db.lock();
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                crate::cortex_lifecycle::migrate_agent_sources(&tx).map_err(|e| e.to_string())?;
                let exists: Option<String> = tx
                    .query_row(
                        "SELECT id FROM memories WHERE id=?1",
                        rusqlite::params![&request.memory_id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                if exists.is_none() {
                    return Err(format!("memory {:?} not found", request.memory_id));
                }
                let now = crate::time::now_iso();
                tx.execute("INSERT INTO memory_quarantine (id,tier,content,keywords,score,created_at,updated_at,access_count,embedding_q,scope_id,inject_count,content_hash,embed_model,source_ids,authority,influence_class,lifecycle_state,effective_from_ms,effective_until_ms,expires_at_ms,review_after_ms,superseded_by,priority_class,confidence,confidence_basis,quarantined_at,reason,sensitivity,derivation,artifact_family,producer,record_type) SELECT id,tier,content,keywords,score,created_at,updated_at,access_count,embedding_q,scope_id,inject_count,content_hash,embed_model,source_ids,authority,influence_class,lifecycle_state,effective_from_ms,effective_until_ms,expires_at_ms,review_after_ms,superseded_by,priority_class,confidence,confidence_basis,?2,?3,?4,derivation,artifact_family,producer,record_type FROM memories WHERE id=?1 ON CONFLICT(id) DO UPDATE SET quarantined_at=excluded.quarantined_at,reason=excluded.reason,sensitivity=excluded.sensitivity,derivation=excluded.derivation", rusqlite::params![&request.memory_id, now, &request.reason_ref, classify_sensitivity(true)]).map_err(|e| e.to_string())?;
                purge_identified_vector(&tx, &request.memory_id)?;
                tx.execute(
                    "DELETE FROM memories WHERE id=?1",
                    rusqlite::params![&request.memory_id],
                )
                .map_err(|e| e.to_string())?;
                self.sync_fts5_projection_on(&tx, &request.memory_id)?;
                tx.commit().map_err(|e| e.to_string())?;
                self.registry
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&request.memory_id);
                ("quarantined", true)
            }
        };
        Ok(MemoryLifecycleReceiptV1 {
            schema: "membrane.memory-lifecycle-receipt.v1",
            operation: request.operation.clone(),
            memory_id,
            status: status.into(),
            reversible,
            actor: actor.actor.clone(),
            authority: actor.authority.clone(),
            origin: actor.origin.clone(),
            session_id: actor.session_id.clone(),
            trace_id: actor.trace_id.clone(),
            reason_ref: request.reason_ref.clone(),
        })
    }

    /// Protect retention for an approved memory. This never changes recall eligibility;
    /// optional rank treatment remains post-gate and policy-flagged.
    pub fn set_priority_class(
        &self,
        memory_id: &str,
        priority_class: &str,
        actor: &str,
        authority: &str,
        reason_ref: &str,
    ) -> Result<(), MemoryPriorityError> {
        if !matches!(priority_class, "normal" | "protected") {
            return Err(MemoryPriorityError::InvalidClass(priority_class.into()));
        }
        let authorized = actor == "human"
            || actor == "admin"
            || (actor == "adapt_manifest" && matches!(authority, "A1" | "A2"));
        if !authorized {
            return Err(MemoryPriorityError::Unauthorized(
                actor.into(),
                authority.into(),
            ));
        }
        if reason_ref.trim().is_empty() {
            return Err(MemoryPriorityError::MissingReason);
        }
        let mut conn = self.db.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE memories SET priority_class=?1 WHERE id=?2",
            rusqlite::params![priority_class, memory_id],
        )?;
        if changed != 1 {
            return Err(MemoryPriorityError::Missing(memory_id.into()));
        }
        tx.execute(
            "INSERT INTO memory_event_log
             (ts, event_kind, memory_id, surface, scope_id, quantity, meta, installation_id, client, artifact_id, identity_status)
             SELECT ?1, ?2, id, ?3, scope_id, 1, ?4, ?5, ?3, ?6, 'observed'
             FROM memories WHERE id=?7",
            rusqlite::params![
                crate::time::now_iso(),
                format!("priority_{priority_class}"),
                actor,
                serde_json::json!({"authority": authority, "reason_ref": reason_ref}).to_string(),
                &self.operation_attribution.installation_id,
                stable_artifact_id(memory_id),
                memory_id,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn health(&self) -> MemoryHealth {
        let last_persist_error = self
            .last_persist_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        MemoryHealth {
            ok: self.writes_enabled && last_persist_error.is_none(),
            embedder_dim: self.embedder.dim(),
            embedder_model: self.embedder.model_id(),
            embedder_fingerprint: self.embedder.pipeline_fingerprint().label,
            embedder_issue: self.embedder_issue.clone(),
            embedder_provider: self.embedder.execution_provider(),
            model: crate::resident_model::status(),
            writes_enabled: self.writes_enabled,
            last_persist_error,
        }
    }

    pub fn health_json(&self) -> serde_json::Value {
        let h = self.health();
        let query_embedding_cache = self
            .query_embedding_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .snapshot();
        serde_json::json!({
            "ok": h.ok,
            "embedder_dim": h.embedder_dim,
            "embedder_model": h.embedder_model,
            "embedder_fingerprint": h.embedder_fingerprint,
            "embedder_issue": h.embedder_issue,
            "model": h.model.to_json(),
            "embedder_provider": h.embedder_provider.as_ref().map(|p| p.to_json()),
            "provider_requested": h.embedder_provider.as_ref().map(|p| p.requested.clone()),
            "provider_used": h.embedder_provider.as_ref().map(|p| p.used.clone()),
            "dml_probe_ms": h.embedder_provider.as_ref().and_then(|p| p.dml_probe_ms),
            "cpu_probe_ms": h.embedder_provider.as_ref().and_then(|p| p.cpu_probe_ms),
            "writes_enabled": h.writes_enabled,
            "last_persist_error": h.last_persist_error,
            "query_embedding_cache": query_embedding_cache,
        })
    }

    fn persist_error(&self, err: String) -> String {
        self.set_last_persist_error(err.clone());
        err
    }

    fn flush_event_outbox(&self) -> Result<(), String> {
        self.db
            .flush_context_event_outbox()
            .map(|_| ())
            .map_err(|error| self.persist_error(format!("membrane event replay failed: {error}")))
    }

    fn set_last_persist_error(&self, err: String) {
        *self
            .last_persist_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(err);
    }

    fn clear_last_persist_error(&self) {
        *self
            .last_persist_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn metrics_json(&self) -> serde_json::Value {
        let mut out = match self.recall_metrics() {
            None => serde_json::json!({"recalls": 0, "note": "no recalls logged yet"}),
            Some(m) => serde_json::json!({
                "recalls": m.recalls, "hits": m.hits, "full_chars": m.full_chars,
                "injected_chars": m.injected_chars,
                "potential_chars_saved": m.chars_saved(),
                "potential_tokens_saved_est": m.tokens_saved(),
                "chars_saved": m.chars_saved(),
                "tokens_saved_est": m.tokens_saved(),
                "since": m.first_ts, "through": m.last_ts,
            }),
        };
        let (corpus, injected_distinct, fetched) = self.db.effectiveness_metrics();
        out["effectiveness"] = serde_json::json!({
            "corpus": corpus,
            "injected_distinct": injected_distinct,
            "fetched_after_inject": fetched,
            "rate": if injected_distinct > 0 {
                (fetched as f64 / injected_distinct as f64 * 1000.0).round() / 1000.0
            } else { 0.0 },
            "note": "rate is a LOWER BOUND (advisory) — pair with the relevance spot-check",
        });
        {
            let as_of_ms = crate::time::now_millis() as i64;
            let conn = self.db.lock();
            let total: i64 = conn
                .query_row("SELECT COUNT(*) FROM memories", [], |row| row.get(0))
                .unwrap_or(0);
            let state_count = |state: &str| -> i64 {
                conn.query_row(
                    "SELECT COUNT(*) FROM memories WHERE lifecycle_state=?1",
                    rusqlite::params![state],
                    |row| row.get(0),
                )
                .unwrap_or(0)
            };
            let future: i64 = conn.query_row("SELECT COUNT(*) FROM memories WHERE effective_from_ms IS NOT NULL AND effective_from_ms > ?1", rusqlite::params![as_of_ms], |row| row.get(0)).unwrap_or(0);
            let expired: i64 = conn.query_row("SELECT COUNT(*) FROM memories WHERE (effective_until_ms IS NOT NULL AND effective_until_ms <= ?1) OR (expires_at_ms IS NOT NULL AND expires_at_ms <= ?1)", rusqlite::params![as_of_ms], |row| row.get(0)).unwrap_or(0);
            let eligible = recall_eligible_ids_on(&conn, as_of_ms, false)
                .map(|rows| rows.len() as i64)
                .unwrap_or(0);
            out["lifecycle"] = serde_json::json!({
                "total": total, "eligible": eligible, "gated_out": total.saturating_sub(eligible),
                "active": state_count("active"), "future": future, "expired": expired,
                "superseded": state_count("superseded"), "retired": state_count("retired"),
                "invalidated": state_count("invalidated"), "draft": state_count("draft"),
            });
        }
        {
            let conn = self.db.lock();
            let (used, contradicted, advisory, distinct): (i64, i64, i64, i64) = conn
                .query_row(
                    "SELECT
                        COALESCE(SUM(CASE WHEN verified=1 AND outcome='used' THEN 1 ELSE 0 END),0),
                        COALESCE(SUM(CASE WHEN verified=1 AND outcome='contradicted' THEN 1 ELSE 0 END),0),
                        COALESCE(SUM(CASE WHEN verified=0 THEN 1 ELSE 0 END),0),
                        COUNT(DISTINCT candidate_id)
                     FROM context_feedback",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap_or((0, 0, 0, 0));
            let active_vetoes: i64 = conn
                .query_row(
                    "SELECT COUNT(DISTINCT f.candidate_id) \
                     FROM context_feedback f JOIN memories m ON m.id=f.candidate_id \
                     WHERE f.verified=1 AND f.outcome='contradicted' \
                       AND f.content_sha256=COALESCE(m.content_hash, '')",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            drop(conn);
            out["feedback"] = serde_json::json!({
                "verified_used": used,
                "verified_contradicted": contradicted,
                "advisory_total": advisory,
                "active_vetoes": active_vetoes,
                "distinct_candidates_with_feedback": distinct,
            });
        }
        {
            let conn = self.db.lock();
            let quarantine_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM memory_quarantine", [], |r| r.get(0))
                .unwrap_or(0);
            let link_edges: i64 = conn
                .query_row("SELECT COUNT(*) FROM links", [], |r| r.get(0))
                .unwrap_or(0);
            let dst_slugs = conn
                .prepare("SELECT DISTINCT dst_slug FROM links ORDER BY dst_slug LIMIT 10000")
                .and_then(|mut statement| {
                    statement
                        .query_map([], |row| row.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap_or_default();
            let recent_admitted = conn
                .prepare(
                    "SELECT admitted_hits FROM recall_log \
                     WHERE source='serve' AND query_chars>0 \
                       AND traffic_class='production' ORDER BY id DESC LIMIT 1000",
                )
                .and_then(|mut statement| {
                    statement
                        .query_map([], |row| row.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap_or_default();
            drop(conn);
            let active_ids = self
                .registry
                .read()
                .unwrap_or_else(|error| error.into_inner())
                .all()
                .iter()
                .map(|entry| entry.id.clone())
                .collect::<std::collections::HashSet<_>>();
            let active_leaf_slugs = active_ids
                .iter()
                .filter_map(|id| id.rsplit('/').next())
                .collect::<std::collections::HashSet<_>>();
            let resolvable_link_targets = dst_slugs
                .iter()
                .filter(|slug| {
                    active_ids.contains(*slug) || active_leaf_slugs.contains(slug.as_str())
                })
                .count() as i64;
            let mut link_inclusions = 0u64;
            let mut recalls_with_links = 0u64;
            for encoded in recent_admitted {
                let count = serde_json::from_str::<serde_json::Value>(&encoded)
                    .ok()
                    .and_then(|value| value.as_array().cloned())
                    .map(|hits| {
                        hits.iter()
                            .filter(|hit| {
                                hit.get("origin").and_then(|value| value.as_str()) == Some("link")
                            })
                            .count() as u64
                    })
                    .unwrap_or(0);
                if count > 0 {
                    recalls_with_links += 1;
                    link_inclusions += count;
                }
            }
            out["governance"] = serde_json::json!({
                "quarantined": quarantine_count,
                "contextual_enrichment": {
                    "status": "not_promoted",
                    "coverage": 0,
                    "reason": "production_corpus_eval_exceeded_runtime_bound"
                }
            });
            out["graph_recall"] = serde_json::json!({
                "edges": link_edges,
                "resolvable_targets": resolvable_link_targets,
                "link_inclusions": link_inclusions,
                "recalls_with_links": recalls_with_links,
                "delivery_window_recalls": 1000,
                "depth": 1,
                "lane_fraction_max": 0.2,
                "lane_slots_max": 8,
                "multi_hop": "not_promoted"
            });
        }
        let client_counts = self.db.client_recall_counts();
        let visibility_counts: std::collections::BTreeMap<String, u64> = {
            let conn = self.db.lock();
            conn.prepare(
                "SELECT client_visibility, COUNT(*) FROM recall_log \
                 WHERE source = 'serve' AND query_chars > 0 \
                   AND traffic_class = 'production' GROUP BY client_visibility",
            )
            .and_then(|mut st| {
                st.query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64))
                })
                .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default()
        };
        let aq = self.db.attribution_quality();
        out["attribution"] = serde_json::json!({
            "client_counts": client_counts
                .into_iter()
                .map(|(c, n)| serde_json::json!({"client": c, "count": n}))
                .collect::<Vec<_>>(),
            "visibility_counts": visibility_counts
                .into_iter()
                .map(|(v, n)| serde_json::json!({"visibility": v, "count": n}))
                .collect::<Vec<_>>(),
            "quality": {
                "attributed_meaningful": aq.attributed_meaningful,
                "unknown_total_raw": aq.unknown_total_raw,
                "unknown_legacy_no_preview": aq.unknown_legacy_no_preview,
                "unknown_empty_query": aq.unknown_empty_query,
                "unknown_current_meaningful": aq.unknown_current_meaningful,
                "unknown_current_no_metadata": aq.unknown_current_no_metadata,
                "unknown_first_ts": aq.unknown_first_ts,
                "unknown_last_ts": aq.unknown_last_ts,
                "note": "primary recall/client metrics exclude source!=serve and query_chars=0; unknown_legacy_no_preview rows predate attribution/query_preview"
            }
        });
        out
    }

    fn replay_memory_batch_on(
        conn: &rusqlite::Connection,
        batch_id: &str,
        request_sha256: &str,
    ) -> Result<Option<MemoryBatchReceipt>, MemoryBatchError> {
        let existing: Option<(String, i64)> = conn
            .query_row(
                "SELECT request_sha256, item_count FROM memory_batch_receipt WHERE batch_id=?1",
                rusqlite::params![batch_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
        let Some((existing_sha256, item_count)) = existing else {
            return Ok(None);
        };
        if existing_sha256 != request_sha256 {
            return Err(MemoryBatchError::Conflict);
        }
        let mut statement = conn
            .prepare(
                "SELECT item_id, memory_id, artifact_family, producer, record_type
                   FROM memory_batch_item_receipt WHERE batch_id=?1 ORDER BY ordinal",
            )
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
        let receipts: Vec<MemoryBatchItemReceipt> = statement
            .query_map(rusqlite::params![batch_id], |row| {
                Ok(MemoryBatchItemReceipt {
                    item_id: row.get(0)?,
                    memory_id: row.get(1)?,
                    status: "duplicate".into(),
                    artifact_family: row.get(2)?,
                    producer: row.get(3)?,
                    record_type: row.get(4)?,
                })
            })
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
        if item_count < 0 || receipts.len() != item_count as usize {
            return Err(MemoryBatchError::Persist(
                "stored batch receipt is incomplete".into(),
            ));
        }
        Ok(Some(MemoryBatchReceipt {
            batch_id: batch_id.to_string(),
            inserted: 0,
            duplicates: receipts.len(),
            complete: true,
            receipts,
        }))
    }

    pub fn try_put_batch(
        &self,
        request: &MemoryBatchRequest,
    ) -> Result<MemoryBatchReceipt, MemoryBatchError> {
        if request.items.iter().any(claims_reserved_adapt_authority) {
            return Err(MemoryBatchError::Invalid(
                "reserved Adapt authority requires a verified native admission path".into(),
            ));
        }
        if request
            .items
            .iter()
            .any(|item| crate::memory_provenance::is_reserved_producer(&item.producer))
        {
            return Err(MemoryBatchError::Invalid(
                "the producer namespace `push:` is reserved for memory push".into(),
            ));
        }
        self.try_put_batch_inner(request, None)
    }

    pub(crate) fn try_put_verified_adapt_taste_manifest(
        &self,
        manifest: &rightkit_adapt::manifest::PreferenceManifestV1,
        trust: Option<&rightkit_adapt::proposal::SemanticAdjudicatorTrustStoreV1>,
    ) -> Result<MemoryBatchReceipt, MemoryBatchError> {
        if manifest.installation_id != self.installation_id() {
            return Err(MemoryBatchError::Invalid(format!(
                "verified Adapt Taste installation mismatch: expected {}, got {}",
                self.installation_id(),
                manifest.installation_id
            )));
        }
        rightkit_adapt::proposal::verify_final_manifest_adjudication_or_local(manifest, trust)
            .map_err(|error| {
                MemoryBatchError::Invalid(format!(
                    "verified Adapt Taste adjudication is invalid: {error}"
                ))
            })?;
        let accepted = rightkit_adapt::manifest::apply_plan(manifest)
            .map_err(|error| MemoryBatchError::Invalid(error.to_string()))?
            .into_iter()
            .collect::<HashSet<_>>();
        let items = manifest
            .records
            .iter()
            .filter(|record| accepted.contains(&record.id))
            .map(|record| {
                let sealed = rightkit_adapt::manifest::verify_manifest_record_seal(
                    record,
                    &manifest.canonical_pool_sha256,
                )
                .map_err(|error| {
                    MemoryBatchError::Invalid(format!(
                        "verified Adapt Taste record {} is invalid: {error}",
                        record.id
                    ))
                })?;
                Ok(MemoryBatchItem {
                    item_id: record.id.clone(),
                    name: record.id.clone(),
                    content: serde_json::to_string(record).map_err(|error| {
                        MemoryBatchError::Invalid(format!(
                            "verified Adapt Taste record {} cannot serialize: {error}",
                            record.id
                        ))
                    })?,
                    scope: record.scope.clone(),
                    tier: "Semantic".into(),
                    artifact_family: "adapt".into(),
                    producer: "adapt_native".into(),
                    record_type: "taste_preference".into(),
                    client: "membrane_adapt".into(),
                    session_id: manifest.batch_id.clone(),
                    turn_id: String::new(),
                    trace_id: manifest.manifest_sha256.clone(),
                    source_ids: record.source_ids.clone(),
                    lifecycle: MemoryLifecycleInputV1 {
                        authority: Some(taste_authority(sealed.authority_tier).into()),
                        influence_class: Some(taste_influence(sealed.influence_class).into()),
                        confidence: Some(record.confidence),
                        confidence_basis: Some("adapt_semantic_validation".into()),
                        ..Default::default()
                    },
                })
            })
            .collect::<Result<Vec<_>, MemoryBatchError>>()?;
        if items.is_empty() {
            if !self.writes_enabled {
                return Err(MemoryBatchError::Persist(
                    self.embedder_issue.clone().unwrap_or_else(|| {
                        "memory writes disabled because the configured embedder is unavailable"
                            .into()
                    }),
                ));
            }
            let request_sha256 = rightkit_adapt::canonical::sha256_canonical(&serde_json::json!({
                "batch_id": &manifest.batch_id,
                "manifest_sha256": &manifest.manifest_sha256,
                "canonical_pool_sha256": &manifest.canonical_pool_sha256,
            }));
            let updated_at = crate::time::now_iso();
            let mut conn = self.db.lock();
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            if let Some(receipt) =
                Self::replay_memory_batch_on(&tx, &manifest.batch_id, &request_sha256)?
            {
                return Ok(receipt);
            }
            let current = self
                .taste_gate1_review_context_excluding_on(&tx, &BTreeMap::new())
                .map_err(MemoryBatchError::Persist)?;
            if current.canonical_pool_sha256() != manifest.canonical_pool_sha256 {
                return Err(MemoryBatchError::Invalid(format!(
                    "Taste canonical pool changed since review: expected {}, current {}",
                    manifest.canonical_pool_sha256,
                    current.canonical_pool_sha256()
                )));
            }
            tx.execute(
                "INSERT INTO memory_batch_receipt (batch_id, request_sha256, item_count, created_at)
                 VALUES (?1, ?2, 0, ?3)",
                rusqlite::params![&manifest.batch_id, request_sha256, updated_at],
            )
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            tx.commit()
                .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            return Ok(MemoryBatchReceipt {
                batch_id: manifest.batch_id.clone(),
                inserted: 0,
                duplicates: 0,
                complete: true,
                receipts: Vec::new(),
            });
        }
        let excluded_record_payloads = manifest
            .records
            .iter()
            .filter(|record| accepted.contains(&record.id))
            .map(|record| (record.id.clone(), record.payload_sha256.clone()))
            .collect();
        self.try_put_batch_inner(
            &MemoryBatchRequest {
                batch_id: manifest.batch_id.clone(),
                items,
            },
            Some(&TasteCanonicalPoolGuard {
                expected_sha256: manifest.canonical_pool_sha256.clone(),
                excluded_record_payloads,
            }),
        )
    }

    pub(crate) fn try_put_verified_adapt_insights(
        &self,
        issues: &[rightkit_adapt::insights::sealed_issue::SealedInsightIssueV1],
    ) -> Result<MemoryBatchReceipt, MemoryBatchError> {
        if issues.is_empty() {
            return Err(MemoryBatchError::Invalid(
                "verified Adapt Insights batch is empty".into(),
            ));
        }
        let mut ids = Vec::with_capacity(issues.len());
        for issue in issues {
            issue.verify().map_err(|error| {
                MemoryBatchError::Invalid(format!(
                    "verified Adapt Insight {} is invalid: {error:?}",
                    issue.issue_id
                ))
            })?;
            if issue.schema_version != rightkit_adapt::insights::sealed_issue::SEALED_ISSUE_SCHEMA
                || issue.contract != "InsightIssueV1"
                || issue.payload.record_kind != "insight_issue"
                || issue.payload.authority_class != "reference"
                || issue.payload.influence_class != "diagnostic_reference"
                || issue.state.receipts.is_empty()
            {
                return Err(MemoryBatchError::Invalid(format!(
                    "verified Adapt Insight {} claims non-reference authority",
                    issue.issue_id
                )));
            }
            ids.push(issue.issue_id.clone());
        }
        ids.sort();
        ids.dedup();
        if ids.len() != issues.len() {
            return Err(MemoryBatchError::Invalid(
                "duplicate verified Adapt Insight issue id".into(),
            ));
        }
        let batch_material = serde_json::to_value(&ids).map_err(|error| {
            MemoryBatchError::Invalid(format!("Insight ids serialize: {error}"))
        })?;
        let batch_id = format!(
            "{ADAPT_INSIGHTS_BATCH_PREFIX}{}",
            rightkit_adapt::canonical::sha256_canonical(&batch_material)
        );
        let items = issues
            .iter()
            .map(|issue| -> Result<MemoryBatchItem, MemoryBatchError> {
                let content = serde_json::to_string(issue).map_err(|error| {
                    MemoryBatchError::Invalid(format!("sealed Insight serializes: {error}"))
                })?;
                Ok(MemoryBatchItem {
                    item_id: issue.issue_id.clone(),
                    name: issue.issue_id.clone(),
                    content,
                    scope: issue
                        .payload
                        .applicability
                        .get("repos")
                        .and_then(|values| values.first())
                        .cloned()
                        .unwrap_or_else(|| "global".into()),
                    tier: "Semantic".into(),
                    artifact_family: "adapt".into(),
                    producer: "adapt_native".into(),
                    record_type: "insight_issue".into(),
                    client: "membrane_adapt".into(),
                    session_id: batch_id.clone(),
                    turn_id: String::new(),
                    trace_id: issue.payload_sha256.clone(),
                    source_ids: issue
                        .payload
                        .episode_refs
                        .iter()
                        .map(|reference| reference.episode_id.clone())
                        .collect(),
                    lifecycle: MemoryLifecycleInputV1 {
                        authority: Some("A5".into()),
                        influence_class: Some("reference".into()),
                        confidence: Some(issue.payload.confidence),
                        confidence_basis: Some(issue.payload.evidence_quality.as_str().into()),
                        ..Default::default()
                    },
                })
            })
            .collect::<Result<Vec<_>, MemoryBatchError>>()?;
        self.try_put_batch_inner(&MemoryBatchRequest { batch_id, items }, None)
    }

    fn try_put_batch_inner(
        &self,
        request: &MemoryBatchRequest,
        taste_pool_guard: Option<&TasteCanonicalPoolGuard>,
    ) -> Result<MemoryBatchReceipt, MemoryBatchError> {
        if !self.writes_enabled {
            return Err(MemoryBatchError::Persist(
                self.embedder_issue.clone().unwrap_or_else(|| {
                    "memory writes disabled because the configured embedder is unavailable".into()
                }),
            ));
        }
        if !valid_opaque_id(&request.batch_id, 128) {
            return Err(MemoryBatchError::Invalid("invalid batch_id".into()));
        }
        if request.items.is_empty() || request.items.len() > MAX_MEMORY_BATCH_ITEMS {
            return Err(MemoryBatchError::Invalid(format!(
                "items must contain 1..={MAX_MEMORY_BATCH_ITEMS} entries"
            )));
        }
        let mut item_ids = HashSet::new();
        let mut memory_ids = HashSet::new();
        for item in &request.items {
            if !valid_opaque_id(&item.item_id, 160) || !item_ids.insert(item.item_id.clone()) {
                return Err(MemoryBatchError::Invalid(
                    "item_id is invalid or duplicated".into(),
                ));
            }
            if !valid_opaque_id(&item.name, 160)
                || item.content.trim().is_empty()
                || item.content.chars().count() > MAX_MEMORY_BATCH_CONTENT_CHARS
            {
                return Err(MemoryBatchError::Invalid(
                    "name or content is invalid".into(),
                ));
            }
            let scope = crate::scope::normalize_scope(&item.scope);
            crate::scope::validate_write_scope(&item.scope).map_err(MemoryBatchError::Invalid)?;
            if !valid_opaque_id(&scope, 160) || !memory_ids.insert(format!("{scope}/{}", item.name))
            {
                return Err(MemoryBatchError::Invalid(
                    "scope/name memory identity is invalid or duplicated".into(),
                ));
            }
            memory_batch_tier(&item.tier)?;
            if !crate::context_telemetry::registered_artifact_family(&item.artifact_family)
                || !valid_registry_token(&item.producer)
                || !valid_registry_token(&item.record_type)
                || !valid_registry_token(&item.client)
                || !valid_opaque_id(&item.session_id, 160)
                || !valid_opaque_id(&item.trace_id, 160)
            {
                return Err(MemoryBatchError::Invalid(
                    "item attribution is invalid or incomplete".into(),
                ));
            }
            if item.source_ids.len() > 256
                || item
                    .source_ids
                    .iter()
                    .any(|value| !valid_opaque_id(value, 240))
                || item.source_ids.iter().collect::<HashSet<_>>().len() != item.source_ids.len()
            {
                return Err(MemoryBatchError::Invalid(
                    "item source_ids are invalid or duplicated".into(),
                ));
            }
            item.lifecycle
                .validate()
                .map_err(MemoryBatchError::Invalid)?;
        }
        let request_sha256 = memory_batch_request_hash(request)?;
        {
            let conn = self.db.lock();
            if let Some(receipt) =
                Self::replay_memory_batch_on(&conn, &request.batch_id, &request_sha256)?
            {
                return Ok(receipt);
            }
        }

        let contents: Vec<&str> = request
            .items
            .iter()
            .map(|item| item.content.as_str())
            .collect();
        let embeddings = self
            .embed_for_write_batch(&contents)
            .map_err(MemoryBatchError::Persist)?;
        let updated_at = crate::time::now_iso();
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
        if let Some(receipt) =
            Self::replay_memory_batch_on(&tx, &request.batch_id, &request_sha256)?
        {
            return Ok(receipt);
        }
        if let Some(guard) = taste_pool_guard {
            let current = self
                .taste_gate1_review_context_excluding_on(&tx, &guard.excluded_record_payloads)
                .map_err(MemoryBatchError::Persist)?;
            if current.canonical_pool_sha256() != guard.expected_sha256 {
                return Err(MemoryBatchError::Invalid(format!(
                    "Taste canonical pool changed since review: expected {}, current {}",
                    guard.expected_sha256,
                    current.canonical_pool_sha256()
                )));
            }
        }
        tx.execute(
            "INSERT INTO memory_batch_receipt (batch_id, request_sha256, item_count, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                request.batch_id,
                request_sha256,
                request.items.len() as i64,
                updated_at,
            ],
        )
        .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;

        let mut entries = Vec::with_capacity(request.items.len());
        let mut receipts = Vec::with_capacity(request.items.len());
        for (ordinal, (item, embedding)) in request.items.iter().zip(embeddings).enumerate() {
            let scope = crate::scope::normalize_scope(&item.scope);
            let memory_id = format!("{scope}/{}", item.name);
            let existing: Option<(i64, String)> = tx
                .query_row(
                    "SELECT access_count, created_at FROM memories WHERE id=?1",
                    rusqlite::params![memory_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            let disposition = if existing.is_some() {
                "updated"
            } else {
                "inserted"
            };
            let entry = MemoryEntry {
                id: memory_id.clone(),
                tier: memory_batch_tier(&item.tier)?,
                embedding: Some(embedding),
                content: item.content.clone(),
                keywords: keywords_of(&format!("{} {}", item.name, item.content)),
                score: 0.6,
                created_at: existing
                    .as_ref()
                    .map(|(_, created_at)| created_at.clone())
                    .unwrap_or_else(|| updated_at.clone()),
                access_count: existing.map(|(count, _)| count as u32).unwrap_or(0),
                scope_id: scope,
            };
            let metadata = MemoryRecordMetadata {
                artifact_family: item.artifact_family.clone(),
                producer: item.producer.clone(),
                record_type: item.record_type.clone(),
            };
            self.persist_entry_with_record_lifecycle_on(
                &tx,
                &entry,
                &updated_at,
                &item.source_ids,
                &metadata,
                &item.lifecycle,
            )
            .map_err(MemoryBatchError::Persist)?;
            let context = MemoryEventContext::new(&item.client)
                .with_session(&item.session_id)
                .with_trace(&item.trace_id);
            self.apply_lifecycle_input_on(&tx, &entry, &item.lifecycle, &context)
                .map_err(MemoryBatchError::Persist)?;
            if item.record_type == "insight_issue" {
                self.supersede_family_named_insight_on(&tx, &entry, item, &context)
                    .map_err(MemoryBatchError::Persist)?;
            }
            log_memory_event(
                &self.operation_attribution,
                &tx,
                MemoryEvent {
                    kind: if disposition == "updated" {
                        "update"
                    } else {
                        "put"
                    },
                    memory_id: Some(&entry.id),
                    scope_id: Some(&entry.scope_id),
                    context: &context,
                    quantity: 1,
                    metadata: Some(&metadata),
                },
            )
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            let item_sha256 = memory_batch_item_hash(item)?;
            tx.execute(
                "INSERT INTO memory_batch_item_receipt
                     (batch_id, ordinal, item_id, memory_id, disposition, item_sha256,
                      artifact_family, producer, record_type)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![
                    request.batch_id,
                    ordinal as i64,
                    item.item_id,
                    memory_id,
                    disposition,
                    item_sha256,
                    item.artifact_family,
                    item.producer,
                    item.record_type,
                ],
            )
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
            receipts.push(MemoryBatchItemReceipt {
                item_id: item.item_id.clone(),
                memory_id,
                status: disposition.into(),
                artifact_family: item.artifact_family.clone(),
                producer: item.producer.clone(),
                record_type: item.record_type.clone(),
            });
            entries.push(entry);
        }
        tx.commit()
            .map_err(|e| MemoryBatchError::Persist(e.to_string()))?;
        drop(conn);
        self.flush_event_outbox()
            .map_err(MemoryBatchError::Persist)?;
        let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
        for entry in entries {
            registry.insert(entry);
        }
        drop(registry);
        self.clear_last_persist_error();
        Ok(MemoryBatchReceipt {
            batch_id: request.batch_id.clone(),
            inserted: receipts.len(),
            duplicates: 0,
            complete: true,
            receipts,
        })
    }

    pub fn try_put(
        &self,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
    ) -> Result<String, String> {
        self.try_put_observed(name, content, scope, tier, &MemoryEventContext::default())
    }

    pub fn try_put_observed(
        &self,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
        context: &MemoryEventContext,
    ) -> Result<String, String> {
        self.try_put_with_metadata_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            &crate::time::now_iso(),
            &[],
            context,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn try_put_attributed_observed(
        &self,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
        artifact_family: &str,
        producer: &str,
        record_type: &str,
        context: &MemoryEventContext,
    ) -> Result<String, String> {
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
    #[allow(clippy::too_many_arguments)]
    pub fn try_put_document_projection(
        &self,
        document_id: &str,
        content: &str,
        scope: &str,
        source_ref: &str,
        source_hash: &str,
        source_revision: &str,
        context: &MemoryEventContext,
    ) -> Result<String, String> {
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

    pub fn try_put_attributed_lifecycle_observed(
        &self,
        record: PutRecord<'_>,
        artifact_family: &str,
        producer: &str,
        record_type: &str,
        context: &MemoryEventContext,
        lifecycle: &MemoryLifecycleInputV1,
    ) -> Result<String, String> {
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        if !crate::context_telemetry::registered_artifact_family(artifact_family)
            || !valid_registry_token(producer)
            || !valid_registry_token(record_type)
        {
            return Err("memory write attribution is invalid or unregistered".into());
        }
        if crate::memory_provenance::is_reserved_producer(producer) {
            return Err(
                "memory write attribution: the producer namespace `push:` is reserved for memory push"
                    .into(),
            );
        }
        self.try_put_with_record_metadata_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            &crate::time::now_iso(),
            &[],
            Some(MemoryRecordMetadata {
                artifact_family: artifact_family.into(),
                producer: producer.into(),
                record_type: record_type.into(),
            }),
            context,
            lifecycle,
        )
    }

    pub fn try_put_with_metadata(
        &self,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
        updated_at: &str,
        source_ids: &[String],
    ) -> Result<String, String> {
        self.try_put_with_metadata_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            updated_at,
            source_ids,
            &MemoryEventContext::default(),
        )
    }

    pub fn try_put_with_metadata_observed(
        &self,
        record: PutRecord<'_>,
        updated_at: &str,
        source_ids: &[String],
        context: &MemoryEventContext,
    ) -> Result<String, String> {
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        self.try_put_with_record_metadata_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            updated_at,
            source_ids,
            None,
            context,
            &MemoryLifecycleInputV1::default(),
        )
    }

    fn try_put_with_record_metadata_observed(
        &self,
        record: PutRecord<'_>,
        updated_at: &str,
        source_ids: &[String],
        supplied_metadata: Option<MemoryRecordMetadata>,
        context: &MemoryEventContext,
        lifecycle: &MemoryLifecycleInputV1,
    ) -> Result<String, String> {
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        legacy_put_result(self.try_admit_with_record_metadata_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            Provenance {
                updated_at,
                source_ids,
            },
            supplied_metadata,
            context,
            lifecycle,
            &[],
        )?)
    }

    pub(crate) fn try_put_attributed_lifecycle_keywords_observed(
        &self,
        record: PutRecord<'_>,
        origin: RecordOrigin<'_>,
        context: &MemoryEventContext,
        lifecycle: &MemoryLifecycleInputV1,
        extra_keywords: &[String],
        pending_source: Option<PendingAgentSourceRow<'_>>,
    ) -> Result<String, String> {
        let RecordOrigin {
            artifact_family,
            producer,
            record_type,
        } = origin;
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        if !crate::context_telemetry::registered_artifact_family(artifact_family)
            || !valid_registry_token(producer)
            || !valid_registry_token(record_type)
        {
            return Err("memory write attribution is invalid or unregistered".into());
        }
        if crate::memory_provenance::is_reserved_producer(producer) && pending_source.is_none() {
            return Err(
                "memory write attribution: the producer namespace `push:` is reserved for memory push"
                    .into(),
            );
        }
        let admit_metadata = MemoryRecordMetadata {
            artifact_family: artifact_family.into(),
            producer: producer.into(),
            record_type: record_type.into(),
        };
        legacy_put_result(self.try_admit_idempotent_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            &crate::time::now_iso(),
            &[],
            context,
            lifecycle,
            AdmitOptions {
                supplied_metadata: Some(&admit_metadata),
                extra_keywords,
                pending_source,
                ..AdmitOptions::default()
            },
        )?)
    }

    fn try_admit_with_record_metadata_observed(
        &self,
        record: PutRecord<'_>,
        provenance: Provenance<'_>,
        supplied_metadata: Option<MemoryRecordMetadata>,
        context: &MemoryEventContext,
        lifecycle: &MemoryLifecycleInputV1,
        extra_keywords: &[String],
    ) -> Result<AdmissionDispositionV1, String> {
        let Provenance {
            updated_at,
            source_ids,
        } = provenance;
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        self.try_admit_idempotent_observed(
            PutRecord {
                name,
                content,
                scope,
                tier,
            },
            updated_at,
            source_ids,
            context,
            lifecycle,
            AdmitOptions {
                supplied_metadata: supplied_metadata.as_ref(),
                extra_keywords,
                ..AdmitOptions::default()
            },
        )
    }

    fn try_admit_idempotent_observed(
        &self,
        record: PutRecord<'_>,
        updated_at: &str,
        source_ids: &[String],
        context: &MemoryEventContext,
        lifecycle: &MemoryLifecycleInputV1,
        options: AdmitOptions<'_>,
    ) -> Result<AdmissionDispositionV1, String> {
        let AdmitOptions {
            supplied_metadata,
            admission_receipt,
            extra_keywords,
            pending_source,
            reviewed,
        } = options;
        let supplied_metadata = supplied_metadata.cloned();
        let PutRecord {
            name,
            content,
            scope,
            tier,
        } = record;
        if updated_at.trim().is_empty() {
            return Err("updated_at is required".into());
        }
        if let Some((key, hash)) = admission_receipt {
            if let Some(disposition) = self.reviewed_admission_disposition(key, hash)? {
                return Ok(disposition);
            }
        }
        if !self.writes_enabled {
            return Err(self.persist_error(
                self.embedder_issue
                    .clone()
                    .unwrap_or_else(|| "memory writes disabled: embedder unavailable".into()),
            ));
        }
        let scope = crate::scope::normalize_scope(scope);
        let id = format!("{scope}/{name}");
        let mut entry_keywords = keywords_of(&format!("{name} {content}"));
        for keyword in extra_keywords {
            if !entry_keywords.iter().any(|existing| existing == keyword) {
                entry_keywords.push(keyword.clone());
            }
        }
        // Before any path that stores the text: a conflict goes to quarantine
        // without reaching the persist step.
        refuse_secret_material(content, &entry_keywords)?;
        let embedding = self.embed_for_write(content)?;
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| self.persist_error(format!("memory transaction failed: {e}")))?;
        if let Some((key, expected_hash)) = admission_receipt {
            let previous: Option<(String, String)> = tx
                .query_row(
                    "SELECT payload_hash,disposition_json FROM cortex_admission_receipts_v1 WHERE request_id=?1",
                    [key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|error| self.persist_error(error.to_string()))?;
            if let Some((hash, disposition)) = previous {
                if hash != expected_hash {
                    return Err("proposal admission identity conflict".into());
                }
                return serde_json::from_str(&disposition)
                    .map_err(|error| self.persist_error(error.to_string()));
            }
        }
        let persist_admission_receipt =
            |disposition: &AdmissionDispositionV1| -> Result<(), String> {
                if let Some((key, hash)) = admission_receipt {
                    let encoded =
                        serde_json::to_string(disposition).map_err(|error| error.to_string())?;
                    tx.execute(
                        "INSERT INTO cortex_admission_receipts_v1 VALUES(?1,?2,?3)",
                        rusqlite::params![key, hash, encoded],
                    )
                    .map_err(|error| self.persist_error(error.to_string()))?;
                }
                Ok(())
            };
        let existing = {
            tx.query_row(
                "SELECT access_count, created_at, artifact_family, producer, record_type
                   FROM memories WHERE id = ?1",
                rusqlite::params![id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        MemoryRecordMetadata {
                            artifact_family: r.get(2)?,
                            producer: r.get(3)?,
                            record_type: r.get(4)?,
                        },
                    ))
                },
            )
            .optional()
            .map_err(|e| self.persist_error(format!("memory counter load failed for {id}: {e}")))?
        };
        let event_kind = if existing.is_some() { "update" } else { "put" };
        let access = existing.as_ref().map(|(count, _, _)| *count).unwrap_or(0);
        let created_at = existing
            .as_ref()
            .map(|(_, created_at, _)| created_at.clone())
            .unwrap_or_else(crate::time::now_iso);
        let metadata = supplied_metadata.unwrap_or_else(|| {
            existing
                .clone()
                .map(|(_, _, metadata)| metadata)
                .unwrap_or_default()
        });
        if existing.is_none() {
            // The memory this one replaces is no reason to hold it back.
            let replaced = lifecycle.supersedes.as_deref();
            let near_duplicate =
                Self::admission_near_duplicate_scan(&tx, &scope, &id, replaced, content)
                    .and_then(|lexical| {
                        if lexical.is_some() {
                            Ok(lexical)
                        } else {
                            self.admission_semantic_duplicate_scan(
                                &tx,
                                &scope,
                                &id,
                                replaced,
                                content,
                                Some(&embedding),
                            )
                        }
                    })
                    .map_err(|error| self.persist_error(error))?;
            if let Some(hit) = near_duplicate.filter(|_| !reviewed) {
                if hit.is_duplicate() {
                    let existing_projection: Option<(String, String)> = tx
                        .query_row(
                            "SELECT source_ids, keywords FROM memories WHERE id = ?1",
                            rusqlite::params![hit.existing_id],
                            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                        )
                        .optional()
                        .map_err(|e| {
                            self.persist_error(format!(
                                "admission dedup source lookup failed for {}: {e}",
                                hit.existing_id
                            ))
                        })?;
                    let existing_source_ids: Vec<String> = existing_projection
                        .as_ref()
                        .and_then(|(raw, _)| serde_json::from_str::<Vec<String>>(raw).ok())
                        .unwrap_or_default();
                    let mut union_keywords: Vec<String> = existing_projection
                        .as_ref()
                        .and_then(|(_, raw)| serde_json::from_str::<Vec<String>>(raw).ok())
                        .unwrap_or_default();
                    let mut union = existing_source_ids;
                    let mut added_new = false;
                    for source_id in source_ids {
                        if !union.iter().any(|existing_id| existing_id == source_id) {
                            union.push(source_id.clone());
                            added_new = true;
                        }
                    }
                    for keyword in extra_keywords {
                        if !union_keywords.iter().any(|existing| existing == keyword) {
                            union_keywords.push(keyword.clone());
                            added_new = true;
                        }
                    }
                    if added_new {
                        let union_json = serde_json::to_string(&union).map_err(|e| {
                            self.persist_error(format!("source_ids serialize failed: {e}"))
                        })?;
                        let union_keywords_json =
                            serde_json::to_string(&union_keywords).map_err(|e| {
                                self.persist_error(format!("keywords serialize failed: {e}"))
                            })?;
                        let now = crate::time::now_iso();
                        tx.execute(
                            "UPDATE memories SET source_ids = ?2, keywords = ?3, updated_at = ?4 WHERE id = ?1",
                            rusqlite::params![hit.existing_id, union_json, union_keywords_json, now],
                        )
                        .map_err(|e| {
                            self.persist_error(format!("admission metadata union failed: {e}"))
                        })?;
                        log_memory_event_with_meta(
                            &self.operation_attribution,
                            &tx,
                            MemoryEvent {
                                kind: "admission_update_metadata_only",
                                memory_id: Some(&hit.existing_id),
                                scope_id: Some(&scope),
                                context,
                                quantity: 1,
                                metadata: Some(&metadata),
                            },
                            Some(serde_json::json!({
                                "disposition": "update_metadata_only",
                                "existing_id": hit.existing_id,
                                "similarity": hit.similarity,
                                "exact": hit.exact,
                                "added_source_ids": source_ids,
                                "added_keywords": extra_keywords,
                            })),
                        )
                        .map_err(|e| {
                            self.persist_error(format!("memory admission event failed: {e}"))
                        })?;
                        if let Some(pending) = pending_source {
                            crate::cortex_lifecycle::insert_agent_memory_source_pending_on(
                                &tx,
                                &hit.existing_id,
                                pending,
                            )
                            .map_err(|e| {
                                self.persist_error(format!(
                                    "agent source admission failed for {}: {e}",
                                    hit.existing_id
                                ))
                            })?;
                        }
                        persist_admission_receipt(&AdmissionDispositionV1::UpdateMetadataOnly {
                            existing_id: hit.existing_id.clone(),
                        })?;
                        tx.commit().map_err(|e| {
                            self.persist_error(format!("memory commit failed: {e}"))
                        })?;
                        drop(conn);
                        self.flush_event_outbox()?;
                        self.clear_last_persist_error();
                        return Ok(AdmissionDispositionV1::UpdateMetadataOnly {
                            existing_id: hit.existing_id,
                        });
                    }
                    log_memory_event_with_meta(
                        &self.operation_attribution,
                        &tx,
                        MemoryEvent {
                            kind: "admission_no_op",
                            memory_id: Some(&hit.existing_id),
                            scope_id: Some(&scope),
                            context,
                            quantity: 1,
                            metadata: Some(&metadata),
                        },
                        Some(serde_json::json!({
                            "disposition": "no_op",
                            "existing_id": hit.existing_id,
                            "similarity": hit.similarity,
                            "exact": hit.exact,
                        })),
                    )
                    .map_err(|e| {
                        self.persist_error(format!("memory admission event failed: {e}"))
                    })?;
                    if let Some(pending) = pending_source {
                        crate::cortex_lifecycle::insert_agent_memory_source_pending_on(
                            &tx,
                            &hit.existing_id,
                            pending,
                        )
                        .map_err(|e| {
                            self.persist_error(format!(
                                "agent source admission failed for {}: {e}",
                                hit.existing_id
                            ))
                        })?;
                    }
                    persist_admission_receipt(&AdmissionDispositionV1::NoOp {
                        existing_id: hit.existing_id.clone(),
                    })?;
                    tx.commit()
                        .map_err(|e| self.persist_error(format!("memory commit failed: {e}")))?;
                    drop(conn);
                    self.flush_event_outbox()?;
                    self.clear_last_persist_error();
                    return Ok(AdmissionDispositionV1::NoOp {
                        existing_id: hit.existing_id,
                    });
                }
                // Another text of the same name that waits there stays too.
                let waiting: Option<String> = tx
                    .query_row(
                        "SELECT content FROM memory_quarantine WHERE id = ?1",
                        rusqlite::params![id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|e| {
                        self.persist_error(format!("admission conflict lookup failed: {e}"))
                    })?;
                let id = match waiting {
                    Some(waiting) if waiting != content => {
                        format!("{id}-{}", &crate::digest::digest_str(content)[7..19])
                    }
                    _ => id,
                };
                let now = crate::time::now_iso();
                let tier_json =
                    serde_json::to_string(&tier).unwrap_or_else(|_| "\"Episodic\"".into());
                let keywords_json =
                    serde_json::to_string(&entry_keywords).unwrap_or_else(|_| "[]".into());
                let source_ids_json = serde_json::to_string(source_ids)
                    .map_err(|e| self.persist_error(format!("source_ids serialize failed: {e}")))?;
                let reason = format!(
                    "admission_conflict:existing={};similarity={:.3}",
                    hit.existing_id, hit.similarity
                );
                tx.execute(
                    "INSERT INTO memory_quarantine
                        (id, tier, content, keywords, score, created_at, updated_at, access_count,
                         embedding_q, scope_id, content_hash, source_ids, authority,
                         influence_class, quarantined_at, reason, sensitivity, derivation,
                         artifact_family, producer, record_type)
                     VALUES (?1, ?2, ?3, ?4, 0.5, ?5, ?5, 0, ?6, ?7, ?8, ?9, 'A0', 'unresolved', ?5, ?10, ?11, ?12,
                         ?13, ?14, ?15)
                     ON CONFLICT(id) DO UPDATE SET
                        content = excluded.content, keywords = excluded.keywords,
                        embedding_q = excluded.embedding_q, source_ids = excluded.source_ids,
                        quarantined_at = excluded.quarantined_at, reason = excluded.reason,
                        sensitivity = excluded.sensitivity, derivation = excluded.derivation,
                        artifact_family = excluded.artifact_family, producer = excluded.producer,
                        record_type = excluded.record_type",
                    rusqlite::params![
                        id,
                        tier_json,
                        content,
                        keywords_json,
                        now,
                        embedding_to_quantized_blob(&embedding),
                        scope,
                        content_hash(content),
                        source_ids_json,
                        reason,
                        classify_sensitivity(true),
                        serde_json::json!({
                            "kind": "admission_conflict",
                            "conflictsWith": hit.existing_id,
                        })
                        .to_string(),
                        metadata.artifact_family,
                        metadata.producer,
                        metadata.record_type,
                    ],
                )
                .map_err(|e| {
                    self.persist_error(format!("admission conflict quarantine failed: {e}"))
                })?;
                log_memory_event_with_meta(
                    &self.operation_attribution,
                    &tx,
                    MemoryEvent {
                        kind: "admission_conflict_quarantined",
                        memory_id: Some(&id),
                        scope_id: Some(&scope),
                        context,
                        quantity: 1,
                        metadata: Some(&metadata),
                    },
                    Some(serde_json::json!({
                        "disposition": "conflict_quarantined",
                        "candidate_id": id,
                        "conflicts_with": hit.existing_id,
                        "similarity": hit.similarity,
                    })),
                )
                .map_err(|e| self.persist_error(format!("memory admission event failed: {e}")))?;
                persist_admission_receipt(&AdmissionDispositionV1::ConflictQuarantined {
                    candidate_id: id.clone(),
                    conflicts_with: hit.existing_id.clone(),
                    similarity: hit.similarity,
                })?;
                tx.commit()
                    .map_err(|e| self.persist_error(format!("memory commit failed: {e}")))?;
                drop(conn);
                self.flush_event_outbox()?;
                self.clear_last_persist_error();
                return Ok(AdmissionDispositionV1::ConflictQuarantined {
                    candidate_id: id,
                    conflicts_with: hit.existing_id,
                    similarity: hit.similarity,
                });
            }
        }
        let entry = MemoryEntry {
            id: id.clone(),
            tier,
            embedding: Some(embedding),
            content: content.to_string(),
            keywords: entry_keywords,
            score: 0.6,
            created_at,
            access_count: access as u32,
            scope_id: scope,
        };
        self.persist_entry_with_record_lifecycle_on(
            &tx, &entry, updated_at, source_ids, &metadata, lifecycle,
        )?;
        self.apply_lifecycle_input_on(&tx, &entry, lifecycle, context)?;
        log_memory_event(
            &self.operation_attribution,
            &tx,
            MemoryEvent {
                kind: event_kind,
                memory_id: Some(&entry.id),
                scope_id: Some(&entry.scope_id),
                context,
                quantity: 1,
                metadata: Some(&metadata),
            },
        )
        .map_err(|e| self.persist_error(format!("memory {event_kind} event failed: {e}")))?;
        if let Some(pending) = pending_source {
            crate::cortex_lifecycle::insert_agent_memory_source_pending_on(&tx, &id, pending)
                .map_err(|e| {
                    self.persist_error(format!("agent source admission failed for {id}: {e}"))
                })?;
        }
        persist_admission_receipt(&AdmissionDispositionV1::Inserted { id: id.clone() })?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("memory commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(entry);
        self.clear_last_persist_error();
        Ok(AdmissionDispositionV1::Inserted { id })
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

    fn normalized_admission_text(content: &str) -> String {
        content
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }

    fn admission_shingles(normalized: &str) -> HashSet<String> {
        let words: Vec<&str> = normalized.split(' ').collect();
        let width = Self::ADMISSION_PREFILTER_SHINGLE_WIDTH;
        if words.is_empty() {
            return HashSet::new();
        }
        if words.len() <= width {
            return HashSet::from([normalized.to_owned()]);
        }
        words
            .windows(width)
            .map(|window| window.join(" "))
            .collect()
    }

    fn jaccard(left: &HashSet<String>, right: &HashSet<String>) -> f64 {
        if left.is_empty() || right.is_empty() {
            return 0.0;
        }
        let intersection = left.intersection(right).count();
        let union = left.union(right).count();
        intersection as f64 / union.max(1) as f64
    }

    fn admission_near_duplicate_scan(
        conn: &rusqlite::Connection,
        scope_id: &str,
        incoming_id: &str,
        replaced: Option<&str>,
        incoming: &str,
    ) -> Result<Option<AdmissionNearDuplicateHit>, String> {
        let incoming_normalized = Self::normalized_admission_text(incoming);
        let incoming_shingles = (incoming_normalized.chars().count()
            >= Self::ADMISSION_PREFILTER_MIN_SPECIFICITY_CHARS)
            .then(|| Self::admission_shingles(&incoming_normalized));
        let rows: Vec<(String, String)> = conn
            .prepare(
                "SELECT id, content FROM memories
                 WHERE scope_id = ?1 AND id <> ?2 AND lifecycle_state = 'active'
                 ORDER BY created_at DESC, id DESC LIMIT ?3",
            )
            .map_err(|e| format!("admission pre-filter scan failed: {e}"))?
            .query_map(
                rusqlite::params![
                    scope_id,
                    incoming_id,
                    Self::ADMISSION_PREFILTER_CANDIDATE_LIMIT as i64,
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .map_err(|e| format!("admission pre-filter scan failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("admission pre-filter scan failed: {e}"))?;
        let mut best: Option<AdmissionNearDuplicateHit> = None;
        for (id, content) in rows {
            if replaced == Some(id.as_str()) {
                continue;
            }
            let normalized = Self::normalized_admission_text(&content);
            let exact = normalized == incoming_normalized;
            let similarity = match &incoming_shingles {
                _ if exact => 1.0,
                Some(shingles) => Self::jaccard(shingles, &Self::admission_shingles(&normalized)),
                None => continue,
            };
            if similarity < Self::ADMISSION_PREFILTER_CONFLICT_THRESHOLD {
                continue;
            }
            let hit = AdmissionNearDuplicateHit {
                existing_id: id,
                similarity,
                exact,
                semantic: false,
                // The normalized texts have lost the case that tells `loadCache` from `loadcache`.
                material_difference: admission_material_difference(incoming, &content),
            };
            if exact && hit.is_duplicate() {
                return Ok(Some(hit));
            }
            let better = best.as_ref().is_none_or(|best| {
                (hit.is_duplicate(), hit.similarity) > (best.is_duplicate(), best.similarity)
            });
            if better {
                best = Some(hit);
            }
        }
        Ok(best)
    }

    fn admission_identified_neighbor(
        &self,
        conn: &rusqlite::Connection,
        scope_id: &str,
        incoming_id: &str,
        replaced: Option<&str>,
        incoming_content: &str,
        incoming_embedding: &[f32],
    ) -> Option<AdmissionNearDuplicateHit> {
        let path = identified_vector_path(conn)?;
        if !path.is_file() {
            return None;
        }
        let store = rightkit_embed::VectorStore::open(&path, incoming_embedding.len()).ok()?;
        let nearest = store
            .nearest_identified(
                scope_id,
                self.embedder.model_id(),
                incoming_embedding,
                Self::ADMISSION_PREFILTER_CANDIDATE_LIMIT.saturating_add(1),
            )
            .ok()?;
        for hit in nearest {
            if hit.key == incoming_id || replaced == Some(hit.key.as_str()) {
                continue;
            }
            if !hit.score.is_finite() || hit.score < Self::ADMISSION_PARAPHRASE_COSINE_THRESHOLD {
                return None;
            }
            let content: Option<String> = conn
                .query_row(
                    "SELECT content FROM memories
                     WHERE id = ?1 AND scope_id = ?2 AND lifecycle_state = 'active'",
                    rusqlite::params![hit.key, scope_id],
                    |row| row.get(0),
                )
                .optional()
                .ok()?;
            let Some(content) = content else {
                continue;
            };
            return Some(AdmissionNearDuplicateHit {
                existing_id: hit.key,
                similarity: f64::from(hit.score),
                exact: false,
                semantic: true,
                material_difference: admission_material_difference(incoming_content, &content),
            });
        }
        None
    }

    fn admission_semantic_duplicate_scan(
        &self,
        conn: &rusqlite::Connection,
        scope_id: &str,
        incoming_id: &str,
        replaced: Option<&str>,
        incoming_content: &str,
        incoming_embedding: Option<&[f32]>,
    ) -> Result<Option<AdmissionNearDuplicateHit>, String> {
        let Some(incoming_embedding) = incoming_embedding else {
            return Ok(None);
        };
        if self.embedder.model_id() == "hash-256" {
            return Ok(None);
        }
        if let Some(hit) = self.admission_identified_neighbor(
            conn,
            scope_id,
            incoming_id,
            replaced,
            incoming_content,
            incoming_embedding,
        ) {
            return Ok(Some(hit));
        }
        let mut statement = conn
            .prepare(
                "SELECT id, content, embedding_q, embed_model FROM memories
                 WHERE scope_id = ?1 AND id <> ?2 AND lifecycle_state = 'active'
                 ORDER BY created_at DESC, id DESC LIMIT ?3",
            )
            .map_err(|error| format!("admission semantic scan failed: {error}"))?;
        let mut rows = statement
            .query(rusqlite::params![
                scope_id,
                incoming_id,
                Self::ADMISSION_PREFILTER_CANDIDATE_LIMIT as i64,
            ])
            .map_err(|error| format!("admission semantic scan failed: {error}"))?;
        let mut best: Option<AdmissionNearDuplicateHit> = None;
        while let Some(row) = rows
            .next()
            .map_err(|error| format!("admission semantic scan failed: {error}"))?
        {
            let id: String = row
                .get(0)
                .map_err(|error| format!("admission semantic id load failed: {error}"))?;
            if replaced == Some(id.as_str()) {
                continue;
            }
            let model: Option<String> = row
                .get(3)
                .map_err(|error| format!("admission semantic model load failed: {error}"))?;
            if model
                .as_deref()
                .is_some_and(|model| model != self.embedder.model_id())
            {
                continue;
            }
            let quantized: Option<Vec<u8>> = row
                .get(2)
                .map_err(|error| format!("admission semantic vector load failed: {error}"))?;
            let embedding = quantized.as_deref().and_then(quantized_blob_to_embedding);
            let Some(embedding) = embedding else {
                continue;
            };
            let similarity = rightkit_embed::cosine_similarity(incoming_embedding, &embedding);
            if !similarity.is_finite()
                || similarity < Self::ADMISSION_PARAPHRASE_COSINE_THRESHOLD
                || best
                    .as_ref()
                    .is_some_and(|hit| f64::from(similarity) <= hit.similarity)
            {
                continue;
            }
            let content: String = row
                .get(1)
                .map_err(|error| format!("admission semantic content load failed: {error}"))?;
            best = Some(AdmissionNearDuplicateHit {
                existing_id: id,
                similarity: f64::from(similarity),
                exact: false,
                semantic: true,
                material_difference: admission_material_difference(incoming_content, &content),
            });
        }
        Ok(best)
    }

    fn try_rebuild_fts5_from_canonical(&self) -> Result<usize, String> {
        let documents: Vec<rightkit_memory_store::Fts5Document> = {
            let conn = self.db.lock();
            conn.prepare(
                "SELECT id, record_type, scope_id, lifecycle_state, authority, content, keywords
                   FROM memories
                  WHERE NOT EXISTS (SELECT 1 FROM cortex_recall_suppression_v1 s
                                     WHERE s.memory_id = memories.id AND s.suppressed = 1)
                  ORDER BY id",
            )
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| {
                        Ok(rightkit_memory_store::Fts5Document {
                            record_id: row.get(0)?,
                            record_type: row.get(1)?,
                            session_id: None,
                            scope_id: row.get(2)?,
                            lifecycle: row.get(3)?,
                            authority: row.get(4)?,
                            content: row.get(5)?,
                            keywords: row.get(6)?,
                        })
                    })
                    .and_then(|rows| rows.collect())
            })
            .map_err(|e| self.persist_error(format!("fts5 rebuild source query failed: {e}")))?
        };
        let count = documents.len();
        let conn = self.db.lock();
        rightkit_memory_store::Fts5Projection::new(&conn)
            .rebuild(documents)
            .map_err(|e| self.persist_error(format!("fts5 rebuild failed: {e}")))?;
        Ok(count)
    }

    pub fn erase_source(&self, id: &str, request_id: &str) -> Result<bool, String> {
        if id.trim().is_empty() || request_id.trim().is_empty() {
            return Err("erasing a source requires a memory id and a source id".into());
        }
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| self.persist_error(format!("source erase transaction failed: {e}")))?;
        let removed = crate::cortex_lifecycle::erase_agent_memory_source_on(&tx, id, request_id)
            .map_err(|e| self.persist_error(format!("source erase failed for {id}: {e}")))?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("source erase commit failed: {e}")))?;
        Ok(removed > 0)
    }

    pub fn hard_erase(&self, id: &str) -> Result<bool, String> {
        if id.trim().is_empty() {
            return Err("hard erase requires a memory id".into());
        }
        let mut conn = self.db.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| self.persist_error(format!("hard erase transaction failed: {e}")))?;
        crate::cortex_lifecycle::ensure_memory_schema(&tx)
            .map_err(|e| self.persist_error(format!("hard erase schema ensure failed: {e}")))?;
        let found = tx
            .query_row(
                "SELECT scope_id, artifact_family, producer, record_type FROM memories WHERE id = ?1",
                rusqlite::params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        MemoryRecordMetadata {
                            artifact_family: row.get(1)?,
                            producer: row.get(2)?,
                            record_type: row.get(3)?,
                        },
                    ))
                },
            )
            .optional()
            .map_err(|e| self.persist_error(format!("hard erase lookup failed for {id}: {e}")))?;
        let found = match found {
            Some(found) => Some(found),
            None => tx
                .query_row(
                    "SELECT scope_id FROM memory_quarantine WHERE id = ?1",
                    rusqlite::params![id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| {
                    self.persist_error(format!("hard erase quarantine lookup failed for {id}: {e}"))
                })?
                .map(|scope_id| (scope_id, MemoryRecordMetadata::default())),
        };
        let Some((scope_id, metadata)) = (match found {
            Some(found) => Some(found),
            None => tx
                .query_row(
                    "SELECT scope_id FROM cortex_agent_memory_source_v1 WHERE memory_id = ?1 LIMIT 1",
                    rusqlite::params![id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| {
                    self.persist_error(format!("hard erase source lookup failed for {id}: {e}"))
                })?
                .map(|scope_id| (scope_id, MemoryRecordMetadata::default())),
        }) else {
            return Ok(false);
        };
        crate::cortex_lifecycle::erase_agent_memory_sources_on(&tx, id).map_err(|e| {
            self.persist_error(format!("hard erase source rows failed for {id}: {e}"))
        })?;
        purge_identified_vector(&tx, id).map_err(|e| self.persist_error(e))?;
        tx.execute("DELETE FROM memories WHERE id = ?1", rusqlite::params![id])
            .map_err(|e| self.persist_error(format!("hard erase failed for {id}: {e}")))?;
        tx.execute(
            "DELETE FROM memory_quarantine WHERE id = ?1",
            rusqlite::params![id],
        )
        .map_err(|e| {
            self.persist_error(format!("hard erase quarantine copy failed for {id}: {e}"))
        })?;
        tx.execute("DELETE FROM links WHERE src_id = ?1", rusqlite::params![id])
            .map_err(|e| self.persist_error(format!("hard erase links failed for {id}: {e}")))?;
        let leaf_slug = id.rsplit('/').next().unwrap_or(id);
        tx.execute(
            "DELETE FROM links WHERE (dst_slug = ?1 OR dst_slug = ?2)
              AND NOT EXISTS (SELECT 1 FROM memories m
                              WHERE m.id = links.dst_slug OR m.id LIKE '%/' || links.dst_slug)",
            rusqlite::params![id, leaf_slug],
        )
        .map_err(|e| {
            self.persist_error(format!("hard erase inbound links failed for {id}: {e}"))
        })?;
        tx.execute(
            "INSERT INTO deletions (id, deleted_at) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET deleted_at=excluded.deleted_at",
            rusqlite::params![id, crate::time::now_iso()],
        )
        .map_err(|e| self.persist_error(format!("hard erase tombstone failed for {id}: {e}")))?;
        tx.execute(
            "DELETE FROM cortex_recall_suppression_v1 WHERE memory_id = ?1",
            rusqlite::params![id],
        )
        .map_err(|e| self.persist_error(format!("hard erase suppression failed for {id}: {e}")))?;
        let fts_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='cortex_fts5')",
                [],
                |row| row.get(0),
            )
            .map_err(|e| self.persist_error(format!("hard erase fts probe failed for {id}: {e}")))?;
        if fts_exists {
            tx.execute(
                "DELETE FROM cortex_fts5 WHERE record_id = ?1",
                rusqlite::params![id],
            )
            .map_err(|e| {
                self.persist_error(format!("hard erase fts projection failed for {id}: {e}"))
            })?;
        }
        let context = MemoryEventContext::new("hard_erase");
        log_memory_event(
            &self.operation_attribution,
            &tx,
            MemoryEvent {
                kind: "hard_erase",
                memory_id: Some(id),
                scope_id: Some(&scope_id),
                context: &context,
                quantity: 1,
                metadata: Some(&metadata),
            },
        )
        .map_err(|e| self.persist_error(format!("hard erase event failed for {id}: {e}")))?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("hard erase commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.registry
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
        self.clear_last_persist_error();
        Ok(true)
    }

    pub fn purge(&self, id: &str) -> Result<crate::cortex_lifecycle::PurgeReceiptV1, String> {
        let receipt =
            crate::cortex_lifecycle::purge_memory(self, id).map_err(|error| error.to_string())?;
        {
            let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
            for purged in &receipt.purged_ids {
                registry.remove(purged);
            }
        }
        if !receipt.purged_ids.is_empty() {
            crate::cortex_lifecycle::scrub_purged_pages(&self.db.lock()).map_err(|error| {
                format!("memory {id} is removed, but its old pages could not be cleared: {error}")
            })?;
        }
        Ok(receipt)
    }

    pub fn backup_cortex(&self) -> Result<CortexBackupV1, String> {
        let conn = self.db.lock();
        crate::cortex_lifecycle::add_quarantine_record_columns(&conn)
            .map_err(|e| format!("backup quarantine schema failed: {e}"))?;
        let mut memories = Vec::new();
        let mut statement = conn
            .prepare(
                "SELECT id, tier, content, keywords, score, created_at, updated_at, access_count,
                        embedding_q, scope_id, inject_count, content_hash, embed_model,
                        source_ids, artifact_family, producer, record_type, authority,
                        influence_class, lifecycle_state, effective_from_ms, effective_until_ms,
                        expires_at_ms, review_after_ms, superseded_by, priority_class,
                        confidence, confidence_basis, sensitivity, derivation
                   FROM memories ORDER BY id",
            )
            .map_err(|e| format!("backup read failed: {e}"))?;
        let rows = statement
            .query_map([], backup_row_from_row)
            .map_err(|e| format!("backup read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("backup read failed: {e}"))?;
        memories.extend(rows);
        let mut quarantined = Vec::new();
        let mut statement = conn
            .prepare(
                "SELECT id, tier, content, keywords, score, created_at, updated_at, access_count,
                        embedding_q, scope_id, inject_count, content_hash, embed_model,
                        source_ids, COALESCE(artifact_family, 'memory'),
                        COALESCE(producer, 'manual'), COALESCE(record_type, 'memory'),
                        authority, influence_class, lifecycle_state,
                        effective_from_ms, effective_until_ms, expires_at_ms, review_after_ms,
                        superseded_by, priority_class, confidence, confidence_basis,
                        sensitivity, derivation, quarantined_at, reason
                   FROM memory_quarantine ORDER BY id",
            )
            .map_err(|e| format!("backup quarantine read failed: {e}"))?;
        let rows = statement
            .query_map([], backup_quarantine_row_from_row)
            .map_err(|e| format!("backup quarantine read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("backup quarantine read failed: {e}"))?;
        quarantined.extend(rows);
        let mut links = Vec::new();
        let mut statement = conn
            .prepare("SELECT src_id, dst_slug FROM links ORDER BY src_id, dst_slug")
            .map_err(|e| format!("backup links read failed: {e}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(CortexBackupLinkV1 {
                    src_id: row.get(0)?,
                    dst_slug: row.get(1)?,
                })
            })
            .map_err(|e| format!("backup links read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("backup links read failed: {e}"))?;
        links.extend(rows);
        drop(statement);
        let mut suppression = Vec::new();
        let mut statement = conn
            .prepare("SELECT memory_id, scope_id, content_hash, suppressed, decision_hash FROM cortex_recall_suppression_v1 ORDER BY memory_id")
            .map_err(|e| format!("backup suppression read failed: {e}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(CortexBackupSuppressionV1 {
                    memory_id: row.get(0)?,
                    scope_id: row.get(1)?,
                    content_hash: row.get(2)?,
                    suppressed: row.get::<_, i64>(3)? != 0,
                    decision_hash: row.get(4)?,
                })
            })
            .map_err(|e| format!("backup suppression read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("backup suppression read failed: {e}"))?;
        suppression.extend(rows);
        drop(statement);
        let mut relations = Vec::new();
        let mut statement = conn
            .prepare(
                "SELECT relation_id, source_id, target_id, relation, provenance_producer,
                        provenance_ref, created_at
                   FROM memory_relation ORDER BY relation_id",
            )
            .map_err(|e| format!("backup relations read failed: {e}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(CortexBackupRelationV1 {
                    relation_id: row.get(0)?,
                    source_id: row.get(1)?,
                    target_id: row.get(2)?,
                    relation: row.get(3)?,
                    provenance_producer: row.get(4)?,
                    provenance_ref: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })
            .map_err(|e| format!("backup relations read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("backup relations read failed: {e}"))?;
        relations.extend(rows);
        drop(statement);
        let agent_sources = crate::cortex_lifecycle::agent_memory_sources_on(&conn)
            .map_err(|e| format!("backup agent-source read failed: {e}"))?;
        let payload_sha256 = cortex_backup_digest(
            &memories,
            &quarantined,
            &links,
            &suppression,
            &relations,
            &agent_sources,
        );
        Ok(CortexBackupV1 {
            schema_version: CORTEX_BACKUP_SCHEMA_VERSION.to_owned(),
            created_at: crate::time::now_iso(),
            embed_model: self.embedder.model_id().to_owned(),
            memories,
            quarantined,
            links,
            suppression,
            relations,
            agent_sources,
            payload_sha256,
        })
    }

    pub fn restore_cortex(&self, backup: &CortexBackupV1) -> Result<usize, String> {
        if backup.schema_version != CORTEX_BACKUP_SCHEMA_VERSION {
            return Err(format!(
                "unsupported backup schema {}",
                backup.schema_version
            ));
        }
        let expected = cortex_backup_digest(
            &backup.memories,
            &backup.quarantined,
            &backup.links,
            &backup.suppression,
            &backup.relations,
            &backup.agent_sources,
        );
        if backup.payload_sha256 != expected {
            return Err("backup payload digest mismatch".into());
        }
        let mut conn = self.db.lock();
        conn.execute_batch("PRAGMA secure_delete=ON;")
            .map_err(|e| self.persist_error(format!("restore secure delete failed: {e}")))?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| self.persist_error(format!("restore transaction failed: {e}")))?;
        crate::cortex_lifecycle::ensure_memory_schema(&tx)
            .map_err(|e| self.persist_error(format!("restore schema ensure failed: {e}")))?;
        crate::cortex_lifecycle::erase_all_agent_memory_sources_on(&tx)
            .map_err(|e| self.persist_error(format!("restore source wipe failed: {e}")))?;
        purge_all_identified_vectors(&tx).map_err(|e| self.persist_error(e))?;
        tx.execute("DELETE FROM memories", [])
            .map_err(|e| self.persist_error(format!("restore wipe failed: {e}")))?;
        tx.execute("DELETE FROM memory_quarantine", [])
            .map_err(|e| self.persist_error(format!("restore wipe failed: {e}")))?;
        tx.execute("DELETE FROM links", [])
            .map_err(|e| self.persist_error(format!("restore wipe failed: {e}")))?;
        tx.execute("DELETE FROM cortex_recall_suppression_v1", [])
            .map_err(|e| self.persist_error(format!("restore suppression wipe failed: {e}")))?;
        tx.execute("DELETE FROM memory_relation", [])
            .map_err(|e| self.persist_error(format!("restore relations wipe failed: {e}")))?;
        for row in &backup.memories {
            restore_backup_row(&tx, row, false)?;
        }
        for row in &backup.quarantined {
            restore_backup_row(&tx, row, true)?;
        }
        for link in &backup.links {
            tx.execute(
                "INSERT OR IGNORE INTO links (src_id, dst_slug) VALUES (?1, ?2)",
                rusqlite::params![link.src_id, link.dst_slug],
            )
            .map_err(|e| self.persist_error(format!("restore links failed: {e}")))?;
        }
        for row in &backup.suppression {
            tx.execute(
                "INSERT INTO cortex_recall_suppression_v1(memory_id,scope_id,content_hash,suppressed,decision_hash) VALUES(?1,?2,?3,?4,?5)",
                rusqlite::params![row.memory_id, row.scope_id, row.content_hash, row.suppressed as i64, row.decision_hash],
            )
            .map_err(|e| self.persist_error(format!("restore suppression failed: {e}")))?;
        }
        for relation in &backup.relations {
            tx.execute(
                "INSERT INTO memory_relation
                    (relation_id, source_id, target_id, relation, provenance_producer,
                     provenance_ref, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    relation.relation_id,
                    relation.source_id,
                    relation.target_id,
                    relation.relation,
                    relation.provenance_producer,
                    relation.provenance_ref,
                    relation.created_at,
                ],
            )
            .map_err(|e| {
                self.persist_error(format!(
                    "restore relations failed for {}: {e}",
                    relation.relation_id
                ))
            })?;
        }
        for row in &backup.agent_sources {
            crate::cortex_lifecycle::insert_agent_memory_source_on(&tx, row).map_err(|e| {
                self.persist_error(format!(
                    "restore agent source failed for {}:{}: {e}",
                    row.scope_id, row.request_id
                ))
            })?;
        }
        rightkit_memory_store::memdb::stamp_named_scopes_on(&tx)
            .map_err(|e| self.persist_error(format!("restore scope stamp failed: {e}")))?;
        crate::cortex_lifecycle::replay_purges_on(&tx)
            .map_err(|e| self.persist_error(format!("restore purge replay failed: {e}")))?;
        let restored: i64 = tx
            .query_row(
                "SELECT (SELECT COUNT(*) FROM memories) + (SELECT COUNT(*) FROM memory_quarantine)",
                [],
                |row| row.get(0),
            )
            .map_err(|e| self.persist_error(format!("restore count failed: {e}")))?;
        tx.commit()
            .map_err(|e| self.persist_error(format!("restore commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.reload_registry_from_db()?;
        self.try_rebuild_fts5_from_canonical()?;
        crate::cortex_lifecycle::scrub_purged_pages(&self.db.lock())
            .map_err(|e| self.persist_error(format!("restore page clearing failed: {e}")))?;
        self.clear_last_persist_error();
        usize::try_from(restored).map_err(|e| format!("restore count failed: {e}"))
    }

    fn reload_registry_from_db(&self) -> Result<(), String> {
        let rows: Vec<MemoryEntry> = {
            let conn = self.db.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT id, tier, content, keywords, score, created_at, access_count,
                        embedding_q, scope_id, embed_model FROM memories ORDER BY id",
                )
                .map_err(|e| format!("registry reload read failed: {e}"))?;
            let collected = stmt
                .query_map([], |row| {
                    let embedding_q: Option<Vec<u8>> = row.get(7)?;
                    let embedding = match embedding_q {
                        Some(blob) => {
                            Some(quantized_blob_to_embedding(&blob).ok_or_else(|| {
                                rusqlite::Error::InvalidColumnType(
                                    7,
                                    "embedding_q".into(),
                                    rusqlite::types::Type::Blob,
                                )
                            })?)
                        }
                        None => None,
                    };
                    let stored: Option<String> = row.get(9)?;
                    let foreign = stored.is_some_and(|model| model != self.embedder.model_id());
                    Ok(MemoryEntry {
                        id: row.get(0)?,
                        tier: serde_json::from_str(&row.get::<_, String>(1)?)
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                        content: row.get(2)?,
                        keywords: serde_json::from_str(&row.get::<_, String>(3)?)
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                        score: row.get(4)?,
                        created_at: row.get(5)?,
                        access_count: row.get::<_, i64>(6)?.max(0) as u32,
                        embedding: embedding.filter(|_| !foreign),
                        scope_id: row.get(8)?,
                    })
                })
                .map_err(|e| format!("registry reload read failed: {e}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("registry reload read failed: {e}"))?;
            collected
        };
        let mut registry = self.registry.write().unwrap_or_else(|e| e.into_inner());
        let existing_ids: Vec<String> = registry
            .all()
            .into_iter()
            .map(|entry| entry.id.clone())
            .collect();
        for id in existing_ids {
            registry.remove(&id);
        }
        for entry in rows {
            registry.insert(entry);
        }
        Ok(())
    }

    fn reviewed_admission_disposition(
        &self,
        request_id: &str,
        payload_hash: &str,
    ) -> Result<Option<AdmissionDispositionV1>, String> {
        let db = self.db.lock();
        let previous: Option<(String, String)> = db
            .query_row(
                "SELECT payload_hash,disposition_json FROM cortex_admission_receipts_v1 WHERE request_id=?1",
                [request_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        match previous {
            Some((hash, _)) if hash != payload_hash => {
                Err("proposal admission identity conflict".into())
            }
            Some((_, disposition)) => serde_json::from_str(&disposition)
                .map(Some)
                .map_err(|error| error.to_string()),
            None => Ok(None),
        }
    }

    pub(crate) fn admission_utility_eligibility(payload: &serde_json::Value) -> serde_json::Value {
        let explicit_user = payload
            .get("explicitUser")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let high_consequence = payload
            .get("highConsequence")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let protected = explicit_user || high_consequence;
        let explicitly_ephemeral = payload
            .get("utilityClass")
            .or_else(|| payload.get("retention"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| matches!(value, "ephemeral" | "transient"));
        let eligible = protected || !explicitly_ephemeral;
        let reason = if protected {
            "protected_explicit_user_or_high_consequence"
        } else if explicitly_ephemeral {
            "explicitly_ephemeral"
        } else {
            "durable_candidate"
        };
        serde_json::json!({
            "schemaVersion": 1,
            "policyVersion": "cortex.admission-utility.v1",
            "eligible": eligible,
            "protected": protected,
            "explicitUser": explicit_user,
            "highConsequence": high_consequence,
            "observedUsageCount": 0,
            "lowUsageDecisive": false,
            "reasonCodes": [reason]
        })
    }

    pub(crate) fn reviewed_admission_receipt(
        &self,
        request_id: &str,
        payload_hash: &str,
        payload: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, String> {
        let disposition = self.reviewed_admission_disposition(request_id, payload_hash)?;
        if disposition.is_some() {
            self.reload_registry_from_db()?;
        }
        let utility = Self::admission_utility_eligibility(payload);
        Ok(disposition.map(|value| Self::reviewed_disposition_json(value, utility)))
    }

    fn reviewed_disposition_json(
        disposition: AdmissionDispositionV1,
        utility: serde_json::Value,
    ) -> serde_json::Value {
        let mut receipt = match disposition {
            AdmissionDispositionV1::Inserted { id } => {
                serde_json::json!({"outcome":"approved","memoryId":id})
            }
            AdmissionDispositionV1::NoOp { existing_id }
            | AdmissionDispositionV1::UpdateMetadataOnly { existing_id } => {
                serde_json::json!({"outcome":"duplicate","existingId":existing_id})
            }
            AdmissionDispositionV1::ConflictQuarantined {
                candidate_id,
                conflicts_with,
                ..
            } => serde_json::json!({
                "outcome":"conflict",
                "candidateId":candidate_id,
                "existingId":conflicts_with
            }),
        };
        receipt["utilityEligibility"] = utility;
        receipt
    }

    pub(crate) fn admit_reviewed_proposal(
        &self,
        proposal_id: &str,
        payload_hash: &str,
        payload: &serde_json::Value,
        scope: &str,
    ) -> Result<serde_json::Value, String> {
        let utility = Self::admission_utility_eligibility(payload);
        if utility["eligible"] != true {
            return Ok(serde_json::json!({
                "outcome":"utility_ineligible",
                "proposalId":proposal_id,
                "canonicalMutation":false,
                "utilityEligibility":utility
            }));
        }
        let text = payload
            .get("text")
            .or_else(|| payload.get("content"))
            .and_then(serde_json::Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| "proposal has no durable text".to_owned())?;
        let name = format!(
            "proposal-{}",
            &crate::digest::digest_str(proposal_id)[7..39]
        );
        let sources = vec![proposal_id.to_owned()];
        let lifecycle = MemoryLifecycleInputV1 {
            authority: Some("A4".into()),
            influence_class: Some("reference".into()),
            ..Default::default()
        };
        let tier = if payload.get("kind").and_then(serde_json::Value::as_str) == Some("episodic") {
            MemoryTier::Episodic
        } else {
            MemoryTier::Semantic
        };
        let disposition = self.try_admit_idempotent_observed(
            PutRecord {
                name: &name,
                content: text,
                scope,
                tier,
            },
            &crate::time::now_iso(),
            &sources,
            &MemoryEventContext::new("proposal_admission"),
            &lifecycle,
            AdmitOptions {
                admission_receipt: Some((proposal_id, payload_hash)),
                ..AdmitOptions::default()
            },
        )?;
        self.reload_registry_from_db()?;
        Ok(Self::reviewed_disposition_json(disposition, utility))
    }

    pub fn admit_approved_proposal(
        &self,
        proposal_id: &str,
        payload_json: &str,
    ) -> Result<ApprovedProposalAdmissionV1, StoreError> {
        if proposal_id.trim().is_empty() {
            return Err(StoreError::Admission("proposal_id is required".into()));
        }
        let payload: serde_json::Value = serde_json::from_str(payload_json).map_err(|error| {
            StoreError::Admission(format!("proposal payload is not valid JSON: {error}"))
        })?;
        let text = payload
            .get("text")
            .or_else(|| payload.get("content"))
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                StoreError::Admission("proposal payload carries no text or content field".into())
            })?;
        let scope = crate::scope::normalize_scope(
            payload
                .get("scopeId")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or("proposed"),
        );
        let name = format!(
            "proposal-{}",
            &crate::digest::digest_str(proposal_id)[7..39]
        );
        let own = format!("{scope}/{name}");
        let admitted: Option<String> = self
            .db
            .lock()
            .query_row("SELECT id FROM memories WHERE id = ?1", [&own], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|error| {
                StoreError::Admission(format!("proposal memory lookup failed: {error}"))
            })?;
        // Admitted before: writing it again would undo what was changed in it since.
        if let Some(existing_id) = admitted {
            return Ok(ApprovedProposalAdmissionV1::Duplicate { existing_id });
        }
        self.try_admit_with_record_metadata_observed(
            PutRecord {
                name: &name,
                content: text,
                scope: &scope,
                tier: MemoryTier::Semantic,
            },
            Provenance {
                updated_at: &crate::time::now_iso(),
                source_ids: &[],
            },
            None,
            &MemoryEventContext::new("proposal_admission"),
            &MemoryLifecycleInputV1::default(),
            &[],
        )
        .map(|disposition| match disposition {
            AdmissionDispositionV1::Inserted { id } => {
                ApprovedProposalAdmissionV1::Admitted { memory_id: id }
            }
            AdmissionDispositionV1::NoOp { existing_id }
            | AdmissionDispositionV1::UpdateMetadataOnly { existing_id } => {
                ApprovedProposalAdmissionV1::Duplicate { existing_id }
            }
            AdmissionDispositionV1::ConflictQuarantined { conflicts_with, .. } => {
                ApprovedProposalAdmissionV1::Conflict {
                    existing_id: conflicts_with,
                }
            }
        })
        .map_err(StoreError::Admission)
    }

    /// Compatibility wrapper for older call sites. New service/CLI paths should use
    /// [`try_put`](Self::try_put) so write failures are visible to callers.
    pub fn put(&self, name: &str, content: &str, scope: &str, tier: MemoryTier) -> String {
        self.try_put(name, content, scope, tier)
            .unwrap_or_else(|err| {
                stderr_line!("[memory] put failed: {err}");
                String::new()
            })
    }

    pub fn try_delete(&self, id: &str) -> Result<bool, String> {
        self.try_delete_observed(id, &MemoryEventContext::default())
    }

    pub fn try_delete_observed(
        &self,
        id: &str,
        context: &MemoryEventContext,
    ) -> Result<bool, String> {
        let snapshot = self
            .registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|e| (e.content.clone(), e.scope_id.clone()));
        let existed = snapshot.is_some();
        self.delete_entry(id, context)?;
        if let Some((content, scope_id)) = snapshot {
            self.record_observed_feedback(id, &content, Outcome::Contradicted, &scope_id, context);
        }
        Ok(existed)
    }

    /// Compatibility wrapper for older call sites. New service/CLI paths should use
    /// [`try_delete`](Self::try_delete) so write failures are visible to callers.
    pub fn delete(&self, id: &str) -> bool {
        // delete_entry removes from BOTH the DB and the registry — check existence first.
        self.try_delete(id).unwrap_or_else(|err| {
            stderr_line!("[memory] delete failed: {err}");
            false
        })
    }

    pub fn try_list(&self, scope: Option<&str>) -> Result<Vec<MemoryListRow>, String> {
        let conn = self.db.lock();
        let sql = "SELECT id, tier, length(content), access_count, inject_count FROM memories \
                   WHERE (?1 IS NULL OR scope_id = ?1) ORDER BY id";
        let mut statement = conn
            .prepare(sql)
            .map_err(|error| self.persist_error(format!("memory list prepare failed: {error}")))?;
        let rows = statement
            .query_map(rusqlite::params![scope], |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, String>(1)?.trim_matches('"').to_string(),
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .map_err(|error| self.persist_error(format!("memory list query failed: {error}")))?;
        let listed = rows
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!("memory list row decode failed: {error}"))
            })?;
        self.clear_last_persist_error();
        Ok(listed)
    }

    pub fn try_list_bounded(
        &self,
        scope: Option<&str>,
        caller: Option<&rightkit_memory_store::scope::CallerScopeV1>,
        limit: usize,
    ) -> Result<CortexResultPage<MemoryListRow>, String> {
        if limit == 0 {
            return Err("memory list limit must be greater than zero".to_owned());
        }
        let probe = i64::try_from(limit.saturating_add(1))
            .map_err(|_| "memory list limit exceeds SQLite integer range".to_owned())?;
        let mut bound = vec![
            rusqlite::types::Value::from(scope.map(str::to_owned)),
            rusqlite::types::Value::from(probe),
        ];
        let visible = caller.map_or_else(String::new, |caller| {
            let filter = caller.visibility_filter(3);
            bound.extend(filter.params.into_iter().map(rusqlite::types::Value::from));
            format!("AND {} ", filter.clause)
        });
        let conn = self.db.lock();
        let sql = format!(
            "SELECT id, tier, length(content), access_count, inject_count FROM memories \
             WHERE (?1 IS NULL OR scope_id = ?1) {visible}ORDER BY id LIMIT ?2"
        );
        let mut statement = conn.prepare(&sql).map_err(|error| {
            self.persist_error(format!("bounded memory list prepare failed: {error}"))
        })?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(bound), |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, String>(1)?.trim_matches('"').to_string(),
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .map_err(|error| {
                self.persist_error(format!("bounded memory list query failed: {error}"))
            })?;
        let mut items = rows
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!("bounded memory list decode failed: {error}"))
            })?;
        let truncated = items.len() > limit;
        if truncated {
            items.truncate(limit);
        }
        self.clear_last_persist_error();
        let completeness = if truncated {
            CortexCompletenessV1::lower_bound(
                "ceiling_truncated",
                items.len().saturating_add(1),
                items.len(),
                1,
            )
        } else {
            CortexCompletenessV1::exact(items.len(), items.len(), 0)
        };
        Ok(CortexResultPage {
            schema_version: 1,
            items,
            completeness,
        })
    }

    pub fn record_lifecycle_review_signal(
        &self,
        signal: &LifecycleReviewSignalV1,
    ) -> Result<bool, String> {
        let origin = signal.origin_subsystem.trim();
        if !LIFECYCLE_REVIEW_SIGNAL_ORIGINS.contains(&origin) {
            return Err(format!(
                "lifecycle review signal origin must be one of {LIFECYCLE_REVIEW_SIGNAL_ORIGINS:?}"
            ));
        }
        let supplied_key = signal.idempotency_key.trim();
        if supplied_key.len() > 256 {
            return Err("lifecycle review signal idempotency key must be 0..=256 bytes".to_owned());
        }
        let reason = signal.reason.trim();
        if reason.is_empty() || reason.len() > 512 {
            return Err("lifecycle review signal reason must be 1..=512 bytes".to_owned());
        }
        let memory_id = signal
            .memory_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let scope_id = signal
            .scope_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if memory_id.is_none() && scope_id.is_none() {
            return Err("lifecycle review signal must target a memory id or a scope".to_owned());
        }
        if signal.observed_at_ms < 0 {
            return Err("lifecycle review signal observed_at_ms must be non-negative".to_owned());
        }
        let key = derive_lifecycle_review_signal_key(
            origin,
            memory_id,
            scope_id,
            reason,
            signal.observed_at_ms,
        );
        if !supplied_key.is_empty() && supplied_key != key {
            return Err(format!(
                "lifecycle_review_signal_idempotency_conflict: supplied key {supplied_key} does not match the key derived from this signal ({key})"
            ));
        }
        let key = key.as_str();
        let recorded_at_ms = crate::time::now_millis() as i64;
        let inserted = self
            .db
            .lock()
            .execute(
                "INSERT INTO cortex_lifecycle_review_signals_v1
                    (idempotency_key, origin_subsystem, memory_id, scope_id, reason,
                     observed_at_ms, recorded_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(idempotency_key) DO NOTHING",
                rusqlite::params![
                    key,
                    origin,
                    memory_id,
                    scope_id,
                    reason,
                    signal.observed_at_ms,
                    recorded_at_ms,
                ],
            )
            .map_err(|error| {
                self.persist_error(format!("lifecycle review signal insert failed: {error}"))
            })?;
        self.clear_last_persist_error();
        Ok(inserted == 1)
    }

    pub fn lifecycle_reviews_due(
        &self,
        scope: Option<&str>,
        now_ms: i64,
        limit: usize,
    ) -> Result<CortexResultPage<LifecycleReviewDueV1>, String> {
        if limit == 0 {
            return Err("review-due limit must be greater than zero".to_owned());
        }
        let conn = self.db.lock();
        let probe = i64::try_from(limit.saturating_add(1))
            .map_err(|_| "review-due limit exceeds SQLite integer range".to_owned())?;
        let mut statement = conn.prepare(
            "SELECT id, scope_id, authority, lifecycle_state, review_after_ms, expires_at_ms FROM memories \
             WHERE (?1 IS NULL OR scope_id = ?1) AND lifecycle_state = 'active' \
             AND (review_after_ms IS NOT NULL AND review_after_ms <= ?2 \
               OR expires_at_ms IS NOT NULL AND expires_at_ms <= ?2) \
             ORDER BY review_after_ms, expires_at_ms, id COLLATE BINARY LIMIT ?3",
        ).map_err(|error| {
            self.persist_error(format!("review-due scan prepare failed: {error}"))
        })?;
        let rows = statement
            .query_map(rusqlite::params![scope, now_ms, probe], |row| {
                let review_after: Option<i64> = row.get(4)?;
                let expires_at: Option<i64> = row.get(5)?;
                let reason = if expires_at.is_some_and(|t| t <= now_ms) {
                    "expired"
                } else {
                    "review_after_elapsed"
                };
                Ok(LifecycleReviewDueV1 {
                    memory_id: row.get(0)?,
                    scope_id: row.get(1)?,
                    authority: row.get(2)?,
                    lifecycle_state: row.get(3)?,
                    review_after_ms: review_after,
                    expires_at_ms: expires_at,
                    reason: reason.into(),
                })
            })
            .map_err(|error| {
                self.persist_error(format!("review-due scan query failed: {error}"))
            })?;
        let mut items = rows
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!("review-due scan decode failed: {error}"))
            })?;
        drop(statement);
        let mut seen: HashSet<String> = items.iter().map(|item| item.memory_id.clone()).collect();

        let mut version_statement = conn.prepare(
            "SELECT m.id, m.scope_id, m.authority, m.lifecycle_state, m.review_after_ms, m.expires_at_ms \
             FROM memories m \
             WHERE (?1 IS NULL OR m.scope_id = ?1) AND m.lifecycle_state = 'active' \
             AND EXISTS ( \
               SELECT 1 FROM memory_event_log e \
               WHERE e.memory_id = m.id AND e.event_kind = 'update' \
             ) \
             ORDER BY m.id COLLATE BINARY LIMIT ?2",
        ).map_err(|error| {
            self.persist_error(format!("review-due version-change scan prepare failed: {error}"))
        })?;
        let version_rows = version_statement
            .query_map(rusqlite::params![scope, probe], |row| {
                Ok(LifecycleReviewDueV1 {
                    memory_id: row.get(0)?,
                    scope_id: row.get(1)?,
                    authority: row.get(2)?,
                    lifecycle_state: row.get(3)?,
                    review_after_ms: row.get(4)?,
                    expires_at_ms: row.get(5)?,
                    reason: "version_changed".into(),
                })
            })
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due version-change scan query failed: {error}"
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due version-change scan decode failed: {error}"
                ))
            })?;
        drop(version_statement);
        for row in version_rows {
            if seen.insert(row.memory_id.clone()) {
                items.push(row);
            }
        }

        let mut outcome_statement = conn.prepare(
            "SELECT m.id, m.scope_id, m.authority, m.lifecycle_state, m.review_after_ms, m.expires_at_ms \
             FROM memories m \
             WHERE (?1 IS NULL OR m.scope_id = ?1) AND m.lifecycle_state = 'active' \
             AND EXISTS ( \
               SELECT 1 FROM context_feedback f \
               WHERE f.candidate_id = m.id AND f.outcome = 'contradicted' AND f.verified = 1 \
             ) \
             ORDER BY m.id COLLATE BINARY LIMIT ?2",
        ).map_err(|error| {
            self.persist_error(format!("review-due outcome-change scan prepare failed: {error}"))
        })?;
        let outcome_rows = outcome_statement
            .query_map(rusqlite::params![scope, probe], |row| {
                Ok(LifecycleReviewDueV1 {
                    memory_id: row.get(0)?,
                    scope_id: row.get(1)?,
                    authority: row.get(2)?,
                    lifecycle_state: row.get(3)?,
                    review_after_ms: row.get(4)?,
                    expires_at_ms: row.get(5)?,
                    reason: "outcome_contradicted".into(),
                })
            })
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due outcome-change scan query failed: {error}"
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due outcome-change scan decode failed: {error}"
                ))
            })?;
        drop(outcome_statement);
        for row in outcome_rows {
            if seen.insert(row.memory_id.clone()) {
                items.push(row);
            }
        }

        let mut external_statement = conn.prepare(
            "SELECT m.id, m.scope_id, m.authority, m.lifecycle_state, m.review_after_ms, m.expires_at_ms, \
                    (SELECT s.origin_subsystem FROM cortex_lifecycle_review_signals_v1 s \
                      WHERE s.memory_id = m.id \
                         OR (s.memory_id IS NULL AND s.scope_id = m.scope_id) \
                      ORDER BY s.observed_at_ms DESC, s.idempotency_key LIMIT 1) \
             FROM memories m \
             WHERE (?1 IS NULL OR m.scope_id = ?1) AND m.lifecycle_state = 'active' \
             AND EXISTS ( \
               SELECT 1 FROM cortex_lifecycle_review_signals_v1 s \
               WHERE s.memory_id = m.id \
                  OR (s.memory_id IS NULL AND s.scope_id = m.scope_id) \
             ) \
             ORDER BY m.id COLLATE BINARY LIMIT ?2",
        ).map_err(|error| {
            self.persist_error(format!("review-due external-signal scan prepare failed: {error}"))
        })?;
        let external_rows = external_statement
            .query_map(rusqlite::params![scope, probe], |row| {
                let origin: Option<String> = row.get(6)?;
                Ok(LifecycleReviewDueV1 {
                    memory_id: row.get(0)?,
                    scope_id: row.get(1)?,
                    authority: row.get(2)?,
                    lifecycle_state: row.get(3)?,
                    review_after_ms: row.get(4)?,
                    expires_at_ms: row.get(5)?,
                    reason: format!(
                        "external_signal_{}",
                        origin.unwrap_or_else(|| "unknown".to_owned())
                    ),
                })
            })
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due external-signal scan query failed: {error}"
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| {
                self.persist_error(format!(
                    "review-due external-signal scan decode failed: {error}"
                ))
            })?;
        drop(external_statement);
        for row in external_rows {
            if seen.insert(row.memory_id.clone()) {
                items.push(row);
            }
        }

        items.sort_by(|a, b| {
            a.review_after_ms
                .cmp(&b.review_after_ms)
                .then(a.expires_at_ms.cmp(&b.expires_at_ms))
                .then(a.memory_id.cmp(&b.memory_id))
        });
        let truncated = items.len() > limit;
        if truncated {
            items.truncate(limit);
        }
        self.clear_last_persist_error();
        let completeness = if truncated {
            CortexCompletenessV1::lower_bound(
                "ceiling_truncated",
                items.len().saturating_add(1),
                items.len(),
                1,
            )
        } else {
            CortexCompletenessV1::exact(items.len(), items.len(), 0)
        };
        Ok(CortexResultPage {
            schema_version: 1,
            items,
            completeness,
        })
    }

    /// Compatibility wrapper for internal diagnostics. External HTTP/CLI paths use
    /// [`try_list`](Self::try_list) so provider failures cannot become false empty results.
    pub fn list(&self, scope: Option<&str>) -> Vec<(String, String, i64, i64, i64)> {
        self.try_list(scope).unwrap_or_else(|error| {
            stderr_line!("[memory] list failed: {error}");
            Vec::new()
        })
    }

    /// Re-embed EVERY row from the DB's own content — no files involved. This is how an embedder
    /// swap (or a corpus that silently degraded to hash vectors) is repaired in place.
    /// Rows whose stored vector came from a model other than the active one.
    /// They serve lexically until `reindex` re-embeds them.
    pub fn foreign_model_row_count(&self) -> Result<usize, String> {
        let conn = self.db.lock();
        conn.query_row(
            "SELECT COUNT(*) FROM memories WHERE embed_model IS NOT NULL AND embed_model <> ?1",
            rusqlite::params![self.embedder.model_id()],
            |row| row.get::<_, i64>(0),
        )
        .map(|count| count as usize)
        .map_err(|e| format!("foreign model row count failed: {e}"))
    }

    pub fn reindex(&self) -> Result<(usize, usize), String> {
        if !self.writes_enabled {
            return Err(
                self.persist_error(self.embedder_issue.clone().unwrap_or_else(|| {
                    "reindex refused because memory writes are disabled".to_string()
                })),
            );
        }
        type ReindexRow = (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<Vec<u8>>,
        );
        let rows: Vec<ReindexRow> = {
            let conn = self.db.lock();
            conn.prepare(
                "SELECT id, content, content_hash, embed_model, embedding_q FROM memories
                 WHERE NOT EXISTS (SELECT 1 FROM cortex_recall_suppression_v1 s
                   WHERE s.memory_id=memories.id AND s.suppressed=1)",
            )
            .and_then(|mut st| {
                st.query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                })
                .and_then(|rows| rows.collect())
            })
            .map_err(|e| self.persist_error(format!("reindex row load failed: {e}")))?
        };
        let model = self.embedder.model_id();
        let mut vectors: HashMap<String, Vec<f32>> = HashMap::new();
        let mut updates = Vec::new();
        for (id, content, hash, emb_model, stored) in rows {
            let want = content_hash(&content);
            if hash.as_deref() == Some(want.as_str()) && emb_model.as_deref() == Some(model) {
                if let Some(vector) = stored.as_deref().and_then(quantized_blob_to_embedding) {
                    vectors.insert(id, vector);
                    continue;
                }
            }
            let emb = self.embed_for_write(&content)?;
            let blob = embedding_to_quantized_blob(&emb);
            updates.push((id, emb, blob, want, content));
        }
        let skipped = vectors.len();
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("reindex transaction failed: {e}")))?;
        for (id, emb, blob, want, content) in updates {
            let changed = tx
                .execute(
                    "UPDATE memories SET embedding_q = ?1, content_hash = ?2, embed_model = ?3 WHERE id = ?4 AND content = ?5",
                    rusqlite::params![blob, want, model, id, content],
                )
                .map_err(|e| self.persist_error(format!("reindex update failed for {id}: {e}")))?;
            if changed == 1 {
                vectors.insert(id, emb);
            }
        }
        tx.commit()
            .map_err(|e| self.persist_error(format!("reindex commit failed: {e}")))?;
        drop(conn);
        let n = vectors.len() - skipped;
        let dim = self.embedder.dim();
        let mut reg = self.registry.write().unwrap_or_else(|e| e.into_inner());
        let mut rebuilt = MemoryRegistry::new_indexed();
        for entry in reg.all() {
            let embedding = vectors
                .remove(&entry.id)
                .or_else(|| entry.embedding.clone().filter(|held| held.len() == dim));
            rebuilt.insert(MemoryEntry {
                embedding,
                ..entry.clone()
            });
        }
        *reg = rebuilt;
        drop(reg);
        self.try_rebuild_fts5_from_canonical()?;
        self.clear_last_persist_error();
        Ok((n, skipped))
    }

    pub fn export_vault_review(
        &self,
        path: &Path,
        format: &str,
        include_content: bool,
    ) -> Result<usize, String> {
        let conn = self.db.lock();
        let mut statement = conn
            .prepare(
                "SELECT id,tier,scope_id,content_hash,lifecycle_state,effective_from_ms,\
                 effective_until_ms,expires_at_ms,review_after_ms,superseded_by,priority_class,\
                 confidence,confidence_basis,source_ids,artifact_family,producer,record_type,\
                 authority,influence_class,content FROM memories ORDER BY \
                 CASE WHEN review_after_ms IS NULL THEN 1 ELSE 0 END,review_after_ms,\
                 CASE priority_class WHEN 'protected' THEN 0 ELSE 1 END,id COLLATE BINARY",
            )
            .map_err(|error| error.to_string())?;
        let mut memories: Vec<serde_json::Value> = statement
            .query_map([], |row| {
                let sources: String = row.get(13)?;
                let mut item = serde_json::json!({
                    "id":row.get::<_,String>(0)?, "tier":row.get::<_,String>(1)?,
                    "scope":row.get::<_,String>(2)?, "contentHash":row.get::<_,Option<String>>(3)?,
                    "lifecycle":{"state":row.get::<_,String>(4)?,"effectiveFromMs":row.get::<_,Option<i64>>(5)?,"effectiveUntilMs":row.get::<_,Option<i64>>(6)?,"expiresAtMs":row.get::<_,Option<i64>>(7)?,"reviewAfterMs":row.get::<_,Option<i64>>(8)?,"supersededBy":row.get::<_,Option<String>>(9)?},
                    "priority":row.get::<_,String>(10)?, "confidence":row.get::<_,Option<f64>>(11)?,
                    "confidenceBasis":row.get::<_,Option<String>>(12)?,
                    "sourceRefs":serde_json::from_str::<serde_json::Value>(&sources).unwrap_or(serde_json::Value::Null),
                    "artifactFamily":row.get::<_,String>(14)?, "producer":row.get::<_,String>(15)?,
                    "recordType":row.get::<_,String>(16)?, "authority":row.get::<_,String>(17)?,
                    "influenceClass":row.get::<_,String>(18)?,
                });
                if include_content {
                    item["content"] = serde_json::Value::String(row.get(19)?);
                }
                Ok(item)
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|error: rusqlite::Error| error.to_string())?;
        drop(statement);
        let links: Vec<(String, String)> = memories
            .iter()
            .filter_map(|item| {
                Some((
                    item["id"].as_str()?.into(),
                    item["lifecycle"]["supersededBy"].as_str()?.into(),
                ))
            })
            .collect();
        for (rank, item) in memories.iter_mut().enumerate() {
            let id = item["id"].as_str().unwrap_or_default().to_string();
            item["queueRank"] = serde_json::json!(rank + 1);
            item["supersedes"] = serde_json::json!(links
                .iter()
                .filter_map(|(old, new)| (new == &id).then_some(old))
                .collect::<Vec<_>>());
            let mut events = conn.prepare("SELECT ts,event_kind,surface,session_id,trace_id,event_uid,installation_id,client,turn_id,artifact_id,identity_status,meta FROM memory_event_log WHERE memory_id=?1 ORDER BY event_id").map_err(|e| e.to_string())?;
            item["events"] = serde_json::Value::Array(events.query_map([&id], |row| {
                let meta: String = row.get(11)?;
                let meta = serde_json::from_str::<serde_json::Value>(&meta).unwrap_or_default();
                Ok(serde_json::json!({"ts":row.get::<_,String>(0)?,"kind":row.get::<_,String>(1)?,"surface":row.get::<_,String>(2)?,"sessionId":row.get::<_,Option<String>>(3)?,"traceId":row.get::<_,Option<String>>(4)?,"eventUid":row.get::<_,Option<String>>(5)?,"installationId":row.get::<_,Option<String>>(6)?,"client":row.get::<_,Option<String>>(7)?,"turnId":row.get::<_,Option<String>>(8)?,"artifactId":row.get::<_,Option<String>>(9)?,"identityStatus":row.get::<_,String>(10)?,"authority":meta.get("authority"),"actor":meta.get("actor"),"reasonRef":meta.get("reason_ref"),"originEventUid":meta.get("origin_event_uid")}))
            }).map_err(|e| e.to_string())?.collect::<Result<_,_>>().map_err(|e: rusqlite::Error| e.to_string())?);
            let mut evidence = conn.prepare("SELECT trace_id,outcome,verified,verdict_ref,ts FROM context_feedback WHERE candidate_id=?1 ORDER BY ts,trace_id").map_err(|e| e.to_string())?;
            item["reviewEvidence"] = serde_json::Value::Array(evidence.query_map([&id], |row| Ok(serde_json::json!({"traceId":row.get::<_,String>(0)?,"outcome":row.get::<_,String>(1)?,"verified":row.get::<_,i64>(2)? != 0,"verdictRef":row.get::<_,Option<String>>(3)?,"ts":row.get::<_,String>(4)?}))).map_err(|e| e.to_string())?.collect::<Result<_,_>>().map_err(|e: rusqlite::Error| e.to_string())?);
        }
        drop(conn);
        let report = serde_json::json!({
            "schemaVersion":1, "kind":"cortex.vault-review", "contentIncluded":include_content,
            "ordering":"reviewAfterMs asc nulls-last, protected first, id bytewise",
            "sections":{"memories":{"status":"available","source":"memories"},"events":{"status":"available","source":"memory_event_log"},"reviewEvidence":{"status":"available","source":"context_feedback"},"approvals":{"status":"unavailable","reason":"authoritative_table_absent"},"contextPackRefs":{"status":"unavailable","reason":"authoritative_table_absent"}},
            "memories":memories
        });
        let bytes = match format {
            "json" => serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?,
            "markdown" | "md" => vault_review_markdown(&report).into_bytes(),
            _ => return Err("vault review format must be json or markdown".into()),
        };
        atomic_review_write(path, &bytes)?;
        Ok(report["memories"].as_array().map_or(0, Vec::len))
    }

    pub fn export_md(&self, dir: &std::path::Path) -> usize {
        let ws_slug = crate::paths::resident_workspace()
            .or_else(crate::scope::workspace_root)
            .map(|root| crate::scope::path_to_scope(&root.to_string_lossy()));
        let rows: Vec<MarkdownExportRow> = {
            let conn = self.db.lock();
            conn.prepare(
                "SELECT id, scope_id, content, created_at, score, lifecycle_state, \
                 effective_from_ms, effective_until_ms, expires_at_ms, review_after_ms, \
                 superseded_by, priority_class, confidence, confidence_basis \
                 FROM memories WHERE COALESCE(artifact_family, '') != 'session'",
            )
            .and_then(|mut st| {
                st.query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                        r.get(12)?,
                        r.get(13)?,
                    ))
                })
                .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default()
        };
        let mut n = 0;
        for (
            id,
            scope,
            content,
            created_at,
            score,
            lifecycle_state,
            effective_from_ms,
            effective_until_ms,
            expires_at_ms,
            review_after_ms,
            superseded_by,
            priority_class,
            confidence,
            confidence_basis,
        ) in rows
        {
            let s_norm = scope.trim_start_matches('-');
            let canon = if ws_slug.as_deref() == Some(s_norm) {
                "WS".to_string()
            } else if let Some(rest) = ws_slug
                .as_deref()
                .and_then(|slug| s_norm.strip_prefix(&format!("{slug}-")))
            {
                format!("WS-{rest}")
            } else {
                scope.clone()
            };
            let name = id.rsplit('/').next().unwrap_or(&id);
            let safe: String = name
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || "-_.".contains(c) {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let sub = dir.join(&canon);
            if std::fs::create_dir_all(&sub).is_err() {
                continue;
            }
            let integer = |value: Option<i64>| {
                value
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "null".to_string())
            };
            let decimal = |value: Option<f64>| {
                value
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "null".to_string())
            };
            let text = |value: Option<String>| value.unwrap_or_else(|| "null".to_string());
            let body = format!(
                "---\nid: {id}\nscope: {scope}\nscore: {score}\ncreated_at: {created_at}\nlifecycle_state: {lifecycle_state}\neffective_from_ms: {}\neffective_until_ms: {}\nexpires_at_ms: {}\nreview_after_ms: {}\nsuperseded_by: {}\npriority_class: {priority_class}\nconfidence: {}\nconfidence_basis: {}\nexported_by: cortex export-md\n---\n\n{content}\n",
                integer(effective_from_ms),
                integer(effective_until_ms),
                integer(expires_at_ms),
                integer(review_after_ms),
                text(superseded_by),
                decimal(confidence),
                text(confidence_basis),
            );
            if std::fs::write(sub.join(format!("{safe}.md")), body).is_ok() {
                n += 1;
            }
        }
        n
    }

    pub fn record_injections(&self, ids: &[String]) -> Result<(), String> {
        self.record_injections_observed(ids, &MemoryEventContext::default())
    }

    pub fn record_injections_observed(
        &self,
        ids: &[String],
        context: &MemoryEventContext,
    ) -> Result<(), String> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut conn = self.db.lock();
        let tx = conn
            .transaction()
            .map_err(|e| self.persist_error(format!("injection transaction failed: {e}")))?;
        for id in ids {
            let changed = tx
                .execute(
                    "UPDATE memories SET inject_count = inject_count + 1 WHERE id = ?1",
                    rusqlite::params![id],
                )
                .map_err(|e| {
                    self.persist_error(format!("memory injection update failed for {id}: {e}"))
                })?;
            if changed != 1 {
                return Err(self.persist_error(format!("memory injection target not found: {id}")));
            }
            let scope_id = tx
                .query_row(
                    "SELECT scope_id FROM memories WHERE id = ?1",
                    rusqlite::params![id],
                    |row| row.get::<_, String>(0),
                )
                .map_err(|e| {
                    self.persist_error(format!("memory injection scope load failed for {id}: {e}"))
                })?;
            log_memory_event(
                &self.operation_attribution,
                &tx,
                MemoryEvent {
                    kind: "inject",
                    memory_id: Some(id),
                    scope_id: Some(&scope_id),
                    context,
                    quantity: 1,
                    metadata: None,
                },
            )
            .map_err(|e| {
                self.persist_error(format!("memory injection event failed for {id}: {e}"))
            })?;
        }
        tx.commit()
            .map_err(|e| self.persist_error(format!("injection commit failed: {e}")))?;
        drop(conn);
        self.flush_event_outbox()?;
        self.clear_last_persist_error();
        Ok(())
    }

    pub fn inject_count(&self, id: &str) -> u32 {
        self.db
            .lock()
            .query_row(
                "SELECT inject_count FROM memories WHERE id = ?1",
                rusqlite::params![id],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as u32)
            .unwrap_or(0)
    }

    /// Full content fetch for `id`. This records retrieval/access only; downstream value requires
    /// explicit receipt-linked feedback and is never inferred from the read itself.
    pub fn get_full(&self, id: &str) -> Result<(String, u32), String> {
        self.get_full_observed(id, &MemoryEventContext::default())
    }

    pub fn get_full_observed(
        &self,
        id: &str,
        context: &MemoryEventContext,
    ) -> Result<(String, u32), String> {
        let content = {
            let reg = self
                .registry
                .read()
                .map_err(|_| "registry lock poisoned".to_string())?;
            reg.get(id)
                .map(|e| e.content.clone())
                .ok_or_else(|| format!("no memory with id {id:?}"))?
        };
        let access_count = self.record_use_observed(id, context)?;
        Ok((content, access_count))
    }
}

fn vault_review_markdown(report: &serde_json::Value) -> String {
    let mut out = format!(
        "# Cortex vault review\n\nSchema: 1\n\nContent included: {}\n\n## Section availability\n\n",
        report["contentIncluded"]
    );
    for name in [
        "memories",
        "events",
        "reviewEvidence",
        "approvals",
        "contextPackRefs",
    ] {
        out.push_str(&format!(
            "- `{name}`: {}\n",
            serde_json::to_string(&report["sections"][name]).unwrap_or_default()
        ));
    }
    for (index, memory) in report["memories"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let mut metadata = memory.clone();
        let content = metadata
            .as_object_mut()
            .and_then(|item| item.remove("content"));
        out.push_str(&format!("\n## Review item {}\n\nMetadata:\n\n", index + 1));
        for line in serde_json::to_string_pretty(&metadata)
            .unwrap_or_default()
            .lines()
        {
            out.push_str(&format!("    {line}\n"));
        }
        if let Some(content) = content.and_then(|value| value.as_str().map(str::to_string)) {
            out.push_str("\nContent:\n\n");
            for line in content.lines() {
                out.push_str(&format!("    {line}\n"));
            }
        }
    }
    out
}

fn atomic_review_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut payload = bytes.to_vec();
    if !payload.ends_with(b"\n") {
        payload.push(b'\n');
    }
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut cursor = PathBuf::new();
    for component in parent.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err("vault export path is unsafe".into());
        }
        cursor.push(component);
        if std::fs::symlink_metadata(&cursor).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err("vault export path is unsafe".into());
        }
    }
    let parent_meta = std::fs::symlink_metadata(parent)
        .map_err(|e| format!("vault export parent unavailable: {e}"))?;
    if !parent_meta.is_dir() || parent_meta.file_type().is_symlink() || path.file_name().is_none() {
        return Err("vault export path is unsafe".into());
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err("vault export target must be a regular file".into());
        }
        if std::fs::read(path).map_err(|e| e.to_string())? == payload {
            return Ok(());
        }
    }
    static TEMP_ID: AtomicU64 = AtomicU64::new(0);
    let Some(name) = path.file_name() else {
        return Err("vault export path is unsafe".into());
    };
    let name = name.to_string_lossy();
    let temp = parent.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| format!("vault export temp create failed: {e}"))?;
        file.write_all(&payload)
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("vault export write failed: {e}"))?;
        rightkit_fs::publish_file(&temp, path)
            .map_err(|e| format!("vault export atomic replace failed: {e}"))
    })();
    if result.is_err() {
        crate::paths::remove_file_reporting(&temp, "vault export temp file");
    }
    result
}

/// The number moves when the shape of an insight item does, so that a batch
/// applied in an older shape can be applied again.
pub(crate) const ADAPT_INSIGHTS_BATCH_PREFIX: &str = "adapt-insights-v2-";

pub(crate) fn refuse_secret_material(content: &str, keywords: &[String]) -> Result<(), String> {
    let found = crate::pull::secret_check::detect(content).or_else(|| {
        keywords.iter().find_map(|keyword| {
            crate::pull::secret_check::detect(keyword)
                .or_else(|| crate::pull::secret_check::detect(&keyword.to_uppercase()))
        })
    });
    match found {
        Some(class) => Err(format!(
            "memory_secret_refused: the text carries secret material ({class}); nothing was stored"
        )),
        None => Ok(()),
    }
}

fn keywords_of(goal: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "and", "with", "that", "this", "from", "into", "your", "create", "make", "file",
        "then", "have", "should", "would", "could", "about",
    ];
    let mut seen = std::collections::HashSet::new();
    goal.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 4 && !STOP.contains(w))
        .filter(|w| seen.insert(w.to_string()))
        .map(|w| w.to_string())
        .collect()
}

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

fn backup_row_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CortexBackupRowV1> {
    Ok(CortexBackupRowV1 {
        id: row.get(0)?,
        tier: row.get(1)?,
        content: row.get(2)?,
        keywords: row.get(3)?,
        score: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
        access_count: row.get(7)?,
        embedding_q: row.get(8)?,
        scope_id: row.get(9)?,
        inject_count: row.get(10)?,
        content_hash: row.get(11)?,
        embed_model: row.get(12)?,
        source_ids: row.get(13)?,
        artifact_family: row.get(14)?,
        producer: row.get(15)?,
        record_type: row.get(16)?,
        authority: row.get(17)?,
        influence_class: row.get(18)?,
        lifecycle_state: row.get(19)?,
        effective_from_ms: row.get(20)?,
        effective_until_ms: row.get(21)?,
        expires_at_ms: row.get(22)?,
        review_after_ms: row.get(23)?,
        superseded_by: row.get(24)?,
        priority_class: row.get(25)?,
        confidence: row.get(26)?,
        confidence_basis: row.get(27)?,
        sensitivity: row.get(28)?,
        derivation: row.get(29)?,
        quarantined_at: None,
        reason: None,
    })
}

fn backup_quarantine_row_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CortexBackupRowV1> {
    let mut backup_row = backup_row_from_row(row)?;
    backup_row.quarantined_at = row.get(30)?;
    backup_row.reason = row.get(31)?;
    Ok(backup_row)
}

fn hash_len_prefixed(hasher: &mut Sha256Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

fn hash_opt_len_prefixed(hasher: &mut Sha256Hasher, bytes: Option<&[u8]>) {
    match bytes {
        Some(bytes) => {
            hasher.update(&[1u8]);
            hash_len_prefixed(hasher, bytes);
        }
        None => hasher.update(&[0u8]),
    }
}

fn cortex_backup_digest(
    memories: &[CortexBackupRowV1],
    quarantined: &[CortexBackupRowV1],
    links: &[CortexBackupLinkV1],
    suppression: &[CortexBackupSuppressionV1],
    relations: &[CortexBackupRelationV1],
    agent_sources: &[crate::cortex_lifecycle::AgentMemorySourceRowV1],
) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update(b"membrane.cortex-backup-digest.v2");
    for section in [memories, quarantined] {
        for row in section {
            for field in [
                row.id.as_str(),
                row.tier.as_str(),
                row.content.as_str(),
                row.keywords.as_str(),
                row.created_at.as_str(),
                row.updated_at.as_str(),
                row.scope_id.as_str(),
                row.source_ids.as_str(),
                row.artifact_family.as_str(),
                row.producer.as_str(),
                row.record_type.as_str(),
                row.authority.as_str(),
                row.influence_class.as_str(),
                row.lifecycle_state.as_str(),
                row.priority_class.as_str(),
            ] {
                hash_len_prefixed(&mut hasher, field.as_bytes());
            }
            hash_len_prefixed(&mut hasher, row.score.to_bits().to_le_bytes().as_slice());
            hash_len_prefixed(&mut hasher, row.access_count.to_le_bytes().as_slice());
            hash_len_prefixed(&mut hasher, row.inject_count.to_le_bytes().as_slice());
            hash_opt_len_prefixed(&mut hasher, row.embedding_q.as_deref());
            for field in [
                row.content_hash.as_deref(),
                row.embed_model.as_deref(),
                row.superseded_by.as_deref(),
                row.confidence_basis.as_deref(),
                row.quarantined_at.as_deref(),
                row.reason.as_deref(),
            ] {
                hash_opt_len_prefixed(&mut hasher, field.map(|s| s.as_bytes()));
            }
            for field in [
                row.effective_from_ms,
                row.effective_until_ms,
                row.expires_at_ms,
                row.review_after_ms,
            ] {
                hash_opt_len_prefixed(
                    &mut hasher,
                    field
                        .map(|v| v.to_le_bytes())
                        .as_ref()
                        .map(|b| b.as_slice()),
                );
            }
            hash_opt_len_prefixed(
                &mut hasher,
                row.confidence
                    .map(|v| v.to_bits().to_le_bytes())
                    .as_ref()
                    .map(|b| b.as_slice()),
            );
            hash_len_prefixed(&mut hasher, row.sensitivity.as_bytes());
            hash_len_prefixed(&mut hasher, row.derivation.as_bytes());
        }
        hash_len_prefixed(&mut hasher, b"\x01section-end");
    }
    for link in links {
        hash_len_prefixed(&mut hasher, link.src_id.as_bytes());
        hash_len_prefixed(&mut hasher, link.dst_slug.as_bytes());
    }
    hash_len_prefixed(&mut hasher, b"\x01links-end");
    if !suppression.is_empty() {
        hash_len_prefixed(&mut hasher, b"suppression");
        for row in suppression {
            for field in [
                row.memory_id.as_str(),
                row.scope_id.as_str(),
                row.content_hash.as_str(),
                row.decision_hash.as_str(),
            ] {
                hash_len_prefixed(&mut hasher, field.as_bytes());
            }
            hash_len_prefixed(&mut hasher, &[u8::from(row.suppressed)]);
        }
    }
    {
        hash_len_prefixed(&mut hasher, b"\x01relations");
        for relation in relations {
            for field in [
                relation.relation_id.as_str(),
                relation.source_id.as_str(),
                relation.target_id.as_str(),
                relation.relation.as_str(),
                relation.provenance_producer.as_str(),
                relation.provenance_ref.as_str(),
                relation.created_at.as_str(),
            ] {
                hash_len_prefixed(&mut hasher, field.as_bytes());
            }
        }
        hash_len_prefixed(&mut hasher, b"\x01relations-end");
    }
    {
        hash_len_prefixed(&mut hasher, b"\x01agent-sources");
        for row in agent_sources {
            for field in [
                row.memory_id.as_str(),
                row.request_id.as_str(),
                row.repository_id.as_str(),
                row.scope_id.as_str(),
                row.caller_id.as_str(),
                row.raw_sha256.as_str(),
                row.caller_input_json.as_str(),
            ] {
                hash_len_prefixed(&mut hasher, field.as_bytes());
            }
            hash_len_prefixed(&mut hasher, &row.raw_body);
            hash_len_prefixed(&mut hasher, row.recorded_at_ms.to_le_bytes().as_slice());
        }
        hash_len_prefixed(&mut hasher, b"\x01agent-sources-end");
    }
    format!("sha256:{}", hasher.finalize())
}

fn restore_backup_row(
    tx: &rusqlite::Transaction<'_>,
    row: &CortexBackupRowV1,
    quarantined: bool,
) -> Result<(), String> {
    if quarantined {
        let quarantined_at = row.quarantined_at.as_ref().ok_or_else(|| {
            format!(
                "backup restore of {} failed: quarantine row missing quarantined_at",
                row.id
            )
        })?;
        let reason = row.reason.as_ref().ok_or_else(|| {
            format!(
                "backup restore of {} failed: quarantine row missing reason",
                row.id
            )
        })?;
        // The default triple is also what a backup of a row without a record
        // carries, so it is not written back as one.
        let recorded = MemoryRecordMetadata {
            artifact_family: row.artifact_family.clone(),
            producer: row.producer.clone(),
            record_type: row.record_type.clone(),
        };
        let recorded =
            Some(recorded).filter(|recorded| *recorded != MemoryRecordMetadata::default());
        tx.execute(
            "INSERT INTO memory_quarantine
             (id, tier, content, keywords, score, created_at, updated_at, access_count,
              embedding_q, scope_id, inject_count, content_hash, embed_model,
              source_ids, authority, influence_class,
              lifecycle_state, effective_from_ms, effective_until_ms, expires_at_ms,
              review_after_ms, superseded_by, priority_class, confidence, confidence_basis,
              sensitivity, derivation, quarantined_at, reason,
              artifact_family, producer, record_type)
             VALUES
              (:id, :tier, :content, :keywords, :score, :created_at, :updated_at, :access_count,
               :embedding_q, :scope_id, :inject_count, :content_hash, :embed_model,
               :source_ids, :authority, :influence_class,
               :lifecycle_state, :effective_from_ms, :effective_until_ms, :expires_at_ms,
               :review_after_ms, :superseded_by, :priority_class, :confidence, :confidence_basis,
               :sensitivity, :derivation, :quarantined_at, :reason,
               :artifact_family, :producer, :record_type)",
            rusqlite::named_params! {
                ":id": row.id,
                ":tier": row.tier,
                ":content": row.content,
                ":keywords": row.keywords,
                ":score": row.score,
                ":created_at": row.created_at,
                ":updated_at": row.updated_at,
                ":access_count": row.access_count,
                ":embedding_q": row.embedding_q,
                ":scope_id": row.scope_id,
                ":inject_count": row.inject_count,
                ":content_hash": row.content_hash,
                ":embed_model": row.embed_model,
                ":source_ids": row.source_ids,
                ":authority": row.authority,
                ":influence_class": row.influence_class,
                ":lifecycle_state": row.lifecycle_state,
                ":effective_from_ms": row.effective_from_ms,
                ":effective_until_ms": row.effective_until_ms,
                ":expires_at_ms": row.expires_at_ms,
                ":review_after_ms": row.review_after_ms,
                ":superseded_by": row.superseded_by,
                ":priority_class": row.priority_class,
                ":confidence": row.confidence,
                ":confidence_basis": row.confidence_basis,
                ":sensitivity": row.sensitivity,
                ":derivation": row.derivation,
                ":quarantined_at": quarantined_at,
                ":reason": reason,
                ":artifact_family": recorded.as_ref().map(|r| r.artifact_family.as_str()),
                ":producer": recorded.as_ref().map(|r| r.producer.as_str()),
                ":record_type": recorded.as_ref().map(|r| r.record_type.as_str()),
            },
        )
        .map_err(|error| format!("backup restore of {} failed: {error}", row.id))?;
    } else {
        tx.execute(
            "INSERT INTO memories
             (id, tier, content, keywords, score, created_at, updated_at, access_count,
              embedding_q, scope_id, inject_count, content_hash, embed_model,
              source_ids, artifact_family, producer, record_type, authority, influence_class,
              lifecycle_state, effective_from_ms, effective_until_ms, expires_at_ms,
              review_after_ms, superseded_by, priority_class, confidence, confidence_basis,
              sensitivity, derivation)
             VALUES
              (:id, :tier, :content, :keywords, :score, :created_at, :updated_at, :access_count,
               :embedding_q, :scope_id, :inject_count, :content_hash, :embed_model,
               :source_ids, :artifact_family, :producer, :record_type, :authority, :influence_class,
               :lifecycle_state, :effective_from_ms, :effective_until_ms, :expires_at_ms,
               :review_after_ms, :superseded_by, :priority_class, :confidence, :confidence_basis,
               :sensitivity, :derivation)",
            rusqlite::named_params! {
                ":id": row.id,
                ":tier": row.tier,
                ":content": row.content,
                ":keywords": row.keywords,
                ":score": row.score,
                ":created_at": row.created_at,
                ":updated_at": row.updated_at,
                ":access_count": row.access_count,
                ":embedding_q": row.embedding_q,
                ":scope_id": row.scope_id,
                ":inject_count": row.inject_count,
                ":content_hash": row.content_hash,
                ":embed_model": row.embed_model,
                ":source_ids": row.source_ids,
                ":artifact_family": row.artifact_family,
                ":producer": row.producer,
                ":record_type": row.record_type,
                ":authority": row.authority,
                ":influence_class": row.influence_class,
                ":lifecycle_state": row.lifecycle_state,
                ":effective_from_ms": row.effective_from_ms,
                ":effective_until_ms": row.effective_until_ms,
                ":expires_at_ms": row.expires_at_ms,
                ":review_after_ms": row.review_after_ms,
                ":superseded_by": row.superseded_by,
                ":priority_class": row.priority_class,
                ":confidence": row.confidence,
                ":confidence_basis": row.confidence_basis,
                ":sensitivity": row.sensitivity,
                ":derivation": row.derivation,
            },
        )
        .map_err(|error| format!("backup restore of {} failed: {error}", row.id))?;
    }
    Ok(())
}

fn sanitize_memory_id(value: &str) -> String {
    value
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':') {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(160)
        .collect()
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
            .try_put_verified_adapt_insights(&[first.clone()])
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

    #[test]
    fn the_row_named_after_the_family_is_superseded_and_kept() {
        let store = MemoryStore::new();
        let sealed = issue("cargo");
        let text = serde_json::to_string(&sealed).unwrap();
        let old = store
            .try_put(
                "repeated_command",
                &text,
                "global",
                rightkit_memory_core::MemoryTier::Semantic,
            )
            .unwrap();
        store
            .db()
            .lock()
            .execute(
                "UPDATE memories SET artifact_family='adapt', record_type='insight_issue'",
                [],
            )
            .unwrap();
        store
            .try_put_verified_adapt_insights(std::slice::from_ref(&sealed))
            .unwrap();
        let (state, successor, content): (String, String, String) = store
            .db()
            .lock()
            .query_row(
                "SELECT lifecycle_state, superseded_by, content FROM memories WHERE id=?1",
                [&old],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(state, "superseded");
        assert_eq!(successor, format!("global/{}", sealed.issue_id));
        assert_eq!(content, text);
    }
}
