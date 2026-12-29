//! Trait implementations that express DaemonState's identity as a runtime —
//! sub-agent spawning, message dispatch, and team directory.
//!
//! Relocated verbatim from api.rs (2026-06-20) to shrink the daemon's monolith
//! and isolate the trait surface (SECURITY F11 auditability). Behaviour is
//! unchanged: the impl blocks moved as-is; api.rs still owns the
//! DaemonState struct, the router, and the free helpers these impls call.
//!
//! ponytail: the plan's optional decomposition of `spawn` into five named phase
//! helpers is deferred — its provided code dropped the timeout `interrupt_tx`
//! signal (a behaviour regression) and rebuilt the fork twice. Relocation alone
//! achieves the file-size/auditability goal with zero behaviour change; revisit
//! the decomposition as its own slice if spawn grows further.

use rightkit_agent_engine_core::conduit::ConduitReceive;
use rightkit_agent_engine_protocol::ProtocolEvent;
use rightkit_agent_engine_runtime_middleware::MiddlewarePhase;
use rightkit_agent_orchestration::coding::subagent_routing::{
    resolve_invocation, Profile, TaskSpec,
};

use crate::api::DaemonSubagentSupervisor;
use crate::api::{
    build_subagent_fork, cleanup_subagent_worktree, decorate_user_payload_with_system_reminder,
    dynamic_user_turn_reminder, lock_recover, native_spawn_route, now_iso, now_millis,
    plain_worktree_refusal, prepare_subagent_workspace, publish_agent_roster,
    record_subagent_runtime_span, record_subagent_transcript_artifact, BudgetDecision, DaemonState,
    LiveSession, RunBudgetLedger, RunSubagentBudget, SubagentIdentity, SubagentSpan,
    SubagentSpanExecution, SubagentSpanSubject,
};
use crate::api_stores::update_team_store;

#[path = "daemon_state/session_config_grants.rs"]
mod session_config_grants;
pub(crate) use session_config_grants::*;

#[path = "daemon_state/daemon_state_impl.rs"]
mod daemon_state_impl;
pub(crate) use daemon_state_impl::*;
