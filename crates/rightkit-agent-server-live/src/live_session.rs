//! In-memory session state and its admission and cancellation guards.
use crate::budget::{missing_provider_key_message, RunBudgetLedger};
use rightkit_agent_daemon::LiveTurnHandle;
use rightkit_agent_engine_core::Conduit;
use rightkit_agent_engine_protocol::{now_iso, TranscriptMessage};
use rightkit_agent_server_log::{lock_recover, SharedStorage};
use rightkit_agent_server_session::reminders::{record_session_state, sandbox_phrase};
use std::{
    collections::HashMap,
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Mutex},
};
/// Bounded engine mailbox capacity for `LiveSession::msg_tx`. A route update
/// treats `capacity() < SESSION_MSG_CHANNEL_CAPACITY` as queued user work.
pub const SESSION_MSG_CHANNEL_CAPACITY: usize = 32;

/// The prompt-cache prefix a live session last read or wrote, and when the provider drops it.
#[derive(Debug, Clone, Copy)]
pub struct CacheWarmth {
    pub tokens: u64,
    pub expires: std::time::Instant,
}

impl CacheWarmth {
    /// What a `turnUsage` event says is warm: the response's cache reads and writes, kept for the
    /// lifetime the request asked for (the 5-minute lifetime when the event names none).
    pub fn from_turn_usage(
        cached_input_tokens: i64,
        cache_creation_tokens: i64,
        cache_ttl_ms: Option<u64>,
        now: std::time::Instant,
    ) -> Option<Self> {
        let tokens = u64::try_from(cached_input_tokens.max(0))
            .unwrap_or(0)
            .saturating_add(u64::try_from(cache_creation_tokens.max(0)).unwrap_or(0));
        let ttl_ms = cache_ttl_ms
            .unwrap_or(rightkit_agent_engine_core::prompt_cache_break::CACHE_TTL_5MIN_MS);
        (tokens > 0 && ttl_ms > 0).then(|| Self {
            tokens,
            expires: now + std::time::Duration::from_millis(ttl_ms),
        })
    }

    /// The warning for switching the model now, or `None` once the cached prefix has expired.
    pub fn switch_warning(&self, now: std::time::Instant) -> Option<String> {
        let left = self.expires.checked_duration_since(now)?;
        let minutes = left.as_secs().div_ceil(60).max(1);
        Some(format!(
            "Switching the model will miss the prompt cache (~{} tokens warm, expires in {} min); the next request pays for the whole prefix again.",
            self.tokens, minutes
        ))
    }
}

