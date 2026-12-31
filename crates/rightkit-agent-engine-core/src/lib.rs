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

//! `host_engine` — the agent loop.
//!
//! `SessionEngine` drives a single agent session: it receives user messages, calls the LLM,
//! dispatches tool calls through the permission gate, records the transcript, handles
//! compaction, and emits events through the conduit. The LLM is abstracted behind the
//! [`LlmClient`] trait so the loop is testable without a network.

pub use default_compaction::CompactionModelRouteResolver;
pub use rightkit_agent_compaction::compaction_archive;
pub use rightkit_agent_compaction::compaction_coordinator;
pub use rightkit_agent_compaction::compaction_policy;
pub use rightkit_agent_compaction::compaction_tuning;
pub use rightkit_agent_compaction::compactor;
pub use rightkit_agent_compaction::context_fold;
pub(crate) use rightkit_agent_compaction::default_compaction;
pub use rightkit_agent_turn_recovery::adapt_consumer;
pub use rightkit_agent_turn_recovery::agents;
pub(crate) use rightkit_agent_turn_recovery::approval_effects;
pub use rightkit_agent_turn_recovery::assurance_broker;
pub use rightkit_agent_turn_recovery::cache;
pub use rightkit_agent_turn_recovery::completion_gate;
pub use rightkit_agent_turn_recovery::conduit;
pub use rightkit_agent_turn_recovery::credential_request;
pub mod engine;
pub use rightkit_agent_compaction::host_options;
pub use rightkit_agent_compaction::image_eviction;
pub use rightkit_agent_compaction::llm;
pub use rightkit_agent_compaction::pinned_context;
pub use rightkit_agent_compaction::prompt_cache_break;
pub use rightkit_agent_compaction::provider_turn_boundary;
pub use rightkit_agent_compaction::secret_redaction;
pub use rightkit_agent_compaction::session_state_summary;
pub use rightkit_agent_turn_recovery::failure;
pub use rightkit_agent_turn_recovery::file_collision;
pub(crate) use rightkit_agent_turn_recovery::goal_continuation;
pub use rightkit_agent_turn_recovery::goal_state;
pub use rightkit_agent_turn_recovery::guardian;
pub use rightkit_agent_turn_recovery::kinds;
pub use rightkit_agent_turn_recovery::lineage_budget;
pub use rightkit_agent_turn_recovery::mop;
pub use rightkit_agent_turn_recovery::mutation_diagnostics;
pub use rightkit_agent_turn_recovery::overflow_recovery;
pub use rightkit_agent_turn_recovery::post_edit;
pub(crate) use rightkit_agent_turn_recovery::post_edit_diagnostics;
pub(crate) use rightkit_agent_turn_recovery::post_turn_gate;
pub use rightkit_agent_turn_recovery::read_cache;
pub use rightkit_agent_turn_recovery::run_changes;
pub use rightkit_agent_turn_recovery::run_origin;
pub(crate) use rightkit_agent_turn_recovery::runtime_middleware_plumbing;
pub use rightkit_agent_turn_recovery::self_review;
pub use rightkit_agent_turn_recovery::sentinel_client;
pub(crate) use rightkit_agent_turn_recovery::skill_plumbing;
pub(crate) use rightkit_agent_turn_recovery::stall_strategy;
pub use rightkit_agent_turn_recovery::tool_await;
pub(crate) use rightkit_agent_turn_recovery::tool_dispatch_plumbing;
pub mod harness_options;
pub(crate) use rightkit_agent_compaction::message_meter;
pub(crate) use rightkit_agent_compaction::priced_compaction;
pub(crate) use rightkit_agent_turn_recovery::loop_tree;
pub(crate) use rightkit_agent_turn_recovery::own_files;
#[cfg(feature = "qualification")]
pub mod qualification_trace {
    pub use crate::tool_dispatch_plumbing::{EffectAdmissionStage, EffectAdmissionTrace};
    pub fn snapshot() -> &'static EffectAdmissionTrace {
        crate::tool_dispatch_plumbing::production_admission_trace()
    }
}
/// Read access to the admission stages the dispatch seam recorded for a tool call, in recorded
/// order. Always compiled; the fault-injection view of the same trace is `qualification_trace`.
pub mod admission_trace {
    /// The labels of the admission stages recorded for `call_id`, in recorded order.
    pub fn stages(call_id: &str) -> Vec<&'static str> {
        crate::tool_dispatch_plumbing::admission_stage_labels(call_id)
    }
    /// Whether the call reached the `execute` stage.
    pub fn reached_execute(call_id: &str) -> bool {
        stages(call_id).contains(&"execute")
    }
    /// Whether the stages recorded for `call_id` appear in canonical order (skips allowed).
    pub fn canonically_ordered(call_id: &str) -> bool {
        crate::tool_dispatch_plumbing::production_admission_trace().is_canonically_ordered(call_id)
    }
}
pub mod tool_output_stream;
pub use rightkit_agent_compaction::tool_result_store;
pub use rightkit_agent_compaction::transcript;
pub use rightkit_agent_compaction::usage;
pub mod chat_warm;
pub(crate) use rightkit_agent_compaction::warm_cache;
pub(crate) use rightkit_agent_turn_recovery::tool_policy;
pub(crate) use rightkit_agent_turn_recovery::transcript_plumbing;
pub use rightkit_agent_turn_recovery::verify_fanout;

