//! Startup options and run-local subagent admission accounting.
use std::{path::PathBuf, sync::Arc};
#[derive(Clone, Debug, Default)]
pub struct SessionRuntimeOptions {
    pub model: Option<String>,
    /// Per-call native provider override. Transient child state only; never
    /// written back to an agent profile or workspace configuration.
    pub provider_id: Option<String>,
    /// Structured inference authority carried intact through child forks.
    pub inference_selection: Option<crate::inference_runtime::InferenceSelection>,
    pub inference_fingerprint: Option<String>,
    pub resolved_inference_route: Option<crate::inference_runtime::ResolvedInferenceRoute>,
    pub fallback_models: Vec<String>,
    pub allowed_tools: Vec<String>,
    pub disallowed_tools: Vec<String>,
    pub toolset: Option<String>,
    /// Tool profile that narrows this session's own tools only. Unlike `allowed_tools`/`toolset`
    /// (a ceiling every child inherits), children do not inherit it: an orchestrator that may not
    /// read files can still spawn a reader that can. Set from `run --own-toolset` or a role's
    /// `[orchestration.agents.<role>] toolset`.
    pub own_toolset: Option<String>,
    pub active_skills: Vec<String>,
    pub execution_backend: Option<String>,
    pub execution_workspace_id: Option<String>,
    pub execution_workspace_path: Option<PathBuf>,
    pub execution_network_profile: Option<String>,
    /// Root conductor for this session. Omitted/persisted legacy sessions are
    /// always native host sessions, never implicitly delegated to a
    /// vendor CLI.
    pub driver_kind: String,
    pub mcp_channel: String,
    pub spec_id: Option<String>,
    pub effort: Option<String>,
    pub thinking_budget_tokens: Option<u32>,
    pub disable_thinking: bool,
    pub safe_mode: bool,
    pub forked_from_session_id: Option<String>,
    pub permission_mode: Option<rightkit_agent_policy::PermissionMode>,
    pub max_iterations: Option<u32>,
    pub budget_ceiling_usd: Option<f64>,
    /// Seconds after which the host stops this session's run whatever it is doing (a scheduled run's
    /// `max_seconds`). Stated in the session posture with host option `posture_states_limits`.
    pub wall_clock_limit_s: Option<u64>,
    /// Explicit CLI replacement prompt, scoped to this session.
    pub system_prompt: Option<String>,
    /// CLI prompt suffix, including structured-output constraints.
    pub append_system_prompt: Option<String>,
    /// JSON Schema from `run --output-schema`, sent to the provider as its native structured-output parameter.
    pub output_schema: Option<serde_json::Value>,
    /// Additional instruction roots for the canonical instruction loader.
    pub add_dir: Vec<String>,
    pub bare: bool,
    /// Context fork (the spawn tool's `fork: true`): the child engine starts from these
    /// messages (the parent's completed transcript) before its task arrives.
    pub fork_seed: Option<Vec<rightkit_agent_engine_protocol::TranscriptMessage>>,
    /// The parent's rendered system prompt, set for a context fork: the child sends exactly these
    /// bytes (and keeps the parent's tool lists, no role narrowing), so its first request reads the
    /// parent's prompt cache.
    pub fork_system_prompt: Option<String>,
    pub no_mcp: bool,
    pub mcp_config: Option<String>,
    /// `POST /sessions` `trustWorkspace` request: grants this one session workspace trust (policy
    /// trust and config layer). Set only by the create handler; never persisted, never inherited.
    pub trust_workspace: bool,
    /// Config-layer-only grant: the workspace layer loads whole but policy trust is untouched. A
    /// sub-agent of a granted session inherits this (so its model route resolves), never the
    /// policy grant.
    pub config_grant: bool,
    pub lineage_budget: Option<Arc<rightkit_agent_engine_core::LineageBudget>>,
    /// Fable max-effort mode: force high reasoning effort and inject the
    /// constraint-rich `FABLE_DIRECTIVE` into the system prompt.
    pub fable_mode: bool,
    /// Brief default: inject `BRIEF_DEFAULT_DIRECTIVE` into every session
    /// and sub-agent prompt. Read from `prompt.brief-default` config (default
    /// true). Overridable per-workspace.
    pub brief_default: bool,
}

pub fn session_user_surfaces_enabled(options: &SessionRuntimeOptions) -> bool {
    !options.safe_mode
}

/// Why the daemon has no engine to route turns to. Recorded once at boot so
/// the user-facing message states the actual cause instead of always blaming a
/// missing API key — a configured-but-unresolvable provider route used to
/// report "add an OpenRouter key", sending users to fix something that was
/// never wrong.
static ENGINE_UNAVAILABLE_REASON: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn record_engine_unavailable_reason(reason: impl Into<String>) {
    let _ = ENGINE_UNAVAILABLE_REASON.set(reason.into());
}

pub fn missing_provider_key_message() -> String {
    match ENGINE_UNAVAILABLE_REASON.get() {
        Some(reason) => format!("Local engine is running, but no model provider is active: {reason}"),
        None => format!(
            "Local engine is running, but no model provider is active. Configure a provider API key or a local provider route, then restart {}.",
            rightkit_agent_config::app_name()
        ),
    }
}

/// The configuration a run may apply to cap its own sub-agent activity.
/// Carried on `SessionRuntimeOptions` once it leaves the fork builder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunSubagentBudget {
    /// Max **simultaneous** sub-agents the run may keep in flight. A spawn
    /// that would exceed this limit is refused at once, except a background spawn
    /// (`SubagentSpawnOptions::queue_when_full`), which waits for a free slot (up to
    /// 30 minutes, interrupt-aware; see `admit_subagent_budget`).
    pub concurrent_max: u32,
    /// Max sub-agents the run may accept across its **entire lifetime**.
    /// Counts retries, restarts, and completions equally; only declined
    /// spawns do not count.
    pub cumulative_max: u32,
}