pub struct LiveSession {
    /// The system prompt the session's engine was started with, as sent (a context fork reuses it).
    pub rendered_system_prompt: Arc<Mutex<Option<String>>>,
    /// Latest cached prefix of this session's provider requests (see [`CacheWarmth`]).
    pub cache_warmth: Arc<Mutex<Option<CacheWarmth>>>,
    /// `/warm`: whether this chat keeps its cache warm, shared with its engine.
    pub chat_warm: Arc<rightkit_agent_engine_core::chat_warm::ChatWarm>,
    pub id: String,
    pub title: Arc<Mutex<String>>,
    pub model: Arc<Mutex<String>>,
    pub model_route: Option<crate::provider_client::SharedProviderRoute>,
    /// Identity only: resolved route secrets and headers never enter session state.
    pub inference_selection: Arc<Mutex<Option<crate::inference_runtime::InferenceSelection>>>,
    pub inference_fingerprint: Arc<Mutex<Option<String>>>,
    /// Opaque update seam into the live provider client. Sender state never
    /// exposes queued credentials to session serialization or debug output.
    pub inference_route_tx:
        Option<tokio::sync::mpsc::Sender<crate::inference_runtime::ResolvedInferenceRoute>>,
    pub inference_active_requests: Arc<std::sync::atomic::AtomicUsize>,
    /// Resolved provider identity for the session route. For qualified
    /// sessions this mirrors `inference_selection.connection_id`; for
    /// dynamic sessions it is the provider `ProviderRoute` was resolved
    /// against. Persisted as `providerId` so resume/fork reproduce the
    /// same provider instead of re-deriving it from defaults.
    /// `None` while a label cannot be determined (e.g. no route yet).
    pub provider_id: Arc<Mutex<Option<String>>>,
    /// Serializes route updates against prompt admission. A route update
    /// holding this gate cannot interleave with a `msg_tx` try_send, so a
    /// committed switch applies before the next turn can be admitted.
    /// `LockFailure` events do not take the gate: they never reach the
    /// engine's provider stream and need no route ordering.
    pub route_update_gate: Arc<tokio::sync::Mutex<()>>,
    /// User turns handed to the engine channel but not yet begun. Route
    /// updates treat queued work as busy so a switch never lands between
    /// admission and the first provider request of that turn.
    pub pending_admissions: Arc<std::sync::atomic::AtomicUsize>,
    /// Prompts being accepted: from before they enter `transcript` until they are handed to the
    /// engine (then counted in `pending_admissions`) or refused. See [`Self::accept_prompt`].
    pub accepting_prompts: Arc<std::sync::atomic::AtomicUsize>,
    /// Why this session was refused. It then has no engine, and this answers every prompt.
    pub isolation_refusal: Option<String>,
    pub workspace_root: String,
    pub role: Option<String>,
    pub parent_session_id: Option<String>,
    pub forked_from_session_id: Option<String>,
    pub allowed_tools: Vec<String>,
    pub disallowed_tools: Vec<String>,
    pub toolset: Option<String>,
    pub active_skills: Vec<String>,
    pub execution_backend: Option<String>,
    pub execution_workspace_id: Option<String>,
    pub execution_workspace_path: Option<PathBuf>,
    pub execution_network_profile: Option<String>,
    /// Mutable because the composer can repoint a session's conductor while it
    /// is live. Held like `title`/`model` rather than as a plain String so a
    /// switch takes effect on the next send instead of only after a restart —
    /// a stale value here makes the capability lease 409 against the kind the
    /// user just chose.
    pub driver_kind: Arc<Mutex<String>>,
    pub mcp_channel: String,
    pub spec_id: Arc<Mutex<Option<String>>>,
    pub workspace_trust: rightkit_agent_policy::WorkspaceTrust,
    /// Requested reasoning effort. Mutable because PATCH can re-route a live
    /// session's effort; projections and forks must read the updated value,
    /// not the create-time request.
    pub effort: Arc<Mutex<Option<String>>>,
    pub thinking_budget_tokens: Option<u32>,
    pub disable_thinking: bool,
    pub safe_mode: bool,
    /// Explicit per-session cost ceiling supplied by the creating authority.
    /// Child sessions inherit this as a ceiling so delegation cannot expand a
    /// trusted orchestrator's budget.
    pub budget_ceiling_usd: Option<f64>,
    /// Atomic remaining-budget ledger shared by the complete delegation tree.
    pub lineage_budget: Arc<rightkit_agent_engine_core::LineageBudget>,
    /// Per-run sub-agent budget ledger (Lane C3, task 2). Tracks concurrent
    /// and cumulative sub-agent counts and refuses spawns that would exceed
    /// either cap. Wrapped in a `tokio::sync::Mutex` so the daemon's spawn
    /// gate can `try_admit` synchronously without holding the daemon-wide
    /// sessions lock.
    pub run_budget: tokio::sync::Mutex<RunBudgetLedger>,
    /// Per-run governed completion arbiter (Lane C3, task 3). Holds the
    /// unbacked-work attempt counter for this run so a victory claim
    /// without typed mutations is refused after the policy's
    /// `max_unbacked_reenter` cap. Reset between goals so a new attempt
    /// starts fresh.
    pub governed_arbiter:
        tokio::sync::Mutex<rightkit_agent_orchestration::coding::run_governance::GovernedArbiter>,
    pub created_at: String,
    pub updated_at: Arc<Mutex<String>>,
    pub conduit: Arc<Conduit>,
    /// Send a user message to the engine task. `None` when no real provider is configured.
    pub msg_tx: Option<tokio::sync::mpsc::Sender<String>>,
    /// Live turn ownership. This is the shutdown gate's authoritative busy
    /// signal; persisted status is repaired from it after crashes.
    pub live_turn_handle: LiveTurnHandle,
    /// Submit a vendor-driver tool call to the live engine's governed dispatch
    /// path. This is the only supported execution seam for session capability
    /// gateways; callers receive the typed post-effect result.
    pub driver_tool_tx: Option<tokio::sync::mpsc::Sender<DriverToolRequest>>,
    /// Request authoritative compaction from the live engine. Manual requests
    /// use the same operation as the automatic capacity trigger.
    pub compact_tx:
        Option<tokio::sync::mpsc::Sender<rightkit_agent_engine_core::CompactionCommandV1>>,
    /// Request a structural, recoverable fold from the live engine task.
    pub context_fold_tx:
        Option<tokio::sync::mpsc::Sender<crate::live_commands::ContextFoldCommand>>,
    /// Ask the live engine task one read-only side question (`/side`, `/btw`), answered between
    /// turns on the session's request prefix with nothing written back.
    pub side_question_tx:
        Option<tokio::sync::mpsc::Sender<crate::live_commands::SideQuestionCommand>>,
    /// Live active-model compaction capability sent to the engine on model changes.
    /// Unknown models remain explicit and disable deterministic auto-compaction.
    pub compaction_policy_tx:
        Option<tokio::sync::watch::Sender<rightkit_agent_engine_core::CompactionModelPolicy>>,
    /// Shared compaction revision wake callback; execution remains serialized
    /// by the engine task's existing select loop.
    pub compaction_revision_notifier: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Set to `true` to interrupt the engine at its next iteration boundary.
    pub interrupt_tx: Option<tokio::sync::watch::Sender<bool>>,
    /// Set to `true` when the session is removed from the daemon (deleted).
    /// The engine task ends its loop at the next idle point and runs its
    /// on-exit work (A204 auto-commit), even while another task still holds
    /// a clone of this session.
    pub removed_tx: tokio::sync::watch::Sender<bool>,
    /// Live permission-mode control; the engine adopts the latest value each turn.
    pub permission_mode_tx:
        Option<tokio::sync::watch::Sender<rightkit_agent_policy::PermissionMode>>,
    /// Live session-scoped permission rules shared with the engine.
    pub permission_rules: Arc<Mutex<rightkit_agent_policy::RuleStore>>,
    /// Pending tool-approval oneshots keyed by tool_call_id.
    pub pending_approvals: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>>,
    pub pending_approval_contexts:
        Arc<Mutex<HashMap<String, rightkit_agent_engine_protocol::PendingApprovalContext>>>,
    /// Pending provider-credential responses, single-use and keyed by exact tool call.
    pub pending_credential_requests:
        Arc<Mutex<rightkit_agent_engine_core::credential_request::PendingCredentialRequests>>,
    /// In-flight tool cancellation tokens keyed by tool_call_id.
    /// Setting the sender to `true` signals the tool to abort.
    pub cancel_tokens: Arc<Mutex<HashMap<String, tokio::sync::watch::Sender<bool>>>>,
    /// Pending `ask_user` question oneshots keyed by question_id; the answer
    /// payload is delivered when the operator responds.
    pub pending_questions:
        Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<serde_json::Value>>>>,
    /// Current caller's sandbox grant UI; headless turns keep typed denials.
    pub sandbox_grant_prompts: Arc<std::sync::atomic::AtomicBool>,
    /// Pending MCP elicitation responses, keyed by server + JSON-RPC request id.
    pub pending_elicitations: Arc<Mutex<HashMap<String, PendingElicitation>>>,
    /// Pending `exit_plan_mode` approval oneshots keyed by plan_id.
    pub pending_plans: crate::plan_exit::PendingPlans,
    /// Running transcript built from conduit events + submitted user messages.
    pub transcript: Arc<Mutex<Vec<TranscriptMessage>>>,
    /// Durable event-log acknowledgement observed by request handlers.
    pub persistence_state: rightkit_agent_engine_storage::EventPersistenceState,
    /// Latest task graph snapshot from TaskGraphUpdated events.
    pub tasks: Arc<Mutex<Vec<rightkit_agent_engine_protocol::TaskNode>>>,
    /// Live background shells owned by this daemon session.
    pub background_shells: rightkit_agent_coding_tools::background_shell::BgStore,
    /// Host-composed process adapter exposed to execution handlers. Process
    /// lifecycle/schema ownership remains with the process subsystem.
    pub process_launch_adapter: Option<Arc<dyn rightkit_sandbox::execution::ProcessLaunchAdapter>>,
    /// Session-bound policy context paired with `process_launch_adapter`.
    pub process_launch_context: rightkit_sandbox::execution::ProcessLaunchContext,
    /// Live browser sessions shared by agent tools and the visible Browser pane.
    pub browser_sessions: rightkit_agent_coding_tools::browser::BrowserStore,
    /// Artifacts produced during a conductor run (worker handoffs, the
    /// goal_verification record). Surfaced by GET /runtime/artifacts.
    pub artifacts: Arc<Mutex<Vec<rightkit_agent_engine_protocol::ArtifactRow>>>,
    /// Optional durable session store used to persist artifact trust labels for
    /// replay after the live session is gone.
    pub storage: Option<SharedStorage>,
    /// Inject a message into the running engine at the next iteration boundary.
    pub steer_tx: Option<tokio::sync::mpsc::Sender<String>>,
    /// Queue already-rendered host state for the next provider-turn boundary.
    /// Producers may send while a provider stream is active; the engine never
    /// drains this channel mid-request.
    pub provider_boundary_tx:
        Option<rightkit_agent_engine_core::provider_turn_boundary::ProviderBoundarySender>,
    pub tool_catalog: Arc<crate::session_tool_catalog::SessionToolCatalog>,
    /// Persistent goal text shared with the engine (injected before every LLM call).
    pub goal: Arc<Mutex<Option<String>>>,
    /// Budget-bounded goal state (F2). Shared with the engine; the daemon writes
    /// `tokens_used` from the rollup and sets/clears the inner goal.
    pub goal_state: Arc<Mutex<Option<rightkit_agent_engine_core::GoalState>>>,
    /// Per-goal normalized unresolved-verifier-gap streak. This is session
    /// runtime state, reset whenever the operator replaces or clears the goal.
    pub goal_gap_tracker: Arc<Mutex<rightkit_agent_engine_core::GoalGapTracker>>,
    /// Send a rewind command; the engine task responds with the removed message text.
    pub rewind_tx: tokio::sync::mpsc::Sender<crate::rewind::RewindRequest>,
    /// Hook bus for this session's lifecycle events.
    pub hook_bus: rightkit_hooks::agent_hooks::HookBus,
    /// Per-sub-agent roster (F1 agent rail) accumulated from child session
    /// events; also the source of the `SessionUsageRollup` budget meter.
    pub agent_roster: Mutex<crate::agent_roster::AgentRoster>,
    /// This session's own cumulative cost, updated from its `UsageUpdated`
    /// events. `None` until the first usage event arrives, or permanently
    /// when the active model's pricing is unknown — unknown cost must never
    /// be conflated with zero. Surfaced as `costUsd` on the session row and
    /// `{app} agents --json`.
    pub cost_usd: Arc<Mutex<Option<f64>>>,
    /// True when every priced request so far carried the provider's own charge (billed), not a
    /// price-table estimate. Surfaced as `costBilled` on the session row.
    pub cost_billed: Arc<std::sync::atomic::AtomicBool>,
    /// Shared counter the engine bumps on every successful typed
    /// `WorkspaceMutation`. Read by `finalize_goal` so the unbacked-victory
    /// gate sees the real count from the engine task, not a hardcoded zero.
    /// Reset on session creation; persists across turns for the session's
    /// lifetime.
    pub typed_mutations: Arc<std::sync::atomic::AtomicU32>,
    /// FM-188 itemized per-task evidence keyed by stable task/job identity.
    /// Typed mutation counts are attributed per `TaskNode.id` (or job id).
    /// `finalize_goal` builds `GovernedCompletionInput::task_evidence` from
    /// this map + the live task graph, so the gate refuses only tasks
    /// lacking evidence.
    pub task_typed_evidence: Arc<Mutex<std::collections::HashMap<String, u32>>>,
    /// Optional mapping from stable task id to stable job id. When a task is
    /// dispatched as a job, this records the job identity so the gate can
    /// key on the durable job id across retries.
    pub task_job_ids: Arc<Mutex<std::collections::HashMap<String, String>>>,
    /// Cached completion-evidence flags written by the conductor's jury
    /// arbitration before `finalize_goal` reads them. `verification_present`
    /// is true iff a goal_verification artifact exists; `verification_approved`
    /// is true iff the auto-jury approved it. `finalize_goal` builds the
    /// `CompletionInput` from these instead of a hardcoded `true`.
    pub completion_evidence: Arc<Mutex<CompletionEvidence>>,
}

