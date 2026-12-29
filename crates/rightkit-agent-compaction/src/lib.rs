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

//! Transcript compaction for the agent engine: summaries, archives, image eviction, and the
//! transcript, model-client and usage types they are built on.
//! `rightkit-agent-engine-core` re-exports every module under its old path.

pub mod compaction_archive;
pub mod compaction_coordinator;
pub mod compaction_policy;
pub mod compaction_tuning;
pub mod compactor;
pub mod context_fold;
pub mod default_compaction;
pub mod host_options;
pub mod image_eviction;
pub mod llm;
pub mod outcome;
pub mod pinned_context;
pub mod prompt_cache_break;
pub mod provider_turn_boundary;
pub mod secret_redaction;
pub mod session_state_summary;
pub mod tool_result_store;
pub mod transcript;
pub mod usage;
pub mod verify_budgets;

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
pub use context_fold::{
    fold_subtrajectory, read_folded_trajectory, session_archive_dir, ContextFoldError, FoldStore,
    FoldedTrajectory,
};
pub use default_compaction::CompactionModelRouteResolver;
pub use image_eviction::{
    prepare_image_history, prepare_image_history_with_accounting, ImageAccountingBasis,
    ImageBudgetEvidence, ImageBudgetPolicy, ImageProviderProfile, ImageRequestAccounting,
    PreparedImageHistory, IMAGE_HISTORY_RECLAIM_TARGET_BYTES, IMAGE_HISTORY_TRIGGER_BYTES,
};
pub use llm::{CacheRetention, LlmClient, LlmRequestMetadata, LlmResponse, ScriptedLlm};
pub use tool_result_store::{read_tool_result, ToolResultStore};
pub use transcript::Transcript;
pub use usage::{ModelPrices, UsageAccount};
pub use default_compaction::CompactionModelRouteResolver;
pub use outcome::CompactionOutcome;

#[cfg(test)]
mod tests {
    #[test]
    fn the_root_names_the_outcome_and_the_transcript() {
        let outcome = crate::CompactionOutcome {
            compacted: false,
            summary: String::new(),
            dropped_count: 0,
            archive: None,
        };
        assert!(!outcome.compacted);
    }
}
