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
//! Teams, governance, personas, role packs, the bakeoff and proof harnesses and the other modules
//! that do not depend on the agent registry live in `rightkit-agent-coding-orchestrator` and are
//! re-exported here; the modules declared below build on them. Every path under `coding::` is unchanged.

pub use rightkit_agent_coding_orchestrator::coding::*;

pub mod builtins;
pub mod catalog;
pub mod checkpoint;
pub mod conductor;
pub mod eval_hack;
pub mod evolution;
pub mod handoff_brief;
pub mod mechanism;
pub mod orchestrator;
pub mod recovery;
pub mod registry;
pub mod review_panel;
pub mod router;
pub mod spawn;
#[cfg(feature = "spend")]
pub mod spend_gate;
#[cfg(feature = "coding-host")]
pub mod supervision;

pub use checkpoint::{
    resume_graph, run_graph_resumable, run_graph_resumable_with_conductor_and_handoff_archive,
    GraphCheckpointStore, ResumeGraphRequest,
};
pub use conductor::{
    Conductor, ConductorPlan, EchoWorker, FailWorker, Worker, WorkerOutcome, WorkerResult,
    WorkerTask,
};
pub use eval_hack::{detect as detect_eval_hacks, EvalHackFinding};
pub use evolution::{
    bucket_from_estimate, run_record_from_result, DurationAwareRouter, EvolutionHarness,
    HarnessTracer,
};
#[cfg(feature = "coding-repo-graph")]
pub use handoff_brief::SkeletonizeConfig;
pub use handoff_brief::{
    estimate_baseline_tokens, ContextItem, HandoffArchiveConfig, HandoffBrief, HandoffBriefBuilder,
};
pub use orchestrator::{
    recovering_worker, run_graph, run_graph_with_checkpoint_hook, run_graph_with_conductor,
    run_graph_with_conductor_and_handoff_archive, run_graph_with_recovery, RunOutcome,
};
pub use recovery::{RecoveringWorker, RecoveryNote, StepLocator};
pub use registry::{AgentDescriptor, AgentRegistry};
pub use review_panel::{
    council_for_category, execute_panel, jury_for_category, PanelAuthority, PanelKind, PanelMember,
    PanelMemberResult, PanelRunResult, ReviewPanel,
};
pub use router::AgentRouter;
pub use spawn::{spawn_with_capabilities, SpawnPlan, SpawnRequest, SpawnTranscriptArtifact};