pub struct PendingElicitation {
    pub response: tokio::sync::oneshot::Sender<serde_json::Value>,
    pub requested_schema: Option<serde_json::Value>,
}

pub struct PendingElicitationCleanup {
    pub(super) pending: Arc<Mutex<HashMap<String, PendingElicitation>>>,
    pub(super) key: String,
}

impl PendingElicitationCleanup {
    pub fn new(pending: Arc<Mutex<HashMap<String, PendingElicitation>>>, key: String) -> Self {
        Self { pending, key }
    }
}

impl Drop for PendingElicitationCleanup {
    fn drop(&mut self) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

/// One prompt counted in [`LiveSession::accepting_prompts`] until this is dropped.
pub struct AcceptingPrompt(pub(super) Arc<std::sync::atomic::AtomicUsize>);

impl Drop for AcceptingPrompt {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

impl LiveSession {
    /// What a prompt is answered with when this session has no engine.
    pub fn no_engine_reply(&self) -> String {
        self.isolation_refusal
            .clone()
            .unwrap_or_else(missing_provider_key_message)
    }

    /// Take this before a prompt enters `transcript`, and hold it until the engine has it.
    pub fn accept_prompt(&self) -> AcceptingPrompt {
        self.accepting_prompts
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        AcceptingPrompt(self.accepting_prompts.clone())
    }