/// How the goal reminder the engine appends to each request starts. A reader looking for the
/// person's own latest message (the context envelope's task text) skips a turn that starts so.
pub const GOAL_REMINDER_PREFIX: &str = "Persistent goal (track until complete): ";

/// The kind of the observation a turn records when it has spent its round budget (`--max-turns`,
/// a role's turn limit) and ended on a summary. The turn still ends `completed`, so this
/// observation, published right after the summary, is how a caller tells a turn that was cut off
/// from one that finished its work.
pub const TURN_LIMIT_OBSERVATION_KIND: &str = "turn_limit_reached";

pub use cache::{
    system_prompt_only_cache_key, CacheStatus, CacheTracker, ConductorStableKey, StableCacheKey,
    CONDUCTOR_CACHE_KEY_PREFIX,
};
pub use compaction_archive::{
    CompactionArchiveInput, CompactionArchiveReceipt, CompactionArchiveSink,
    CompactionDecisionProvider, CompactionFederationDecisionV1,
};
pub use compaction_policy::{
    ensure_context_fits, CompactionAction, CompactionModelPolicy, DEFAULT_CRITICAL_LEAD_PERCENT,
    IMAGE_TOKEN_COST,
};
pub use compaction_tuning::ObservationMasker;
pub use compactor::{
    CompactError, CompactionCommandKindV1, CompactionCommandV1, CompactionFailureClassV1,
    CompactionResult, CompactionSnapshotV1, CompactionUsage, Compactor, FallibleSummarizer,
    LlmSummarizer, MemoryBlockProvider, SessionRef, StatisticalSummarizer, Summarizer,
};
pub use conduit::{Conduit, ConduitReceive, ConduitReplay, ConduitSubscription};
pub use context_fold::{
    fold_subtrajectory, read_folded_trajectory, session_archive_dir, ContextFoldError, FoldStore,
    FoldedTrajectory,
};
pub use engine::{
    replayed_interjection, retire_session_compaction_state, set_one_shot_process,
    take_abandoned_background_commands, CompactionOutcome, EngineError, SessionEngine,
};
pub use failure::{classify_failure, is_retryable_stream_failure, stream_retry_delay, FailureKind};
pub use goal_state::{
    ContinueDecision, GoalGapFingerprint, GoalGapFingerprintClass, GoalGapObservation,
    GoalGapTracker, GoalState, UnresolvedGoalGap,
};
pub use guardian::{GuardianRequest, GuardianReviewer, GuardianVerdict};
pub use image_eviction::{
    prepare_image_history, prepare_image_history_with_accounting, ImageAccountingBasis,
    ImageBudgetEvidence, ImageBudgetPolicy, ImageProviderProfile, ImageRequestAccounting,
    PreparedImageHistory, IMAGE_HISTORY_RECLAIM_TARGET_BYTES, IMAGE_HISTORY_TRIGGER_BYTES,
};
pub use kinds::{parse_artifact_kind, ArtifactKind};
pub use lineage_budget::{usd_to_microusd, LineageBudget, LineageReservation};
pub use llm::{CacheRetention, LlmClient, LlmRequestMetadata, LlmResponse, ScriptedLlm};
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
pub use tool_result_store::{read_tool_result, ToolResultStore};
pub use transcript::Transcript;
pub use usage::{ModelPrices, UsageAccount};
