//! `host_orchestration` — multi-agent coordination for the the host app engine.
//!
//! This crate provides the building blocks for orchestrating multiple agents:
//! an [`AgentRegistry`] of available agents, an [`AgentRouter`] that matches tasks
//! to agents, a [`Conductor`] that runs worker tasks (sequentially or in parallel),
//! a [`JurySystem`] that aggregates validation verdicts, an
//! [`OrchestrationGovernance`] layer that allows/denies actions, a
//! [`VerificationParser`], and a [`RunWatchdog`] that detects stalled runs.

pub mod compare;
pub mod completion;
pub mod conductor_cache_key;
pub mod diff_walkthrough;
pub mod dispatch;
pub mod error;
pub mod escalation;
pub mod executed_bakeoff;
pub mod failure;
pub mod goal_loop;
pub mod governance;
pub mod host;
pub mod jury;
pub mod personas;
pub mod predicate;
pub mod promotion;
pub mod prompt_version;
pub mod proposal_activation;
#[cfg(feature = "coding-repo-graph")]
pub mod repo_map;
pub mod role_pack;
pub mod role_pack_mcp;
pub mod rollout;
pub mod run_governance;
pub mod session_recap;
pub mod sibling_hold;
pub mod small_model_utility;
pub mod subagent_routing;
pub mod task_list_projection;
pub mod taste;
pub mod taste_engine;
pub mod teams;
pub mod terminal_bench;
pub mod trajectory_detector;
pub mod trigger;
pub mod unbacked_work_gate;
pub mod verification;
pub mod watchdog;

pub use compare::{BlindComparison, BlindEntry, Candidate, ComparisonOutcome};
pub use completion::{arbitrate, Arbitration, CompletionConfig, CompletionInput, CompletionState};
pub use conductor_cache_key::{
    conductor_day_from_iso, conductor_stable_cache_key, CONDUCTOR_CACHE_KEY_PREFIX,
};
pub use dispatch::{
    ClassifierComplexity, ClassifierOutcome, DispatchClassifier, DispatchDecision, DispatchRouter,
    ExecutionStrategy, JudgeSource,
};
pub use error::OrchestrationError;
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
pub use failure::{FailureDimension, FailureKind};
pub use governance::rules::{BudgetRule, ConcurrencyRule, GovernanceRule, TrustRule};
pub use governance::{GateDecision, GovernanceContext, GovernanceVerdict, OrchestrationGovernance};
pub use jury::{JurorVerdict, JuryDecision, JurySystem};
pub use predicate::{PredicateContext, PredicateEvaluator};
pub use promotion::{decide_promotion, BenchmarkReport, PromotionConfig, PromotionDecision};
pub use prompt_version::{PromptRegistry, PromptVersion, WorkflowVariant, WorkflowVariantRegistry};
pub use proposal_activation::{ActivatableProposal, ProposalActivator, ProposalStatus};
#[cfg(feature = "coding-repo-graph")]
pub use repo_map::{
    RepositoryMap, RepositoryMapEntry, RepositoryMapSource, DEFAULT_REPOSITORY_MAP_TOKENS,
};
pub use rollout::{Rollout, RolloutConfig, RolloutEvent, RolloutStage};
pub use subagent_routing::{
    derive_context_request, resolve_invocation, CapabilityGrant, ContextRequest, PrefixChangeEvent,
    PrefixChangeReason, PrefixChangeSink, Profile, ProfileCeilingViolation,
    RecordingPrefixChangeSink, ResolvedInvocation, SchedulerPolicy, SessionTurnModel, TaskSpec,
};
pub use taste::{
    compute_taste_score, mop_rate, reliability_decay_curve, reliability_decay_slope,
    variance_amplification_factor, DurationBucket, RunRecord, TasteScore,
};
pub use taste_engine::{propose, ImprovementKind, ImprovementProposal, TasteEngineConfig};
pub use terminal_bench::{TbenchCatalog, TbenchCategory, TbenchDifficulty, TbenchTask};
pub use trajectory_detector::SequenceAnomalyDetector;
pub use verification::{VerificationIssue, VerificationParser, VerificationResult};
pub use watchdog::RunWatchdog;
