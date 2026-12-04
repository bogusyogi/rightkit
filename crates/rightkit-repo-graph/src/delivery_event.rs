//! Typed delivery events with stable ids, and the rule an idempotent consumer follows.

use serde::{Deserialize, Serialize};

use crate::change_baseline::Confidence;
use crate::diagnostic_problem::{Attribution, Problem};
use crate::sensor_key::digest_parts;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    SourceChanged,
    GraphUpdated,
    DiagnosticAdded,
    DiagnosticResolved,
    DiagnosticSuppressed,
    AnalysisPending,
    AnalysisCompleted,
    ContractChanged,
    TestAffected,
    VerificationFailed,
}

impl EventKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SourceChanged => "source_changed",
            Self::GraphUpdated => "graph_updated",
            Self::DiagnosticAdded => "diagnostic_added",
            Self::DiagnosticResolved => "diagnostic_resolved",
            Self::DiagnosticSuppressed => "diagnostic_suppressed",
            Self::AnalysisPending => "analysis_pending",
            Self::AnalysisCompleted => "analysis_completed",
            Self::ContractChanged => "contract_changed",
            Self::TestAffected => "test_affected",
            Self::VerificationFailed => "verification_failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryEvent {
    pub id: String,
    pub kind: EventKind,
    pub repository: String,
    pub generation: u64,
    pub origin_session: Option<String>,
    pub origin_agent: Option<String>,
    pub files: Vec<String>,
    pub symbols: Vec<String>,
    pub problem: Option<Problem>,
    pub attribution: Option<Attribution>,
    pub confidence: Option<Confidence>,
    pub detail: String,
    pub at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventDraft {
    pub kind: EventKind,
    pub repository: String,
    pub generation: u64,
    pub origin_session: Option<String>,
    pub origin_agent: Option<String>,
    pub files: Vec<String>,
    pub symbols: Vec<String>,
    pub problem: Option<Problem>,
    pub detail: String,
    pub at_ms: u64,
}

impl DeliveryEvent {
    /// Builds an event. The id is a digest of what the event says, never of when it was sent, so the
    /// same event published twice after a restart carries the same id.
    pub fn from_draft(draft: EventDraft) -> Self {
        let fingerprint = draft
            .problem
            .as_ref()
            .map(Problem::fingerprint)
            .unwrap_or_default();
        let generation_text = draft.generation.to_string();
        let id = digest_parts(&[
            "event",
            draft.kind.as_str(),
            &draft.repository,
            &generation_text,
            draft.origin_session.as_deref().unwrap_or_default(),
            &fingerprint,
            &draft.files.join(
                "
",
            ),
            &draft.detail,
        ]);
        Self {
            id,
            kind: draft.kind,
            repository: draft.repository,
            generation: draft.generation,
            origin_session: draft.origin_session,
            origin_agent: draft.origin_agent,
            files: draft.files,
            symbols: draft.symbols,
            problem: draft.problem,
            attribution: None,
            confidence: None,
            detail: draft.detail,
            at_ms: draft.at_ms,
        }
    }

    pub fn with_attribution(mut self, attribution: Attribution, confidence: Confidence) -> Self {
        self.attribution = Some(attribution);
        self.confidence = Some(confidence);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub seq: u64,
    pub event: DeliveryEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowDecision {
    Show,
    Drop,
}

/// The idempotent consumer. An id already shown in the current context epoch is dropped. After a
/// compaction or a clear the epoch advances and the same id may be shown again. The consumer shows
/// a line first and records its id second: a crash between the two can show a line twice and can
/// never lose one.
pub fn decide(shown_in_epoch: Option<u64>, current_epoch: u64) -> ShowDecision {
    match shown_in_epoch {
        Some(epoch) if epoch == current_epoch => ShowDecision::Drop,
        _ => ShowDecision::Show,
    }
}
