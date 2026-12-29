pub use crate::review_guard::*;
use rightkit_context_protocol::background_review::BackgroundReviewCursorV1;
use rightkit_context_protocol::background_review::BackgroundReviewEventRangeV1;
use rightkit_context_protocol::background_review::BackgroundReviewForegroundMemoryStateV1;
use rightkit_context_protocol::background_review::BackgroundReviewInputSelectionCandidateV1;
use rightkit_context_protocol::background_review::BackgroundReviewInputSelectionSkipReasonV1;
use rightkit_context_protocol::background_review::BackgroundReviewInputSelectionSkippedV1;
use rightkit_context_protocol::background_review::BackgroundReviewInputSelectionV1;
use rightkit_context_protocol::background_review::BackgroundReviewProvenanceRefV1;
use rightkit_context_protocol::background_review::BackgroundReviewSessionEventV1;
use rightkit_context_protocol::background_review::BackgroundSemanticReviewRequestV1;
use rightkit_context_protocol::background_review::BackgroundSemanticReviewResultV1;
use rightkit_context_protocol::background_review::BackgroundSemanticReviewStatusV1;
use rightkit_context_protocol::canonical_json_of;
use rightkit_context_protocol::digest_str;
use rightkit_context_protocol::BackgroundReviewActivitySignalV1;
use rightkit_context_protocol::BackgroundReviewConfigError;
use rightkit_context_protocol::BackgroundReviewConfigV1;
use rightkit_context_protocol::BackgroundReviewExecutionStatusV1;
use rightkit_context_protocol::BackgroundReviewExecutionV1;
use rightkit_context_protocol::BackgroundReviewJobKindV1;
use rightkit_context_protocol::BackgroundReviewJobV1;
use rightkit_context_protocol::BackgroundReviewObservationReceiptV1;
use rightkit_context_protocol::BackgroundReviewObservationV1;
use rightkit_context_protocol::BackgroundReviewProposalRefV1;
use rightkit_context_protocol::BackgroundReviewReasonV1;
use rightkit_context_protocol::BackgroundReviewStatusV1;
pub use rightkit_context_store::background_review::*;
use rightkit_memory_core::review::bound_memory_candidate_extraction_window_with_state;
use rightkit_memory_core::review::select_review_input;
use rightkit_memory_core::review::validate_memory_candidates_for_window;
use rightkit_memory_core::review::validate_semantic_curation_proposals;
use rightkit_memory_core::review::DeterministicReviewLimitsV1;
use rightkit_memory_core::review::ForegroundMemoryEmissionV1;
use rightkit_memory_core::review::ForegroundMemoryStateV1;
use rightkit_memory_core::review::MemoryCandidateExtractionDecisionV1;
use rightkit_memory_core::review::MemoryCandidateExtractionLimitsV1;
use rightkit_memory_core::review::MemoryCandidateV1;
use rightkit_memory_core::review::ReviewInputSelectionLimitsV1;
use rightkit_memory_core::review::SemanticCurationProposalV1;
use rightkit_memory_core::review::DETERMINISTIC_REVIEW_ANALYZER_ID;
use rightkit_memory_core::review::DETERMINISTIC_REVIEW_ANALYZER_VERSION;
use rightkit_memory_core::review::REVIEW_INPUT_NOVELTY_FLOOR;
use rightkit_memory_core::EventCursor;
use rightkit_memory_core::SessionEvent;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

mod execution;
pub use execution::{
    analyzer_event, core_event, core_foreground_state, deterministic_job_id, execution_reason,
    proposal_ref, safe_selected_cursor, unix_ms,
};
pub use execution::{build_background_semantic_review_request, execute_background_review};

/// Default fail-closed configuration location beneath workspace root.
pub const DEFAULT_CONFIG_RELATIVE_PATH: &str = ".membrane/background-review.json";
/// One initial attempt plus one retry is permitted for each job id.
pub const MAX_ATTEMPTS: u8 = 2;

/// Result of asking scheduler to admit one job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundReviewDecision {
    Started { attempt: u8 },
    Deferred { reason: BackgroundReviewReasonV1 },
}

/// Terminal result supplied when producer finishes one admitted job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundReviewCompletion {
    Completed,
    Failed,
    FailedWithReason(BackgroundReviewReasonV1),
}

/// Result of converting one host activity signal into one scheduler decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackgroundReviewProduction {
    Started {
        job: BackgroundReviewJobV1,
        attempt: u8,
    },
    Deferred {
        reason: BackgroundReviewReasonV1,
    },
}

/// Learner output is intentionally limited to opaque proposal references. A
/// semantic learner cannot write Cortex through this interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackgroundReviewLearnerResult {
    Proposals(Vec<BackgroundReviewProposalRefV1>),
    Blocked(BackgroundReviewReasonV1),
    Failed(BackgroundReviewReasonV1),
}

/// Semantic learner boundary. Implementations own model/provider access; this
/// runtime never synthesizes learner output.
pub trait BackgroundReviewLearner: Send + Sync {
    fn execute(&self, job: &BackgroundReviewJobV1) -> BackgroundReviewLearnerResult;
}

/// Proposal handoff boundary. Implementations may forward opaque references to
/// a governed proposal/admission path, but cannot receive a Cortex store here.
pub trait BackgroundReviewProposalSink: Send + Sync {
    fn submit(
        &self,
        job: &BackgroundReviewJobV1,
        proposals: &[BackgroundReviewProposalRefV1],
    ) -> Result<(), BackgroundReviewReasonV1>;
}

/// Default learner while no production semantic provider is wired.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoSemanticReviewLearner;

impl BackgroundReviewLearner for NoSemanticReviewLearner {
    fn execute(&self, _job: &BackgroundReviewJobV1) -> BackgroundReviewLearnerResult {
        BackgroundReviewLearnerResult::Blocked(BackgroundReviewReasonV1::SemanticProviderNotWired)
    }
}

/// Bounded durable sink for content-free H5 receipts. The path is supplied by
/// the caller so storage ownership remains outside the learner.
pub trait BackgroundReviewObservationSink: Send + Sync {
    fn append(
        &self,
        receipts: &[BackgroundReviewObservationReceiptV1],
    ) -> Result<(), BackgroundReviewSinkError>;
}