    /// True while `transcript` may hold a prompt whose turn the engine has not begun.
    pub fn prompt_waiting(&self) -> bool {
        // In the order a prompt passes through them, so none is missed in between.
        [&self.accepting_prompts, &self.pending_admissions]
            .into_iter()
            .any(|count| count.load(std::sync::atomic::Ordering::Acquire) > 0)
    }

    /// Nothing can reach a removed or killed session's shells, and its interrupt spares those of
    /// finished turns: end them here. Interactive terminals are the operator's and are left alone.
    pub fn kill_background_shells(&self) {
        for shell in lock_recover(&self.background_shells, "live.background_shells").values() {
            if shell.process_kind() != "terminalSession" {
                shell.kill();
            }
        }
    }

    /// Tell the engine task this session was removed, so its loop ends.
    pub fn mark_removed(&self) {
        let _ = self.removed_tx.send(true);
    }

    /// Internal producers serialize with the same route authority as user admission.
    pub async fn send_route_bound_text(&self, text: String) -> Result<(), String> {
        let tx = self.msg_tx.as_ref().ok_or("session has no live engine")?;
        // Reserve before taking the gate: a full queue must not block a running
        // engine's next provider request while this sender waits for capacity.
        let permit = tx
            .reserve()
            .await
            .map_err(|_| "session provider channel is closed")?;
        let _gate = self.route_update_gate.lock().await;
        self.pending_admissions
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        permit.send(text);
        Ok(())
    }