impl Default for RunSubagentBudget {
    fn default() -> Self {
        Self {
            concurrent_max: Self::DEFAULT_CONCURRENT,
            cumulative_max: Self::DEFAULT_CUMULATIVE,
        }
    }
}

impl RunSubagentBudget {
    pub const DEFAULT_CONCURRENT: u32 = 4;
    pub const DEFAULT_CUMULATIVE: u32 = 64;

    pub fn with_concurrent(mut self, n: u32) -> Self {
        self.concurrent_max = n;
        self
    }

    pub fn with_cumulative(mut self, n: u32) -> Self {
        self.cumulative_max = n;
        self
    }
}

/// Where the run sits inside the lifecycle — used to keep cumulative counts
/// correct on restart/recovery without double-counting previously completed
/// sub-agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentLifecycleMark {
    /// Sub-agent finished (success or failure); counts only toward the
    /// cumulative total.
    Completed,
}

/// Result of an admission decision. Errors carry enough context for the
/// caller to surface a useful message and pick whether to retry, queue, or
/// surface the failure as a typed `RunGovernanceRejected`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BudgetDecision {
    /// Spawn admitted; caller increments its in-flight count exactly once
    /// when it transitions to `InFlight`.
    Admit,
    /// Spawn refused because the concurrent cap would be exceeded.
    RefuseConcurrent {
        concurrent_limit: u32,
        concurrent_in_flight: u32,
        cumulative_limit: u32,
        cumulative_used: u32,
    },
    /// Spawn refused because the cumulative cap would be exceeded.
    RefuseCumulative {
        concurrent_limit: u32,
        concurrent_in_flight: u32,
        cumulative_limit: u32,
        cumulative_used: u32,
    },
}

/// Per-run sub-agent ledger.
#[derive(Debug)]
pub struct RunBudgetLedger {
    budget: RunSubagentBudget,
    /// Cumulative counts only move forward (except via cancellation, which
    /// rolls the entry back). Store as a flat counter rather than a HashMap
    /// so the lock overhead stays minimal.
    cumulative_used: u32,
    concurrent_in_flight: u32,
    /// Like `cumulative_used`, but a new run does not reset it: a child may outlive the run.
    started: u32,
}

impl RunBudgetLedger {
    pub fn new(budget: RunSubagentBudget) -> Self {
        Self {
            budget,
            cumulative_used: 0,
            concurrent_in_flight: 0,
            started: 0,
        }
    }

    /// Children started so far, over all runs.
    pub fn started(&self) -> u32 {
        self.started
    }

    pub fn cumulative_used(&self) -> u32 {
        self.cumulative_used
    }

    pub fn concurrent_in_flight(&self) -> u32 {
        self.concurrent_in_flight
    }

    /// Refresh configured limits without losing run-scoped usage. On daemon
    /// restart there are no surviving in-flight workers, while the persisted
    /// cumulative count remains authoritative.
    pub fn configure(&mut self, budget: RunSubagentBudget, persisted_cumulative: Option<u32>) {
        self.budget = budget;
        if self.cumulative_used == 0 {
            self.cumulative_used = persisted_cumulative.unwrap_or(0);
        }
    }

    /// Start a new run with a fresh cumulative count (orchestration rule 6): the
    /// cumulative limit is per run, so earlier goals in the same chat do not use
    /// it up. Workers still in flight keep their slots.
    pub fn reset_cumulative(&mut self) {
        self.cumulative_used = 0;
    }

    /// Try to admit a new sub-agent. Returns a [`BudgetDecision`] and
    /// advances the counters only when the call is `Admit`.
    pub fn try_admit(&mut self) -> BudgetDecision {
        if self.concurrent_in_flight >= self.budget.concurrent_max
            && self.budget.concurrent_max != u32::MAX
        {
            return BudgetDecision::RefuseConcurrent {
                concurrent_limit: self.budget.concurrent_max,
                concurrent_in_flight: self.concurrent_in_flight,
                cumulative_limit: self.budget.cumulative_max,
                cumulative_used: self.cumulative_used,
            };
        }
        if self.cumulative_used >= self.budget.cumulative_max
            && self.budget.cumulative_max != u32::MAX
        {
            return BudgetDecision::RefuseCumulative {
                concurrent_limit: self.budget.concurrent_max,
                concurrent_in_flight: self.concurrent_in_flight,
                cumulative_limit: self.budget.cumulative_max,
                cumulative_used: self.cumulative_used,
            };
        }
        self.cumulative_used = self.cumulative_used.saturating_add(1);
        self.concurrent_in_flight = self.concurrent_in_flight.saturating_add(1);
        self.started = self.started.saturating_add(1);
        BudgetDecision::Admit
    }

    /// Apply a lifecycle mark. The ledger refuses unexpected transitions
    /// so retry/cancel/restart/completion bookkeeping stays consistent.
    pub fn mark(&mut self, mark: SubagentLifecycleMark) {
        match mark {
            SubagentLifecycleMark::Completed => {
                self.concurrent_in_flight = self.concurrent_in_flight.saturating_sub(1);
            }
        }
    }

    /// Cancel-and-rollback for a spawn that was admitted but rejected by a
    /// downstream seam (e.g. the worktree failed to create). Returns the
    /// caller back to the state they were in before `try_admit`.
    pub fn rollback_after_admit(&mut self) {
        self.concurrent_in_flight = self.concurrent_in_flight.saturating_sub(1);
        self.cumulative_used = self.cumulative_used.saturating_sub(1);
        self.started = self.started.saturating_sub(1);
    }
}