#[derive(Debug, thiserror::Error)]
pub enum BackgroundReviewSinkError {
    #[error("background review observation is invalid: {0}")]
    Invalid(String),
    #[error("background review observation JSON could not be encoded: {0}")]
    Encode(String),
    #[error("background review observation sink received too many records")]
    BatchLimit,
    #[error("background review observation exceeds the record byte limit")]
    RecordLimit,
    #[error("background review observation sink is full")]
    FileLimit,
    #[error("background review observation sink IO failed: {0}")]
    Io(String),
}

/// JSONL sink used by the resident when a durable H5 sidecar is configured.
#[derive(Debug, Clone)]
pub struct JsonlBackgroundReviewObservationSink {
    path: PathBuf,
}

/// Default H5 observation sidecar beneath workspace root.
pub const DEFAULT_OBSERVATIONS_RELATIVE_PATH: &str =
    ".membrane/background-review-observations.jsonl";
/// Maximum number of receipts written by one append call.
pub const MAX_OBSERVATION_BATCH: usize = 256;
/// Maximum serialized receipt size including no trailing newline.
pub const MAX_OBSERVATION_RECORD_BYTES: usize = 16 * 1024;
/// Maximum durable H5 sidecar size.
pub const MAX_OBSERVATION_FILE_BYTES: u64 = 1024 * 1024;

impl JsonlBackgroundReviewObservationSink {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn from_workspace_root(workspace_root: impl AsRef<Path>) -> Self {
        Self::new(
            workspace_root
                .as_ref()
                .join(DEFAULT_OBSERVATIONS_RELATIVE_PATH),
        )
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl BackgroundReviewObservationSink for JsonlBackgroundReviewObservationSink {
    fn append(
        &self,
        receipts: &[BackgroundReviewObservationReceiptV1],
    ) -> Result<(), BackgroundReviewSinkError> {
        if receipts.is_empty() {
            return Ok(());
        }
        if receipts.len() > MAX_OBSERVATION_BATCH {
            return Err(BackgroundReviewSinkError::BatchLimit);
        }
        let mut payload = Vec::new();
        for receipt in receipts {
            receipt
                .validate()
                .map_err(|error| BackgroundReviewSinkError::Invalid(error.to_string()))?;
            let line = serde_json::to_vec(receipt)
                .map_err(|error| BackgroundReviewSinkError::Encode(error.to_string()))?;
            if line.len() > MAX_OBSERVATION_RECORD_BYTES {
                return Err(BackgroundReviewSinkError::RecordLimit);
            }
            payload.extend_from_slice(&line);
            payload.push(b'\n');
        }
        let existing = fs::metadata(&self.path)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        // The cap bounds disk, but refusing the write forever is not what
        // bounds it — rotation does. A full sidecar used to kill the
        // observation rail permanently and make the resident log
        // `sink_unavailable` on every tick, with no recovery short of an
        // operator deleting the file. Keep one previous generation and
        // continue: at most two files, and the rail stays alive.
        if existing.saturating_add(payload.len() as u64) > MAX_OBSERVATION_FILE_BYTES {
            if payload.len() as u64 > MAX_OBSERVATION_FILE_BYTES {
                return Err(BackgroundReviewSinkError::FileLimit);
            }
            let rotated = self.path.with_extension("jsonl.1");
            fs::rename(&self.path, &rotated)
                .map_err(|error| BackgroundReviewSinkError::Io(error.to_string()))?;
        }
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)
                .map_err(|error| BackgroundReviewSinkError::Io(error.to_string()))?;
        }
        rightkit_fs::append_record(&self.path, &payload, rightkit_fs::AppendOptions::default())
            .map(|_| ())
            .map_err(|error| BackgroundReviewSinkError::Io(error.to_string()))
    }
}

/// Activity-to-job adapter. It accepts only host-provided activity and token
/// measurements, and reports missing measurements as typed deferrals.
pub struct BackgroundReviewProducer<'a> {
    scheduler: &'a BackgroundReviewScheduler,
}

impl<'a> BackgroundReviewProducer<'a> {
    pub fn new(scheduler: &'a BackgroundReviewScheduler) -> Self {
        Self { scheduler }
    }

    pub fn admit(
        &self,
        signal: &BackgroundReviewActivitySignalV1,
        kind: BackgroundReviewJobKindV1,
        observed_at_unix_ms: u64,
    ) -> BackgroundReviewProduction {
        if signal.validate().is_err() {
            self.scheduler
                .observe_deferred(BackgroundReviewReasonV1::InvalidJob, observed_at_unix_ms);
            return BackgroundReviewProduction::Deferred {
                reason: BackgroundReviewReasonV1::InvalidJob,
            };
        }
        self.scheduler
            .set_foreground_active(signal.foreground_active, observed_at_unix_ms);
        self.scheduler.record_activity(signal.activity_units);
        let Some(input_tokens) = signal.input_tokens else {
            self.scheduler.observe_deferred(
                BackgroundReviewReasonV1::ModelInputUnavailable,
                observed_at_unix_ms,
            );
            return BackgroundReviewProduction::Deferred {
                reason: BackgroundReviewReasonV1::ModelInputUnavailable,
            };
        };
        let job = BackgroundReviewJobV1 {
            schema_version: BackgroundReviewJobV1::SCHEMA_VERSION,
            job_id: deterministic_job_id(signal, kind),
            kind,
            turn_id: signal.turn_id.clone(),
            input_tokens,
            requested_at_unix_ms: signal.observed_at_unix_ms,
        };
        match self.scheduler.start(job.clone(), observed_at_unix_ms) {
            BackgroundReviewDecision::Started { attempt } => {
                BackgroundReviewProduction::Started { job, attempt }
            }
            BackgroundReviewDecision::Deferred { reason } => {
                BackgroundReviewProduction::Deferred { reason }
            }
        }
    }
}

pub const BACKGROUND_SEMANTIC_CAPABILITY: &str = "proposal_only";

/// Input assembled by resident-owned source adapters. Events must already be
/// after cursor; request validation enforces this before provider execution.
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundSemanticReviewInputV1 {
    pub task_id: Option<String>,
    pub cursor: EventCursor,
    pub events: Vec<SessionEvent>,
    /// Events before the cursor form the deterministic nearest-neighbour
    /// baseline; they are never candidates for the current run.
    pub reviewed_baseline: Vec<SessionEvent>,
    pub foreground_memory_state: ForegroundMemoryStateV1,
}

