//! Resident-owned scheduling mechanics for bounded background review.
//!
//! This module owns eligibility, budgets, cancellation, content-free H5
//! observations, and the fail-closed semantic learner boundary. Learners may
//! return opaque proposal references only; Cortex writes remain outside it.

pub use crate::review_guard::*;
use rightkit_context_protocol::BackgroundReviewJobV1;
use rightkit_context_protocol::BackgroundReviewReasonV1;
use rightkit_memory_core::review::MemoryCandidateV1;
use rightkit_memory_core::review::SemanticCurationProposalV1;

/// Proposal-only boundary. Implementations may forward validated values to a
/// governed Cortex admission/review path, but cannot receive a durable store
/// through this interface.
pub trait BackgroundReviewProposalAdmission: Send + Sync {
    fn admit_curation(
        &self,
        _job: &BackgroundReviewJobV1,
        _proposals: &[SemanticCurationProposalV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        Err(BackgroundReviewReasonV1::ProposalSinkUnavailable)
    }

    fn admit_memory_candidates(
        &self,
        _job: &BackgroundReviewJobV1,
        _candidates: &[MemoryCandidateV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        Err(BackgroundReviewReasonV1::ProposalSinkUnavailable)
    }

    fn submit_curation(
        &self,
        job: &BackgroundReviewJobV1,
        proposals: &[SemanticCurationProposalV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        self.admit_curation(job, proposals)
    }

    fn submit_memory_candidates(
        &self,
        job: &BackgroundReviewJobV1,
        candidates: &[MemoryCandidateV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        self.admit_memory_candidates(job, candidates)
    }

    /// ADP-035: Adapt learner proposals are a distinct kind — not
    /// semantic-curation records and must not be relabeled as such.
    fn admit_adapt_proposals(
        &self,
        _job: &BackgroundReviewJobV1,
        _proposals: &[rightkit_adapt::learner::AdaptLearnerProposalV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        Err(BackgroundReviewReasonV1::ProposalSinkUnavailable)
    }

    fn submit_adapt_proposals(
        &self,
        job: &BackgroundReviewJobV1,
        proposals: &[rightkit_adapt::learner::AdaptLearnerProposalV1],
    ) -> Result<(), BackgroundReviewReasonV1> {
        self.admit_adapt_proposals(job, proposals)
    }
}

pub use BackgroundReviewProposalAdmission as BackgroundSemanticProposalSink;

pub const DEFAULT_PROPOSALS_RELATIVE_PATH: &str = ".membrane/background-review-proposals.jsonl";
