//! Thin RightKit/Membrane handoff contracts.
//!
//! Contracts stay separate from live adapters. Membrane remains owner of
//! context planning, ranking, admission, reduction, and semantic meaning.

mod binding_decision;
mod context_receipt;
mod review;
mod unavailable;

// `BindingDecisionV1`, `DelegatedBindingV1` and `TrustCheckV1` are re-exported with their first
// caller (R20 #2101, R26 #2104); until then nothing outside `binding_decision` names them.
pub use binding_decision::MembraneOutcomeV1;
pub use context_receipt::{profile_requested_budget, ContextDropMarkerV1, ContextReceiptV1};

pub use review::{
    BackgroundMeasuredUsageV1, BackgroundSemanticReviewBlockReasonV1,
    BackgroundSemanticReviewFailureReasonV1, BackgroundSemanticReviewProvenanceV1,
    BackgroundSemanticReviewRequestV1, BackgroundSemanticReviewResultV1,
    BackgroundSemanticReviewStatusV1, ForegroundMemoryCursorV1, ForegroundMemoryStateV1,
    LiveProviderAuthorityV1, MemoryCandidateV1, SemanticCurationProposalV1,
};
pub use unavailable::{BindingSurfaceV1, UnavailableReasonV1, UnavailableStateV1};