impl BackgroundSemanticReviewInputV1 {
    pub fn session_id(&self) -> &str {
        &self.cursor.session_id
    }
}

pub use BackgroundReviewProposalAdmission as BackgroundSemanticProposalSink;

/// Proposal queue used when a deployment supplies no in-process Cortex
/// admission object. It records proposal payloads for a governed consumer; it
/// never writes a durable memory record.
#[derive(Debug, Clone)]
pub struct JsonlBackgroundReviewProposalAdmission {
    path: PathBuf,
}
pub const MAX_PROPOSAL_RECORD_BYTES: usize = 128 * 1024;
pub const MAX_PROPOSAL_FILE_BYTES: u64 = 8 * 1024 * 1024;

impl JsonlBackgroundReviewProposalAdmission {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn from_workspace_root(workspace_root: impl AsRef<Path>) -> Self {
        Self::new(
            workspace_root
                .as_ref()
                .join(DEFAULT_PROPOSALS_RELATIVE_PATH),
        )
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn append<T: serde::Serialize>(
        &self,
        job: &BackgroundReviewJobV1,
        kind: &'static str,
        values: &[T],
    ) -> Result<(), BackgroundReviewReasonV1> {
        if values.is_empty() {
            return Ok(());
        }
        let mut bytes = Vec::new();
        for value in values {
            let record = serde_json::json!({
                "schemaVersion": BackgroundReviewExecutionV1::SCHEMA_VERSION,
                "jobId": job.job_id.as_str(),
                "kind": kind,
                "proposal": value,
            });
            let line = serde_json::to_vec(&record)
                .map_err(|_| BackgroundReviewReasonV1::ProposalSinkUnavailable)?;
            if line.len() > MAX_PROPOSAL_RECORD_BYTES {
                return Err(BackgroundReviewReasonV1::ProposalSinkUnavailable);
            }
            bytes.extend_from_slice(&line);
            bytes.push(b'\n');
        }
        let existing = fs::metadata(&self.path)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        if existing.saturating_add(bytes.len() as u64) > MAX_PROPOSAL_FILE_BYTES {
            return Err(BackgroundReviewReasonV1::ProposalSinkUnavailable);
        }
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)
                .map_err(|_| BackgroundReviewReasonV1::ProposalSinkUnavailable)?;
        }
        rightkit_fs::append_record(&self.path, &bytes, rightkit_fs::AppendOptions::default())
            .map(|_| ())
            .map_err(|_| BackgroundReviewReasonV1::ProposalSinkUnavailable)
    }
}

