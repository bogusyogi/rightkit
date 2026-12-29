#![allow(
    clippy::int_plus_one,
    clippy::empty_line_after_doc_comments,
    clippy::too_many_arguments,
    clippy::unnecessary_map_or,
    clippy::derivable_impls,
    clippy::doc_lazy_continuation,
    clippy::single_match,
    clippy::redundant_closure
)]

//! What keeps an agent turn on track: overflow recovery, review and completion gates,
//! verification, tool policy and admission.
//! `rightkit-agent-engine-core` re-exports every module under its old path.

pub(crate) use rightkit_agent_compaction::{host_options, llm, transcript};

pub mod adapt_consumer;
pub mod agents;
pub mod approval_effects;
pub mod assurance_broker;
pub mod cache;
pub mod completion_gate;
pub mod credential_request;
pub mod failure;
pub mod file_collision;
pub mod goal_continuation;
pub mod goal_state;
pub mod guardian;
pub mod kinds;
pub mod lineage_budget;
pub mod loop_detector_config;
pub mod mop;
pub mod mutation_diagnostics;
pub mod overflow_recovery;
pub mod post_edit;
pub mod post_edit_diagnostics;
pub mod post_turn_gate;
pub mod read_cache;
pub mod repeat_detector;
pub mod run_changes;
pub mod run_origin;
pub mod runtime_middleware_plumbing;
pub mod self_review;
pub mod sentinel_client;
pub mod skill_plumbing;
pub mod stall_guardrail;
pub mod stall_strategy;
pub mod tool_await;
pub mod tool_dispatch_plumbing;
pub mod tool_loop_idempotency;
pub mod tool_policy;
pub mod transcript_plumbing;
pub mod verify_fanout;

pub use cache::{
    system_prompt_only_cache_key, CacheStatus, CacheTracker, ConductorStableKey, StableCacheKey,
    CONDUCTOR_CACHE_KEY_PREFIX,
};
pub use failure::{classify_failure, is_retryable_stream_failure, stream_retry_delay, FailureKind};
pub use goal_state::{
    ContinueDecision, GoalGapFingerprint, GoalGapFingerprintClass, GoalGapObservation,
    GoalGapTracker, GoalState, UnresolvedGoalGap,
};
pub use guardian::{GuardianRequest, GuardianReviewer, GuardianVerdict};
pub use kinds::{parse_artifact_kind, ArtifactKind};
pub use lineage_budget::{usd_to_microusd, LineageBudget, LineageReservation};
pub use mutation_diagnostics::{
    MutationDiagnostics, MutationDiagnosticsFailure, MutationDiagnosticsFailureKind,
};
pub use read_cache::ReadCache;
pub use run_changes::{InMemoryRunChangesSink, RunChangesSink};
pub use run_origin::{
    decide_after_origin, is_noop_probe, stable_call_fingerprint, InMemoryOriginSink,
    NoopOriginSink, OriginWriteResult, PreEffectDecision, RunOriginSink, ORIGIN_WRITE_BUDGET,
};
pub use self_review::{
    global_self_review_fork, set_global_self_review_fork, RestrictedSelfReviewFork,
    SelfReviewInput, SelfReviewProposalDraft, SelfReviewProposalKind,
    DEFAULT_SELF_REVIEW_TURN_INTERVAL,
};

#[cfg(test)]
mod tests {
    #[test]
    fn an_artifact_kind_outside_the_list_is_refused() {
        assert!(crate::parse_artifact_kind("no-such-kind").is_none());
    }
}
