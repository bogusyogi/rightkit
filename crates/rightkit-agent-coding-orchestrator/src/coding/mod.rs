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

//! `host_orchestration` — multi-agent coordination for the the host app engine.
//!
//! This crate provides the building blocks for orchestrating multiple agents:
//! an [`AgentRegistry`] of available agents, an [`AgentRouter`] that matches tasks
//! to agents, a [`Conductor`] that runs worker tasks (sequentially or in parallel),
//! a [`JurySystem`] that aggregates validation verdicts, an
//! [`OrchestrationGovernance`] layer that allows/denies actions, a
//! [`VerificationParser`], and a [`RunWatchdog`] that detects stalled runs.

pub mod builtins;
pub mod catalog;
pub mod completion;
pub mod conductor;
pub mod conductor_cache_key;
pub mod diff_walkthrough;
pub mod dispatch;
pub mod error;
pub mod escalation;
pub mod eval_hack;
pub mod evolution;
pub mod failure;
pub mod goal_loop;
pub mod governance;
pub mod handoff_brief;
pub mod host;
pub mod jury;
pub mod personas;
pub mod predicate;
pub mod prompt_version;
pub mod recovery;
pub mod registry;
#[cfg(feature = "coding-repo-graph")]
pub mod repo_map;
pub mod review_panel;
pub mod role_pack;
pub mod role_pack_mcp;
pub mod router;
pub mod sibling_hold;
pub mod small_model_utility;
pub mod spawn;
pub mod subagent_routing;
pub mod taste;
pub mod taste_engine;
pub mod teams;
pub mod trigger;
pub mod verification;
pub mod watchdog;

pub use completion::{arbitrate, Arbitration, CompletionConfig, CompletionInput, CompletionState};
pub use conductor::{
    Conductor, ConductorPlan, EchoWorker, FailWorker, Worker, WorkerOutcome, WorkerResult,
    WorkerTask,
};
pub use conductor_cache_key::{
    conductor_day_from_iso, conductor_stable_cache_key, CONDUCTOR_CACHE_KEY_PREFIX,
};
pub use dispatch::{
    ClassifierComplexity, ClassifierOutcome, DispatchClassifier, DispatchDecision, DispatchRouter,
    ExecutionStrategy, JudgeSource,
};
pub use error::OrchestrationError;
pub use eval_hack::{detect as detect_eval_hacks, EvalHackFinding};
pub use evolution::{
    bucket_from_estimate, run_record_from_result, DurationAwareRouter, EvolutionHarness,
    HarnessTracer,
};
pub use failure::{FailureDimension, FailureKind};
pub use governance::rules::{BudgetRule, ConcurrencyRule, GovernanceRule, TrustRule};
pub use governance::{GateDecision, GovernanceContext, GovernanceVerdict, OrchestrationGovernance};
#[cfg(feature = "coding-repo-graph")]
pub use handoff_brief::SkeletonizeConfig;
pub use handoff_brief::{
    estimate_baseline_tokens, ContextItem, HandoffArchiveConfig, HandoffBrief, HandoffBriefBuilder,
};
pub use jury::{JurorVerdict, JuryDecision, JurySystem};
pub use predicate::{PredicateContext, PredicateEvaluator};
pub use prompt_version::{PromptRegistry, PromptVersion, WorkflowVariant, WorkflowVariantRegistry};
pub use recovery::{RecoveringWorker, RecoveryNote, StepLocator};
pub use registry::{AgentDescriptor, AgentRegistry};
#[cfg(feature = "coding-repo-graph")]
pub use repo_map::{
    RepositoryMap, RepositoryMapEntry, RepositoryMapSource, DEFAULT_REPOSITORY_MAP_TOKENS,
};
pub use review_panel::{
    council_for_category, execute_panel, jury_for_category, PanelAuthority, PanelKind, PanelMember,
    PanelMemberResult, PanelRunResult, ReviewPanel,
};
pub use router::AgentRouter;
pub use spawn::{spawn_with_capabilities, SpawnPlan, SpawnRequest, SpawnTranscriptArtifact};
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
pub use verification::{VerificationIssue, VerificationParser, VerificationResult};
pub use watchdog::RunWatchdog;