impl BackgroundReviewProposalAdmission for JsonlBackgroundReviewProposalAdmission {
    fn admit_curation(
        &self,
        job: &BackgroundReviewJobV1,
        proposals: &[SemanticCurationProposalV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        self.append(job, "semantic_curation", proposals)
    }

    fn admit_memory_candidates(
        &self,
        job: &BackgroundReviewJobV1,
        candidates: &[MemoryCandidateV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        self.append(job, "memory_candidate", candidates)
    }

    fn admit_adapt_proposals(
        &self,
        job: &BackgroundReviewJobV1,
        proposals: &[rightkit_adapt::learner::AdaptLearnerProposalV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        self.append(job, "adapt_proposal", proposals)
    }
}

/// In-memory monotonic cursor used by one resident lifetime. A caller may wrap
/// it with a durable cursor source, but cursor advancement remains gated by
/// successful proposal admission in [`execute_background_semantic_review`].
#[derive(Debug, Default)]
pub struct BackgroundReviewCursorStore {
    cursors: Mutex<HashMap<String, EventCursor>>,
}

impl BackgroundReviewCursorStore {
    pub fn get(&self, session_id: &str) -> Result<EventCursor, BackgroundReviewReasonV1> {
        if session_id.trim().is_empty() {
            return Err(BackgroundReviewReasonV1::CursorInputUnavailable);
        }
        let cursors = self
            .cursors
            .lock()
            .map_err(|_| BackgroundReviewReasonV1::CursorInputUnavailable)?;
        Ok(cursors
            .get(session_id)
            .cloned()
            .unwrap_or_else(|| EventCursor {
                session_id: session_id.to_string(),
                last_seq: 0,
            }))
    }

    pub fn set_initial(&self, cursor: EventCursor) -> Result<(), BackgroundReviewReasonV1> {
        if cursor.session_id.trim().is_empty() {
            return Err(BackgroundReviewReasonV1::CursorInputUnavailable);
        }
        let mut cursors = self
            .cursors
            .lock()
            .map_err(|_| BackgroundReviewReasonV1::CursorInputUnavailable)?;
        cursors.entry(cursor.session_id.clone()).or_insert(cursor);
        Ok(())
    }

    pub fn advance(
        &self,
        cursor: &BackgroundReviewCursorV1,
    ) -> Result<(), BackgroundReviewReasonV1> {
        cursor
            .validate()
            .map_err(|_| BackgroundReviewReasonV1::CursorInputUnavailable)?;
        let mut cursors = self
            .cursors
            .lock()
            .map_err(|_| BackgroundReviewReasonV1::CursorInputUnavailable)?;
        let current = cursors
            .entry(cursor.session_id.clone())
            .or_insert_with(|| EventCursor {
                session_id: cursor.session_id.clone(),
                last_seq: 0,
            });
        if cursor.last_seq < current.last_seq {
            return Err(BackgroundReviewReasonV1::CursorInputUnavailable);
        }
        current.last_seq = cursor.last_seq;
        Ok(())
    }
}

/// Typed provider transport failures. No failure is converted into an empty
/// semantic result.
#[derive(Debug, thiserror::Error)]
pub enum BackgroundSemanticReviewProviderError {
    #[error("background semantic provider configuration is unavailable: {0}")]
    Configuration(String),
    #[error("background semantic provider is unavailable: {0}")]
    Unavailable(String),
    #[error("background semantic provider request timed out")]
    Timeout,
    #[error("background semantic provider authentication failed")]
    Authentication,
    #[error("background semantic provider protocol failed: {0}")]
    Protocol(String),
    #[error("background semantic provider returned invalid result: {0}")]
    InvalidResult(String),
    #[error("background semantic provider request encoding failed: {0}")]
    Encode(String),
    #[error("background semantic provider IO failed: {0}")]
    Io(String),
}

/// One provider seam serves Adapt review, Cortex semantic Dream, and Cortex
/// memory extraction.
pub trait BackgroundSemanticReviewProvider: Send + Sync {
    fn execute(
        &self,
        request: &BackgroundSemanticReviewRequestV1,
    ) -> Result<BackgroundSemanticReviewResultV1, BackgroundSemanticReviewProviderError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoBackgroundSemanticReviewProvider;

impl BackgroundSemanticReviewProvider for NoBackgroundSemanticReviewProvider {
    fn execute(
        &self,
        _request: &BackgroundSemanticReviewRequestV1,
    ) -> Result<BackgroundSemanticReviewResultV1, BackgroundSemanticReviewProviderError> {
        Err(BackgroundSemanticReviewProviderError::Unavailable(
            "semantic_provider_not_wired".into(),
        ))
    }
}

/// First-party, in-process, deterministic semantic-review provider.
///
/// It calls no model and opens no socket.  It runs Cortex's own deterministic
/// analyzer ([`rightkit_memory_core::review::analyze_events_for_curation`] and
/// [`rightkit_memory_core::review::extract_bounded_memory_candidate`]) over the
/// request's own event window and returns proposal-only candidates.  Nothing
/// here admits, writes, or advances durable truth: the governed proposal queue
/// in [`execute_background_semantic_review`] remains the only path onward.
///
/// It intentionally refuses [`BackgroundReviewJobKindV1::AdaptBehavioralReview`]:
/// a deterministic duplicate/assertion analyzer is not a behavioral learner and
/// must not pretend to be one.
#[derive(Default)]
pub struct DeterministicFirstPartySemanticReviewProvider {
    limits: DeterministicReviewLimitsV1,
    now_unix_ms: Option<u64>,
}

impl std::fmt::Debug for DeterministicFirstPartySemanticReviewProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeterministicFirstPartySemanticReviewProvider")
            .field("limits", &self.limits)
            .field("now_unix_ms", &self.now_unix_ms)
            .finish()
    }
}

impl DeterministicFirstPartySemanticReviewProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limits(mut self, limits: DeterministicReviewLimitsV1) -> Self {
        self.limits = limits;
        self
    }

    /// Pin the clock used for the deadline check and provenance timestamp.
    pub fn with_now_unix_ms(mut self, now_unix_ms: u64) -> Self {
        self.now_unix_ms = Some(now_unix_ms);
        self
    }

    /// Truthful analyzer identity.  This is not a model name.
    pub fn provider_label() -> String {
        format!("{DETERMINISTIC_REVIEW_ANALYZER_ID}@{DETERMINISTIC_REVIEW_ANALYZER_VERSION}")
    }

    fn now(&self) -> u64 {
        self.now_unix_ms.unwrap_or_else(unix_ms)
    }

    fn result(
        &self,
        request: &BackgroundSemanticReviewRequestV1,
        curation_proposals: Vec<serde_json::Value>,
        memory_candidates: Vec<serde_json::Value>,
        next_cursor: Option<BackgroundReviewCursorV1>,
        status: BackgroundSemanticReviewStatusV1,
    ) -> BackgroundSemanticReviewResultV1 {
        let observed_at_unix_ms = self.now();
        // The receipt binds this result to the exact request bytes it analyzed;
        // there is no upstream host receipt to point at because no external
        // producer was involved.
        let receipt_digest = digest_str(&canonical_json_of(request));
        let provenance_receipt = rightkit_context_protocol::HostObservationProvenanceV1::new(
            format!("{DETERMINISTIC_REVIEW_ANALYZER_ID}-{}", request.job_id),
            // The producer label alone loses job lineage; a caller correlating
            // this refusal against the scheduler attempt that produced it
            // needs the exact job id inside the provenance source, not just
            // the analyzer identity.
            format!("{}/{}", Self::provider_label(), request.job_id),
            observed_at_unix_ms,
            receipt_digest,
        );
        BackgroundSemanticReviewResultV1 {
            schema_version: BackgroundSemanticReviewResultV1::SCHEMA_VERSION,
            job_id: request.job_id.clone(),
            job_kind: request.job_kind,
            session_id: request.session_id.clone(),
            task_id: request.task_id.clone(),
            turn_id: request.turn_id.clone(),
            curation_proposals,
            memory_candidates,
            next_cursor,
            // No model ran, and usage is not measured: claiming either would be
            // a fabrication.
            model: None,
            provider: Some(Self::provider_label()),
            usage: None,
            provenance_receipt,
            status,
        }
    }

    fn refuse(
        &self,
        request: &BackgroundSemanticReviewRequestV1,
        reason: BackgroundReviewReasonV1,
    ) -> BackgroundSemanticReviewResultV1 {
        self.result(
            request,
            Vec::new(),
            Vec::new(),
            None,
            BackgroundSemanticReviewStatusV1::Blocked { reason },
        )
    }
}

impl BackgroundSemanticReviewProvider for DeterministicFirstPartySemanticReviewProvider {
    fn execute(
        &self,
        request: &BackgroundSemanticReviewRequestV1,
    ) -> Result<BackgroundSemanticReviewResultV1, BackgroundSemanticReviewProviderError> {
        request
            .validate()
            .map_err(|error| BackgroundSemanticReviewProviderError::Protocol(error.to_string()))?;
        if !request
            .restricted_capabilities
            .iter()
            .any(|capability| capability == BACKGROUND_SEMANTIC_CAPABILITY)
        {
            return Ok(self.refuse(request, BackgroundReviewReasonV1::InvalidJob));
        }
        if self.now() >= request.deadline_unix_ms {
            return Ok(self.refuse(request, BackgroundReviewReasonV1::TimeGate));
        }
        if request.per_turn_budget_remaining == 0 {
            return Ok(self.refuse(request, BackgroundReviewReasonV1::PerTurnBudgetExceeded));
        }
        if request.aggregate_budget_remaining == 0 {
            return Ok(self.refuse(request, BackgroundReviewReasonV1::AggregateBudgetExceeded));
        }
        let budget = request
            .per_turn_budget_remaining
            .min(request.aggregate_budget_remaining)
            .min(usize::MAX as u64) as usize;

        match request.job_kind {
            // Not a behavioral learner. Refusing is truthful; inventing Adapt
            // categories from lexical rules would not be.
            BackgroundReviewJobKindV1::AdaptBehavioralReview => {
                Ok(self.refuse(request, BackgroundReviewReasonV1::SemanticProviderNotWired))
            }
            // Maintenance jobs never reach a semantic provider; the resident
            // executes them read-only without model input.
            BackgroundReviewJobKindV1::CorpusHealthMaintenance => {
                Ok(self.refuse(request, BackgroundReviewReasonV1::SemanticProviderNotWired))
            }
            BackgroundReviewJobKindV1::CortexSemanticDream => {
                // Budget bounds the window analyzed. Truncation is safe because
                // the cursor only advances over the prefix actually analyzed.
                let mut spent = 0usize;
                let mut analyzed = Vec::new();
                for event in &request.events {
                    let cost = rightkit_memory_core::estimate_tokens(&event.payload.to_string());
                    if spent.saturating_add(cost) > budget {
                        break;
                    }
                    spent = spent.saturating_add(cost);
                    analyzed.push(event);
                }
                if analyzed.is_empty() {
                    return Ok(
                        self.refuse(request, BackgroundReviewReasonV1::PerTurnBudgetExceeded)
                    );
                }
                let events = analyzed
                    .iter()
                    .map(|event| analyzer_event(event))
                    .collect::<Vec<_>>();
                let findings =
                    rightkit_memory_core::review::analyze_events_for_curation(&events, self.limits);
                let mut proposals = Vec::new();
                for proposal in &findings.proposals {
                    let value = serde_json::to_value(proposal).map_err(|error| {
                        BackgroundSemanticReviewProviderError::Encode(error.to_string())
                    })?;
                    proposals.push(value);
                }
                let next_cursor = if proposals.is_empty() {
                    None
                } else {
                    analyzed.last().map(|event| BackgroundReviewCursorV1 {
                        session_id: request.session_id.clone(),
                        last_seq: event.seq,
                    })
                };
                Ok(self.result(
                    request,
                    proposals,
                    Vec::new(),
                    next_cursor,
                    BackgroundSemanticReviewStatusV1::Proposals,
                ))
            }
            BackgroundReviewJobKindV1::CortexMemoryCandidateExtraction => {
                let cursor = EventCursor {
                    session_id: request.cursor.session_id.clone(),
                    last_seq: request.cursor.last_seq,
                };
                let events = request.events.iter().map(core_event).collect::<Vec<_>>();
                let foreground_state =
                    core_foreground_state(&request.foreground_memory_state, &request.session_id);
                let limits = MemoryCandidateExtractionLimitsV1 {
                    max_events:
                        rightkit_context_protocol::background_review::BACKGROUND_SEMANTIC_REVIEW_MAX_EVENTS,
                    max_input_tokens: budget.max(1),
                    max_duration_ms: request.deadline_unix_ms.saturating_sub(self.now()).max(1),
                    max_model_requests: 1,
                };
                // CTX-024's gate, evaluated by Cortex's own function: extraction
                // proceeds only when authoritative foreground memory does not
                // already cover this cursor range.
                let decision = bound_memory_candidate_extraction_window_with_state(
                    &cursor,
                    &events,
                    &foreground_state,
                    limits,
                    true,
                );
                let window = match decision {
                    Ok(MemoryCandidateExtractionDecisionV1::WindowBound { window }) => window,
                    Ok(MemoryCandidateExtractionDecisionV1::Skipped { .. }) => {
                        // Covered by foreground memory, or no new events: a
                        // completed no-op, never a fabricated candidate.
                        return Ok(self.result(
                            request,
                            Vec::new(),
                            Vec::new(),
                            None,
                            BackgroundSemanticReviewStatusV1::Proposals,
                        ));
                    }
                    Ok(MemoryCandidateExtractionDecisionV1::Blocked { reason }) => {
                        let reason = match reason {
                            rightkit_memory_core::review::MemoryCandidateExtractionBlockerV1::ForegroundMemoryEmissionSignalUnavailable => {
                                BackgroundReviewReasonV1::ForegroundMemoryEmissionSignalUnavailable
                            }
                            rightkit_memory_core::review::MemoryCandidateExtractionBlockerV1::ModelInputUnavailable => {
                                BackgroundReviewReasonV1::ModelInputUnavailable
                            }
                            rightkit_memory_core::review::MemoryCandidateExtractionBlockerV1::CursorInputUnavailable => {
                                BackgroundReviewReasonV1::CursorInputUnavailable
                            }
                        };
                        return Ok(self.refuse(request, reason));
                    }
                    // The only errors here are input-budget overruns and cursor
                    // mismatches; both are refusals, never a partial candidate.
                    Err(_) => {
                        return Ok(
                            self.refuse(request, BackgroundReviewReasonV1::PerTurnBudgetExceeded)
                        );
                    }
                };
                let analyzer_events = request
                    .events
                    .iter()
                    .map(analyzer_event)
                    .collect::<Vec<_>>();
                let Some(candidate) =
                    rightkit_memory_core::review::extract_bounded_memory_candidate(
                        &window,
                        &analyzer_events,
                    )
                else {
                    return Ok(self.result(
                        request,
                        Vec::new(),
                        Vec::new(),
                        None,
                        BackgroundSemanticReviewStatusV1::Proposals,
                    ));
                };
                let value = serde_json::to_value(&candidate).map_err(|error| {
                    BackgroundSemanticReviewProviderError::Encode(error.to_string())
                })?;
                let next_cursor = request.events.last().map(|event| BackgroundReviewCursorV1 {
                    session_id: request.session_id.clone(),
                    last_seq: event.seq,
                });
                Ok(self.result(
                    request,
                    Vec::new(),
                    vec![value],
                    next_cursor,
                    BackgroundSemanticReviewStatusV1::Proposals,
                ))
            }
        }
    }
}

/// Arguments of `execute_background_semantic_review`.
pub struct ExecuteBackgroundSemanticReviewArgs<'a> {
    pub scheduler: &'a BackgroundReviewScheduler,
    pub job: &'a BackgroundReviewJobV1,
    pub input: &'a BackgroundSemanticReviewInputV1,
    pub provider: &'a dyn BackgroundSemanticReviewProvider,
    pub proposal_sink: Option<&'a dyn BackgroundReviewProposalAdmission>,
    pub cursor_store: &'a BackgroundReviewCursorStore,
    pub deadline_unix_ms: u64,
    pub observed_at_unix_ms: u64,
}

