#![allow(
    dead_code,
    unused_variables,
    unused_imports,
    unused_mut,
    clippy::too_many_arguments,
    clippy::useless_conversion,
    clippy::derivable_impls,
    clippy::doc_lazy_continuation,
    clippy::needless_range_loop
)]

//! Multi-agent orchestration for coding agents.
//!
//! The registry, router, conductor, jury, governance and teams layer lives in
//! `rightkit-agent-coding-orchestrator` and is re-exported here; the modules declared below
//! (graph execution, checkpoints, bakeoffs, mechanisms, supervision and the proof harnesses)
//! build on it. Every path under `coding::` is unchanged.

pub use rightkit_agent_coding_orchestrator::coding::*;

pub mod checkpoint;
pub mod compare;
pub mod executed_bakeoff;
pub mod mechanism;
pub mod orchestrator;
pub mod promotion;
pub mod proposal_activation;
pub mod rollout;
pub mod run_governance;
pub mod session_recap;
#[cfg(feature = "spend")]
pub mod spend_gate;
#[cfg(feature = "coding-host")]
pub mod supervision;
pub mod task_list_projection;
pub mod terminal_bench;
pub mod trajectory_detector;
pub mod unbacked_work_gate;

pub use checkpoint::{
    resume_graph, run_graph_resumable, run_graph_resumable_with_conductor_and_handoff_archive,
    GraphCheckpointStore, ResumeGraphRequest,
};
pub use compare::{BlindComparison, BlindEntry, Candidate, ComparisonOutcome};
pub use executed_bakeoff::{
    evaluate_bakeoff, run_executed_bakeoff, to_membrane_comparison, ArtifactDigestVerifier,
    ArtifactRequirement, BakeoffError, BakeoffExecutor, BakeoffGateConfig, BakeoffGateDecision,
    BakeoffReport, ContextClass, EvaluationTask, EvidencePolicy, EvidenceSource, ExecutionArtifact,
    ExecutionObservability, ExecutionRecord, ExecutionRequest, ExecutionTopology,
    ExecutorDescriptor, MembraneAdapterError, MembraneCandidateCase, MembraneCandidateComparisonV1,
    MembraneCaseBinding, MembraneCaseJudgements, MembraneComparisonBindings,
    MembraneComparisonLimits, MembraneComparisonUsage, RecordedExecution, RecordedFixtureExecutor,
    ReviewFinding, StableTaskId, TaskIdentity, ToolCallTrace, VerificationContract,
    VerificationVerdict, Verifier,
};
pub use orchestrator::{
    recovering_worker, run_graph, run_graph_with_checkpoint_hook, run_graph_with_conductor,
    run_graph_with_conductor_and_handoff_archive, run_graph_with_recovery, RunOutcome,
};
pub use promotion::{decide_promotion, BenchmarkReport, PromotionConfig, PromotionDecision};
pub use proposal_activation::{ActivatableProposal, ProposalActivator, ProposalStatus};
pub use rollout::{Rollout, RolloutConfig, RolloutEvent, RolloutStage};
pub use terminal_bench::{TbenchCatalog, TbenchCategory, TbenchDifficulty, TbenchTask};
pub use trajectory_detector::SequenceAnomalyDetector;