    pub async fn try_admit_route_bound_text(&self, text: String) -> Result<(), String> {
        let _gate = self.route_update_gate.lock().await;
        let tx = self.msg_tx.as_ref().ok_or("session has no live engine")?;
        self.pending_admissions
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if let Err(error) = tx.try_send(text) {
            self.pending_admissions
                .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            return Err(error.to_string());
        }
        Ok(())
    }

    /// Publish host-rendered state for promotion at next provider boundary.
    /// A single monotonic sequence keeps each category deterministic while
    /// provider requests already in flight retain their captured inputs.
    pub fn publish_boundary_text(&self, kind: &str, content: impl Into<String>) {
        static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let Some(sender) = self.provider_boundary_tx.as_ref() else {
            return;
        };
        let update = rightkit_agent_engine_core::provider_turn_boundary::BoundaryTextUpdate::new(
            REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
            content,
        );
        let update = match kind {
            "prompt" => {
                rightkit_agent_engine_core::provider_turn_boundary::ProviderBoundaryUpdate::Prompt(update)
            }
            "world" => {
                rightkit_agent_engine_core::provider_turn_boundary::ProviderBoundaryUpdate::WorldState(update)
            }
            _ => rightkit_agent_engine_core::provider_turn_boundary::ProviderBoundaryUpdate::Context(update),
        };
        let _ = sender.send_latest(update);
    }