/// Run one scheduler-admitted semantic attempt. Provider output is parsed and
/// validated before admission; cursor advances only after sink success.
pub fn execute_background_semantic_review(
    args: ExecuteBackgroundSemanticReviewArgs<'_>,
) -> BackgroundReviewExecutionV1 {
    let ExecuteBackgroundSemanticReviewArgs {
        scheduler,
        job,
        input,
        provider,
        proposal_sink,
        cursor_store,
        deadline_unix_ms,
        observed_at_unix_ms,
    } = args;
    let blocked = |status: BackgroundReviewExecutionStatusV1,
                   reason: BackgroundReviewReasonV1|
     -> BackgroundReviewExecutionV1 {
        let _ = scheduler.finish_with_completion(
            &job.job_id,
            BackgroundReviewCompletion::FailedWithReason(reason),
            observed_at_unix_ms,
        );
        BackgroundReviewExecutionV1 {
            schema_version: BackgroundReviewExecutionV1::SCHEMA_VERSION,
            job_id: job.job_id.clone(),
            kind: job.kind,
            status,
            proposals: Vec::new(),
            reason: Some(reason),
        }
    };
    if !scheduler.is_active_job(&job.job_id) {
        return BackgroundReviewExecutionV1 {
            schema_version: BackgroundReviewExecutionV1::SCHEMA_VERSION,
            job_id: job.job_id.clone(),
            kind: job.kind,
            status: BackgroundReviewExecutionStatusV1::Blocked,
            proposals: Vec::new(),
            reason: Some(BackgroundReviewReasonV1::InvalidJob),
        };
    }
    let Some((per_turn_budget_remaining, aggregate_budget_remaining)) =
        scheduler.budget_remaining(&job.turn_id)
    else {
        return blocked(
            BackgroundReviewExecutionStatusV1::Blocked,
            BackgroundReviewReasonV1::ModelInputUnavailable,
        );
    };
    let request = match build_background_semantic_review_request(
        job,
        input,
        per_turn_budget_remaining,
        aggregate_budget_remaining,
        deadline_unix_ms,
    ) {
        Ok(request) => request,
        Err(_) => {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::CursorInputUnavailable,
            );
        }
    };

    let extraction_window = if job.kind
        == BackgroundReviewJobKindV1::CortexMemoryCandidateExtraction
    {
        let max_input_tokens = per_turn_budget_remaining
            .min(aggregate_budget_remaining)
            .min(usize::MAX as u64) as usize;
        let limits = MemoryCandidateExtractionLimitsV1 {
            max_events:
                rightkit_context_protocol::background_review::BACKGROUND_SEMANTIC_REVIEW_MAX_EVENTS,
            max_input_tokens: max_input_tokens.max(1),
            max_duration_ms: deadline_unix_ms.saturating_sub(observed_at_unix_ms).max(1),
            max_model_requests: 1,
        };
        match bound_memory_candidate_extraction_window_with_state(
            &input.cursor,
            &input.events,
            &input.foreground_memory_state,
            limits,
            true,
        ) {
            Ok(MemoryCandidateExtractionDecisionV1::WindowBound { window }) => Some(window),
            Ok(MemoryCandidateExtractionDecisionV1::Skipped { .. }) => {
                let _ = scheduler.finish_with_completion(
                    &job.job_id,
                    BackgroundReviewCompletion::Completed,
                    observed_at_unix_ms,
                );
                return BackgroundReviewExecutionV1 {
                    schema_version: BackgroundReviewExecutionV1::SCHEMA_VERSION,
                    job_id: job.job_id.clone(),
                    kind: job.kind,
                    status: BackgroundReviewExecutionStatusV1::Proposals,
                    proposals: Vec::new(),
                    reason: None,
                };
            }
            Ok(MemoryCandidateExtractionDecisionV1::Blocked { reason }) => {
                let reason = match reason {
                    rightkit_memory_core::review::MemoryCandidateExtractionBlockerV1::ModelInputUnavailable => {
                        BackgroundReviewReasonV1::ModelInputUnavailable
                    }
                    rightkit_memory_core::review::MemoryCandidateExtractionBlockerV1::CursorInputUnavailable => {
                        BackgroundReviewReasonV1::CursorInputUnavailable
                    }
                    rightkit_memory_core::review::MemoryCandidateExtractionBlockerV1::ForegroundMemoryEmissionSignalUnavailable => {
                        BackgroundReviewReasonV1::ForegroundMemoryEmissionSignalUnavailable
                    }
                };
                return blocked(BackgroundReviewExecutionStatusV1::Blocked, reason);
            }
            Err(_) => {
                return blocked(
                    BackgroundReviewExecutionStatusV1::Failed,
                    BackgroundReviewReasonV1::InvalidProposal,
                );
            }
        }
    } else {
        None
    };

    // A mechanical quiet period or exhausted selection budget is a completed
    // no-op, not permission to ask a semantic provider to invent input.
    if job.kind == BackgroundReviewJobKindV1::AdaptBehavioralReview
        && request
            .review_input_selection
            .as_ref()
            .is_some_and(|selection| selection.selected.is_empty())
    {
        let _ = scheduler.finish_with_completion(
            &job.job_id,
            BackgroundReviewCompletion::Completed,
            observed_at_unix_ms,
        );
        return BackgroundReviewExecutionV1 {
            schema_version: BackgroundReviewExecutionV1::SCHEMA_VERSION,
            job_id: job.job_id.clone(),
            kind: job.kind,
            status: BackgroundReviewExecutionStatusV1::Proposals,
            proposals: Vec::new(),
            reason: None,
        };
    }

    let result = match provider.execute(&request) {
        Ok(result) => result,
        Err(error) => {
            let reason = match error {
                BackgroundSemanticReviewProviderError::Configuration(_)
                | BackgroundSemanticReviewProviderError::Unavailable(_) => {
                    BackgroundReviewReasonV1::SemanticProviderNotWired
                }
                BackgroundSemanticReviewProviderError::Timeout
                | BackgroundSemanticReviewProviderError::Authentication
                | BackgroundSemanticReviewProviderError::Protocol(_)
                | BackgroundSemanticReviewProviderError::InvalidResult(_)
                | BackgroundSemanticReviewProviderError::Encode(_)
                | BackgroundSemanticReviewProviderError::Io(_) => BackgroundReviewReasonV1::Failed,
            };
            return blocked(BackgroundReviewExecutionStatusV1::Failed, reason);
        }
    };
    if result.validate_against(&request).is_err() {
        return blocked(
            BackgroundReviewExecutionStatusV1::Failed,
            BackgroundReviewReasonV1::InvalidProposal,
        );
    }
    match result.status {
        BackgroundSemanticReviewStatusV1::Blocked { reason } => {
            let reason = execution_reason(reason);
            return blocked(BackgroundReviewExecutionStatusV1::Blocked, reason);
        }
        BackgroundSemanticReviewStatusV1::Failed { reason } => {
            let reason = execution_reason(reason);
            return blocked(BackgroundReviewExecutionStatusV1::Failed, reason);
        }
        BackgroundSemanticReviewStatusV1::Proposals => {}
    }
    let mut refs = Vec::new();
    if job.kind == BackgroundReviewJobKindV1::CortexMemoryCandidateExtraction {
        if !result.curation_proposals.is_empty() {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::InvalidProposal,
            );
        }
        let candidates = result
            .memory_candidates
            .iter()
            .map(|value| serde_json::from_value::<MemoryCandidateV1>(value.clone()))
            .collect::<Result<Vec<_>, _>>();
        let Ok(candidates) = candidates else {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::InvalidProposal,
            );
        };
        let Some(window) = extraction_window.as_ref() else {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::InvalidProposal,
            );
        };
        if validate_memory_candidates_for_window(window, &candidates).is_err() {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::InvalidProposal,
            );
        }
        if !candidates.is_empty() {
            let Some(sink) = proposal_sink else {
                return blocked(
                    BackgroundReviewExecutionStatusV1::Failed,
                    BackgroundReviewReasonV1::ProposalSinkUnavailable,
                );
            };
            if let Err(reason) = sink.submit_memory_candidates(job, &candidates) {
                return blocked(BackgroundReviewExecutionStatusV1::Failed, reason);
            }
            refs.extend(
                candidates
                    .iter()
                    .map(|candidate| proposal_ref(&candidate.candidate_id, candidate)),
            );
        }
    } else if job.kind == BackgroundReviewJobKindV1::AdaptBehavioralReview {
        // ADP-035: Adapt learner proposals are their own kind — they are not
        // semantic-curation records and must not be relabeled as such.
        if !result.memory_candidates.is_empty() {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::InvalidProposal,
            );
        }
        let proposals = result
            .curation_proposals
            .iter()
            .map(|value| {
                serde_json::from_value::<rightkit_adapt::learner::AdaptLearnerProposalV1>(
                    value.clone(),
                )
            })
            .collect::<Result<Vec<_>, _>>();
        let Ok(proposals) = proposals else {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::InvalidProposal,
            );
        };
        if proposals
            .iter()
            .any(|proposal| proposal.validate().is_err())
        {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::InvalidProposal,
            );
        }
        if !proposals.is_empty() {
            let Some(sink) = proposal_sink else {
                return blocked(
                    BackgroundReviewExecutionStatusV1::Failed,
                    BackgroundReviewReasonV1::ProposalSinkUnavailable,
                );
            };
            if let Err(reason) = sink.submit_adapt_proposals(job, &proposals) {
                return blocked(BackgroundReviewExecutionStatusV1::Failed, reason);
            }
            refs.extend(
                proposals
                    .iter()
                    .map(|proposal| proposal_ref(&proposal.proposal_id, proposal)),
            );
        }
    } else {
        if !result.memory_candidates.is_empty() {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::InvalidProposal,
            );
        }
        let proposals = result
            .curation_proposals
            .iter()
            .map(|value| serde_json::from_value::<SemanticCurationProposalV1>(value.clone()))
            .collect::<Result<Vec<_>, _>>();
        let Ok(proposals) = proposals else {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::InvalidProposal,
            );
        };
        if validate_semantic_curation_proposals(&proposals).is_err() {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::InvalidProposal,
            );
        }
        if !proposals.is_empty() {
            let Some(sink) = proposal_sink else {
                return blocked(
                    BackgroundReviewExecutionStatusV1::Failed,
                    BackgroundReviewReasonV1::ProposalSinkUnavailable,
                );
            };
            if let Err(reason) = sink.submit_curation(job, &proposals) {
                return blocked(BackgroundReviewExecutionStatusV1::Failed, reason);
            }
            refs.extend(
                proposals
                    .iter()
                    .map(|proposal| proposal_ref(&proposal.proposal_id, proposal)),
            );
        }
    }
    if refs.len() > 64 {
        return blocked(
            BackgroundReviewExecutionStatusV1::Failed,
            BackgroundReviewReasonV1::InvalidProposal,
        );
    }
    if let Some(next_cursor) = result.next_cursor.as_ref() {
        // Selection may leave a higher-scoring event after an eligible gap.
        // Never let a provider cursor jump over that skipped event: only the
        // selected contiguous prefix is consumable in this run.
        let next_cursor = safe_selected_cursor(&request, next_cursor);
        if refs.is_empty() || cursor_store.advance(&next_cursor).is_err() {
            return blocked(
                BackgroundReviewExecutionStatusV1::Failed,
                BackgroundReviewReasonV1::CursorInputUnavailable,
            );
        }
    }
    let _ = scheduler.finish_with_completion(
        &job.job_id,
        BackgroundReviewCompletion::Completed,
        observed_at_unix_ms,
    );
    BackgroundReviewExecutionV1 {
        schema_version: BackgroundReviewExecutionV1::SCHEMA_VERSION,
        job_id: job.job_id.clone(),
        kind: job.kind,
        status: BackgroundReviewExecutionStatusV1::Proposals,
        proposals: refs,
        reason: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigState {
    Ready,
    Unavailable,
    Invalid,
}

#[derive(Debug)]
struct ActiveJob {
    job: BackgroundReviewJobV1,
    attempt: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct JobIdentity {
    kind: BackgroundReviewJobKindV1,
    turn_id: String,
    input_tokens: u64,
}

impl JobIdentity {
    fn from_job(job: &BackgroundReviewJobV1) -> Self {
        Self {
            kind: job.kind,
            turn_id: job.turn_id.clone(),
            input_tokens: job.input_tokens,
        }
    }
}

#[derive(Debug, Default)]
struct SchedulerState {
    hub_active: bool,
    foreground_active: bool,
    last_started_at_unix_ms: Option<u64>,
    activity_units: u64,
    active: HashMap<BackgroundReviewJobKindV1, ActiveJob>,
    attempts: HashMap<String, u8>,
    job_identities: HashMap<String, JobIdentity>,
    completed_jobs: HashSet<String>,
    turn_input_tokens: HashMap<String, u64>,
    aggregate_input_tokens: u64,
    observations: VecDeque<BackgroundReviewObservationV1>,
    /// Identity `(reason, job_id, kind)` of the most recently emitted deferral.
    /// The resident re-evaluates persistent host states every 250 ms (hub
    /// inactive, foreground preemption, missing or stale input snapshot,
    /// exhausted budgets); recording every identical evaluation would rotate
    /// the bounded sidecar into uselessness and drown real transitions.
    /// Deferrals therefore emit on state change only; any non-deferred
    /// observation clears the marker so a later identical deferral records
    /// again.
    last_deferral: Option<(
        BackgroundReviewReasonV1,
        Option<String>,
        Option<BackgroundReviewJobKindV1>,
    )>,
}

/// Thread-safe scheduler state owned by the resident.
pub struct BackgroundReviewScheduler {
    config: Option<BackgroundReviewConfigV1>,
    config_state: ConfigState,
    state: Mutex<SchedulerState>,
}

impl std::fmt::Debug for BackgroundReviewScheduler {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BackgroundReviewScheduler")
            .field("config", &self.config)
            .field("config_state", &self.config_state)
            .finish_non_exhaustive()
    }
}

/// Arguments of `observe_locked_with_turn_tokens`.
pub struct ObserveLockedWithTurnTokensArgs<'a> {
    pub state: &'a mut SchedulerState,
    pub job_id: Option<String>,
    pub kind: Option<BackgroundReviewJobKindV1>,
    pub status: BackgroundReviewStatusV1,
    pub reason: BackgroundReviewReasonV1,
    pub observed_at_unix_ms: u64,
    pub attempt: u8,
    pub input_tokens: u64,
    pub turn_input_tokens: u64,
}

