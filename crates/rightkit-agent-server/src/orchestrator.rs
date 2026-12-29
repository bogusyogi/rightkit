//! The daemon-side orchestration entry point — turns a goal into a running
//! multi-agent conductor run.
//!
//! This is where the pure pieces meet the real engine:
//! - [`plan_goal`] asks the conductor's model to decompose the goal into a task
//!   graph (structured JSON), parsed by [`parse_plan`].
//! - [`SpawnWorker`] is the real [`Worker`] — it runs each task by spawning a
//!   `SessionEngine` agent through [`DaemonState`]'s existing spawn path (which
//!   already applies the agent's persona + tool ceiling and streams sub-agent
//!   events to the conductor's conduit).
//! - [`DaemonState::run_conductor`] ties planning → `run_graph` → completion,
//!   streaming `TaskGraphUpdated` as the graph advances.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rightkit_agent_engine_core::llm::LlmClient;
use rightkit_agent_engine_core::secret_redaction::SecretRedactor;
use rightkit_agent_engine_protocol::ArtifactRow as ProtocolArtifact;
use rightkit_agent_engine_protocol::{ProtocolEvent, TaskNode, TaskState, TranscriptMessage};
use rightkit_agent_engine_tasks::TaskGraph;
use rightkit_agent_orchestration::coding::catalog::{build_catalog, roster_entries};
use rightkit_agent_orchestration::coding::conductor_day_from_iso;
use rightkit_agent_orchestration::coding::orchestrator::RunOutcome;
use rightkit_agent_orchestration::coding::registry::AgentRegistry;
use rightkit_agent_orchestration::coding::router::AgentRouter;
use rightkit_agent_orchestration::coding::trigger::{
    parse_announced_path, Path as RoutePath, TRIGGER_RULE,
};
use rightkit_agent_orchestration::coding::{
    run_graph_resumable_with_conductor_and_handoff_archive, EvolutionHarness, FailureKind,
    GraphCheckpointStore, HandoffArchiveConfig, JurorVerdict, JuryDecision, JurySystem, Worker,
    WorkerOutcome, WorkerResult, WorkerTask,
};

use crate::api::{
    lock_recover, now_iso, now_millis, push_session_artifact, update_session_model, DaemonState,
    LiveSession,
};
use crate::provider_client::ProviderLlmClient;
use rightkit_llm::agent_providers::client::capacity::measure_o200k_base as token_count;

use rightkit_agent_orchestration::coding::mechanism::{
    CapabilityDescriptor, CapabilitySource, MechanismDecision, MechanismRequest, MechanismResolver,
    StaticCapabilitySource, StructuredSignals,
};
use rightkit_agent_orchestration::coding::personas::PersonaRegistry;
use rightkit_agent_orchestration::coding::role_pack::{
    self, RolePackCatalogEntry, RolePackError as SpawnRolePackError,
};

#[path = "orchestrator/worker.rs"]
mod worker;
pub use worker::*;
#[path = "orchestrator/planning.rs"]
mod planning;
pub use planning::*;
#[path = "orchestrator/router.rs"]
mod router_part;
pub use router_part::*;
#[path = "orchestrator/mechanism_host.rs"]
mod mechanism_host;
pub(crate) use mechanism_host::*;
#[path = "orchestrator/run_conductor.rs"]
mod run_conductor;
use run_conductor::*;
#[path = "orchestrator/run_conductor/core_helpers.rs"]
mod core_helpers;
use core_helpers::*;
#[path = "orchestrator/run_conductor/finalize_goal.rs"]
mod finalize_goal;
pub(crate) use finalize_goal::*;
#[path = "orchestrator/run_conductor/victory_gate.rs"]
mod victory_gate;
use victory_gate::*;
#[path = "orchestrator/run_conductor/benchmark_promotion.rs"]
mod benchmark_promotion;
#[path = "orchestrator/helpers.rs"]
mod helpers;
#[path = "orchestrator/run_conductor/plan_jury.rs"]
mod plan_jury;
#[path = "orchestrator/run_conductor/routing_direct.rs"]
mod routing_direct;
use helpers::*;