    /// Atomically publish a replacement MCP manager with its visible tool
    /// catalog. The engine adopts both only at its next provider boundary.
    pub fn publish_mcp_manager(
        &self,
        manager: Arc<rightkit_mcp::agent_mcp::McpManager>,
        tools: Arc<rightkit_agent_coding_tools::ToolRegistry>,
    ) {
        static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let Some(sender) = self.provider_boundary_tx.as_ref() else {
            return;
        };
        let revision = REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let _ = sender.send_latest(
            rightkit_agent_engine_core::provider_turn_boundary::ProviderBoundaryUpdate::McpManager {
                revision,
                manager,
                tools,
            },
        );
    }
}

pub struct DriverToolRequest {
    pub call: rightkit_agent_engine_protocol::ToolCall,
    pub permission_only: bool,
    /// The vendor CLI's wording for a `permission_only` request's card.
    pub details: Option<rightkit_agent_engine_protocol::ApprovalCardDetails>,
    pub response: tokio::sync::oneshot::Sender<rightkit_agent_coding_tools::ToolResult>,
}

/// Cached completion-evidence flags consumed by `finalize_goal` to build
/// the `CompletionInput`. Set by the conductor's jury arbitration.
#[derive(Debug, Clone, Copy, Default)]
pub struct CompletionEvidence {
    pub verification_present: bool,
    pub verification_approved: bool,
}

/// The per-request overrides a provider route is built with: reasoning effort, thinking-token
/// budget, and whether thinking is switched off.
#[derive(Clone)]
pub struct RouteOverrides {
    pub effort: Option<String>,
    pub thinking_budget_tokens: Option<u32>,
    pub disable_thinking: bool,
}

/// Who a live session is: its id and role, the workspace it works in, its title and its parent.
pub struct SessionIdentity<'a> {
    pub id: &'a str,
    pub role: Option<&'a str>,
    pub workspace_root: &'a str,
    pub title: &'a str,
    pub parent_session_id: Option<&'a str>,
}

/// What a session starts from when it is rebuilt rather than created: the visible and the
/// engine transcript, the highest event seq already stored, and the compaction epoch.
pub struct SessionSeed {
    pub seed: Option<Vec<TranscriptMessage>>,
    pub engine_seed: Option<Vec<TranscriptMessage>>,
    pub stored_task_graph: Vec<rightkit_agent_engine_protocol::TaskNode>,
    pub stored_accepted_todos: Option<crate::rehydrate::AcceptedTodoSnapshot>,
    pub high_water: i64,
    pub compaction_epoch: u64,
}

impl LiveSession {
    /// Why this running session may not be switched to `mode`: a session starting in it would be
    /// given a worktree of its own and this one has none. `None` also for a session already in
    /// `mode`, and for a folder that can have no worktree, where such a session runs in place.
    pub fn bypass_switch_refusal(
        &self,
        mode: rightkit_agent_policy::PermissionMode,
        trust: rightkit_agent_policy::WorkspaceTrust,
    ) -> Option<String> {
        let unchanged = self
            .permission_mode_tx
            .as_ref()
            .is_some_and(|tx| *tx.borrow() == mode);
        if unchanged || !rightkit_agent_policy::TrustPolicy::requires_isolation(mode, trust) {
            return None;
        }
        let folder = std::path::Path::new(self.workspace_root.trim());
        // A sub-agent may share its parent's worktree; any other session needs the one in its name.
        let isolated = is_engine_isolation_worktree(folder)
            && (self.parent_session_id.is_some()
                || folder
                    .file_name()
                    .is_some_and(|name| name == self.id.as_str()));
        // With no folder, or the root of the disk, a starting session gets a temporary one.
        let in_place = !folder.as_os_str().is_empty()
            && folder != std::path::Path::new("/")
            && !crate::git_workspace::has_commit(folder);
        (!isolated && !in_place).then(|| {
            "Bypass is refused for this running session: it works in your folder, and in bypass mode \
             a session must run in a git worktree of its own. Start a new session in bypass mode."
                .to_string()
        })
    }
}

/// True when `workspace` is a linked git worktree the engine made under
/// `<workspace>/<state dir>/worktrees/<name>`.
pub fn is_engine_isolation_worktree(workspace: &std::path::Path) -> bool {
    let Some(worktrees) = workspace.parent() else {
        return false;
    };
    worktrees
        .file_name()
        .is_some_and(|name| name == "worktrees")
        && worktrees
            .parent()
            .and_then(|state| state.file_name())
            .is_some_and(|name| {
                name == std::ffi::OsStr::new(&rightkit_agent_config::state_dir_name())
            })
        && rightkit_agent_coding_tools::repository_root::linked_worktree_source(workspace).is_some()
}

/// The `Session state` line as it reads now, whatever the model was last told (it records nothing). It names
/// the permission mode and the shell sandbox now in force; both can change mid-session, so they ride in the
/// turn's reminder (appended to the latest user message) and never in the cached prefix.
pub fn session_state_text(live: &LiveSession) -> Option<String> {
    let mode = *live.permission_mode_tx.as_ref()?.borrow();
    let tier = effective_sandbox_tier_for_session(&live.workspace_root, mode);
    Some(format!(
        "Session state: permission mode {}; shell sandbox {}.",
        mode.wire_name(),
        sandbox_phrase(tier)
    ))
}

/// Sample the live sandbox and permission mode before building this turn's reminder.
pub fn session_state_note(live: &LiveSession, session_id: &str, user_seq: i64) -> Option<String> {
    record_session_state(
        session_state_text(live)?,
        &live.workspace_root,
        live.storage.clone(),
        session_id,
        user_seq,
    )
}

pub fn touch_session(s: &LiveSession) {
    *lock_recover(&s.updated_at, "session.updated_at") = now_iso();
}

/// The sandbox tier a shell command in `workspace_root` runs under: the shell's own rule, so what the
/// model is told and what the shell does cannot differ.
pub fn effective_sandbox_tier_for_session(
    workspace_root: &str,
    mode: rightkit_agent_policy::PermissionMode,
) -> rightkit_agent_policy::SandboxTier {
    rightkit_agent_coding_tools::shell::effective_sandbox_tier(
        FsPath::new(workspace_root),
        Some(mode),
    )
}

pub fn permission_mode_label(mode: rightkit_agent_policy::PermissionMode) -> &'static str {
    match mode {
        rightkit_agent_policy::PermissionMode::Plan => "Plan",
        rightkit_agent_policy::PermissionMode::Ask => "Ask",
        rightkit_agent_policy::PermissionMode::AcceptEdits => "AcceptEdits",
        rightkit_agent_policy::PermissionMode::AutoSafe => "AutoSafe",
        rightkit_agent_policy::PermissionMode::Bypass => "Bypass",
    }
}

pub fn live_session_permission_mode_wire(live: &LiveSession) -> Option<&'static str> {
    live.permission_mode_tx
        .as_ref()
        .map(|tx| tx.borrow().wire_name())
}

pub fn live_session_permission_mode(live: &LiveSession) -> String {
    live.permission_mode_tx
        .as_ref()
        .map(|tx| permission_mode_label(*tx.borrow()).to_string())
        .unwrap_or_else(|| "No live mode channel".into())
}