/// Arguments of `observe_locked`.
pub struct ObserveLockedArgs<'a> {
    pub state: &'a mut SchedulerState,
    pub job_id: Option<String>,
    pub kind: Option<BackgroundReviewJobKindV1>,
    pub status: BackgroundReviewStatusV1,
    pub reason: BackgroundReviewReasonV1,
    pub observed_at_unix_ms: u64,
    pub attempt: u8,
    pub input_tokens: u64,
    pub turn_id: Option<&'a str>,
}

/// Arguments of `record_observation`.
pub struct RecordObservationArgs {
    pub job_id: Option<String>,
    pub kind: Option<BackgroundReviewJobKindV1>,
    pub status: BackgroundReviewStatusV1,
    pub reason: BackgroundReviewReasonV1,
    pub observed_at_unix_ms: u64,
    pub attempt: u8,
    pub input_tokens: u64,
}

impl BackgroundReviewScheduler {
    fn record_observation(&self, args: RecordObservationArgs) {
        let RecordObservationArgs {
            job_id,
            kind,
            status,
            reason,
            observed_at_unix_ms,
            attempt,
            input_tokens,
        } = args;
        let mut state = self.state.lock().expect("background review state poisoned");
        self.observe_locked(crate::background_review::ObserveLockedArgs {
            state: &mut state,
            job_id,
            kind,
            status,
            reason,
            observed_at_unix_ms,
            attempt,
            input_tokens,
            turn_id: None,
        });
    }

    fn observe_locked(&self, args: ObserveLockedArgs<'_>) {
        let ObserveLockedArgs {
            state,
            job_id,
            kind,
            status,
            reason,
            observed_at_unix_ms,
            attempt,
            input_tokens,
            turn_id,
        } = args;
        let turn_input_tokens = turn_id
            .and_then(|id| state.turn_input_tokens.get(id))
            .copied()
            .unwrap_or_default();
        self.observe_locked_with_turn_tokens(
            crate::background_review::ObserveLockedWithTurnTokensArgs {
                state,
                job_id,
                kind,
                status,
                reason,
                observed_at_unix_ms,
                attempt,
                input_tokens,
                turn_input_tokens,
            },
        );
    }

    fn observe_locked_with_turn_tokens(&self, args: ObserveLockedWithTurnTokensArgs<'_>) {
        let ObserveLockedWithTurnTokensArgs {
            state,
            job_id,
            kind,
            status,
            reason,
            observed_at_unix_ms,
            attempt,
            input_tokens,
            turn_input_tokens,
        } = args;
        if status == BackgroundReviewStatusV1::Deferred {
            let key = (reason, job_id.clone(), kind);
            if state.last_deferral.as_ref() == Some(&key) {
                return;
            }
            state.last_deferral = Some(key);
        } else {
            state.last_deferral = None;
        }
        state.observations.push_back(BackgroundReviewObservationV1 {
            schema_version: BackgroundReviewObservationV1::SCHEMA_VERSION,
            job_id,
            kind,
            status,
            reason,
            observed_at_unix_ms,
            attempt,
            input_tokens,
            turn_input_tokens,
            aggregate_input_tokens: state.aggregate_input_tokens,
            activity_units: state.activity_units,
            hub_active: state.hub_active,
            foreground_active: state.foreground_active,
        });
    }
}

pub use runner::BackgroundReviewRunner;

/// The resident's background-review scheduler: one thread that runs the review,
/// corpus-health and daily Cortex dream jobs for as long as the resident serves.
/// It is a plain interval loop; background authority comes from the lifecycle
/// control, which `serve` opens at startup and closes on drain.
mod runner;
