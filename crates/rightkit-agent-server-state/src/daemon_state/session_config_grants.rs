use super::*;

/// Sessions carrying the config-layer grant of a `POST /sessions` `trustWorkspace` (their own, or
/// inherited by a sub-agent from its parent). In memory only: never written to the trust store,
/// `PROCESS_TRUSTED` or the trust file, so a daemon restart or a dormant rehydrate drops it. Keyed
/// by session id because `LiveSession` has no field for it; every session construction rewrites
/// its entry, so an id that is reused never keeps an old grant.
pub(super) static SESSION_CONFIG_GRANTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<String>>,
> = std::sync::LazyLock::new(Default::default);

/// Record (or clear) the config-layer grant of `session_id`.
pub fn set_session_config_grant(session_id: &str, granted: bool) {
    let mut grants = SESSION_CONFIG_GRANTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if granted {
        grants.insert(session_id.to_string());
    } else {
        grants.remove(session_id);
    }
}

/// Whether `session_id` carries the config-layer grant (read by sub-agent spawn).
pub fn session_config_granted(session_id: &str) -> bool {
    SESSION_CONFIG_GRANTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(session_id)
}

/// Whether a per-session `trustWorkspace` grant may apply to `workspace_root`: the project must
/// bind (`Inside`, as `session_workspace_trust` requires) and its canonical root may be neither the
/// filesystem root nor the home directory, so one request cannot trust every project under it.
/// Both spellings are compared as `workspace_trust_key` normalises them (the key every trust
/// reader uses), the raw root and its canonical form.
pub fn trust_grant_allowed(workspace_root: &str) -> bool {
    let binding = crate::project_binding::ProjectBinding::bind(workspace_root);
    if !matches!(
        binding.evaluate(workspace_root),
        crate::project_binding::NavigationOutcome::Inside
    ) {
        return false;
    }
    let Some(canonical) = binding.canonical_root() else {
        return false;
    };
    if canonical.parent().is_none() {
        return false;
    }
    let mut home_keys: Vec<String> = Vec::new();
    if let Some(home) = rightkit_agent_config::os_home_dir() {
        home_keys.push(rightkit_agent_config::workspace_trust_key(
            &home.to_string_lossy(),
        ));
        if let Ok(canonical_home) = std::fs::canonicalize(&home) {
            home_keys.push(rightkit_agent_config::workspace_trust_key(
                &canonical_home.to_string_lossy(),
            ));
        }
    }
    let root_keys = [
        rightkit_agent_config::workspace_trust_key(binding.raw_root()),
        rightkit_agent_config::workspace_trust_key(&canonical.to_string_lossy()),
    ];
    !root_keys.iter().any(|key| home_keys.contains(key))
}

/// `load_workspace_config_with_env` for a session that may carry the config-layer grant: the
/// workspace layer loads whole when `granted`, otherwise exactly as the ungranted loader does.
pub fn load_workspace_config_granted(
    workspace: &std::path::Path,
    granted: bool,
) -> rightkit_agent_config::HostConfig {
    let loader = rightkit_agent_config::ConfigLoader::new();
    let base = loader.load_files_for_workspace_granted(workspace, granted);
    let env_vars: std::collections::HashMap<String, String> = std::env::vars().collect();
    loader.apply_env(base, &env_vars)
}

/// Anything that owns a sub-agent [`RunBudgetLedger`] (a live parent session
/// in production, a bare ledger in tests).
pub(crate) trait HoldsRunBudget: Send + Sync + 'static {
    fn run_budget(&self) -> &tokio::sync::Mutex<RunBudgetLedger>;
}

impl HoldsRunBudget for LiveSession {
    fn run_budget(&self) -> &tokio::sync::Mutex<RunBudgetLedger> {
        &self.run_budget
    }
}

impl HoldsRunBudget for tokio::sync::Mutex<RunBudgetLedger> {
    fn run_budget(&self) -> &tokio::sync::Mutex<RunBudgetLedger> {
        self
    }
}

pub(super) enum BudgetSlotState {
    /// Admitted, child not registered yet: dropping rolls the admission back
    /// (both counters), as if `try_admit` never ran.
    Admitted,
    /// Child session registered: dropping releases the concurrent slot once
    /// (the cumulative count holds) and interrupts the child so a caller's
    /// shorter `tokio::time::timeout` cannot leave it running.
    Registered {
        child_id: String,
        interrupt: Option<tokio::sync::watch::Sender<bool>>,
    },
    Released,
}

/// RAII owner of one admitted sub-agent budget slot (audit 2026-11-05
/// orchestration H1). Every exit from the spawn future after `try_admit` —
/// an early `?`, the `!sent` branch, or the future being dropped mid-wait by a
/// caller's timeout — releases the slot through `Drop`. Explicit paths that
/// already rolled back under the ledger lock call [`Self::disarm`].
pub(crate) struct SubagentBudgetSlot<P: HoldsRunBudget> {
    pub(super) owner: std::sync::Arc<P>,
    pub(super) state: BudgetSlotState,
    /// Writes the ledger's cumulative count back to the persisted
    /// `run_budget` row after a drop-path rollback (PR 459 follow-up), so a
    /// restart does not restore a count that includes a spawn that never ran.
    pub(super) persist: Option<RunBudgetPersist>,
}

/// Persists a parent's cumulative sub-agent count (`upsert_run_budget`).
pub(crate) type RunBudgetPersist = std::sync::Arc<
    dyn Fn(u32) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync,
>;

/// The production persister: `upsert_run_budget(parent_id, cumulative)`.
pub(crate) fn storage_run_budget_persist(
    storage: crate::api::SharedStorage,
    parent_id: String,
) -> RunBudgetPersist {
    std::sync::Arc::new(move |cumulative| {
        let storage = storage.clone();
        let parent_id = parent_id.clone();
        Box::pin(async move {
            if let Err(error) = storage
                .lock()
                .await
                .upsert_run_budget(&parent_id, cumulative)
            {
                tracing::warn!(
                    session_id = %parent_id,
                    %error,
                    "failed to persist sub-agent budget rollback"
                );
            }
        })
    })
}

impl<P: HoldsRunBudget> SubagentBudgetSlot<P> {
    /// Wrap a slot that `try_admit` just returned `Admit` for.
    pub fn admitted(owner: std::sync::Arc<P>) -> Self {
        Self {
            owner,
            state: BudgetSlotState::Admitted,
            persist: None,
        }
    }

    /// Persist the cumulative count whenever a drop or `complete` rolls an
    /// admission back.
    pub(crate) fn with_persistence(mut self, persist: RunBudgetPersist) -> Self {
        self.persist = Some(persist);
        self
    }

    /// The caller released the slot itself (under the ledger lock).
    pub fn disarm(&mut self) {
        self.state = BudgetSlotState::Released;
    }

    /// The child session now exists; from here a drop releases its slot
    /// exactly once and interrupts it.
    pub fn registered(
        &mut self,
        child_id: &str,
        interrupt: Option<tokio::sync::watch::Sender<bool>>,
    ) {
        if matches!(self.state, BudgetSlotState::Released) {
            return;
        }
        self.state = BudgetSlotState::Registered {
            child_id: child_id.to_string(),
            interrupt,
        };
    }

    /// Normal completion: release the slot (cumulative holds) without
    /// interrupting the child, which has already settled.
    pub async fn complete(&mut self) {
        // Take the state only once the lock is held, so a drop while waiting
        // for the lock still releases through `Drop`.
        let owner = self.owner.clone();
        let mut ledger = owner.run_budget().lock().await;
        let state = std::mem::replace(&mut self.state, BudgetSlotState::Released);
        if apply_slot_release(&mut ledger, state) {
            if let Some(persist) = self.persist.as_ref() {
                // Persist under the ledger lock, as the explicit rollback
                // paths do, so a racing admission cannot be overwritten.
                persist(ledger.cumulative_used()).await;
            }
        }
    }
}

/// Apply a release; returns `true` when it rolled back the cumulative count
/// (an admission that never registered a child), which must be persisted.
/// The slot's `mem::replace` to `Released` is the only guard against a double
/// release (the ledger's per-child `released` set was removed in wave 2).
pub(super) fn apply_slot_release(ledger: &mut RunBudgetLedger, state: BudgetSlotState) -> bool {
    match state {
        BudgetSlotState::Admitted => {
            ledger.rollback_after_admit();
            SUBAGENT_SLOT_FREED.notify_waiters();
            true
        }
        BudgetSlotState::Registered { .. } => {
            ledger.mark(crate::api::SubagentLifecycleMark::Completed);
            SUBAGENT_SLOT_FREED.notify_waiters();
            false
        }
        BudgetSlotState::Released => false,
    }
}

impl<P: HoldsRunBudget> Drop for SubagentBudgetSlot<P> {
    fn drop(&mut self) {
        let state = std::mem::replace(&mut self.state, BudgetSlotState::Released);
        if matches!(state, BudgetSlotState::Released) {
            return;
        }
        // Interrupt first, independent of the ledger lock.
        let state = match state {
            BudgetSlotState::Registered {
                child_id,
                interrupt,
            } => {
                if let Some(tx) = interrupt.as_ref() {
                    let _ = tx.send(true);
                }
                BudgetSlotState::Registered {
                    child_id,
                    interrupt: None,
                }
            }
            other => other,
        };
        // A rollback that must be persisted cannot finish synchronously (the
        // storage write is async), so it takes the deferred path below.
        let persist = match state {
            BudgetSlotState::Admitted => self.persist.take(),
            _ => None,
        };
        if persist.is_none() {
            if let Ok(mut ledger) = self.owner.run_budget().try_lock() {
                apply_slot_release(&mut ledger, state);
                return;
            }
        }
        let owner = self.owner.clone();
        let release = async move {
            let mut ledger = owner.run_budget().lock().await;
            if apply_slot_release(&mut ledger, state) {
                if let Some(persist) = persist {
                    persist(ledger.cumulative_used()).await;
                }
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(release);
            }
            Err(_) => match tokio::runtime::Builder::new_current_thread().build() {
                Ok(runtime) => runtime.block_on(release),
                Err(error) => {
                    tracing::warn!(%error, "sub-agent budget slot release could not run");
                }
            },
        }
    }
}

/// How long a sub-agent gets to stop after an interrupt before its budget slot
/// is released regardless (round 2 M5). Bounded so a child that ignores the
/// interrupt cannot hold the parent's slot forever.
pub(super) const SUBAGENT_STOP_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

/// Interrupt a child and wait until its engine turn is no longer active, or
/// `grace` passes. Returns whether the turn ended in time.
pub(super) async fn interrupt_and_await_idle(
    interrupt: Option<&tokio::sync::watch::Sender<bool>>,
    turn: &rightkit_agent_daemon::LiveTurnHandle,
    grace: std::time::Duration,
) -> bool {
    if let Some(tx) = interrupt {
        let _ = tx.send(true);
    }
    let deadline = tokio::time::Instant::now() + grace;
    while turn.is_active() {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    true
}

pub(super) static SUBAGENT_ID_SEQUENCE: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Eight random hex characters from a fresh v7 UUID (its last, random, group).
pub(crate) fn unique_id_tail() -> String {
    let id = rightkit_agent_engine_protocol::uuid_v7();
    id[id.len().saturating_sub(8)..].to_string()
}

/// An artifact id: sortable by time, unique across processes (the row is a global primary key
/// written with INSERT OR REPLACE).
pub(crate) fn next_artifact_id() -> String {
    format!("art-{}-{}", now_millis(), unique_id_tail())
}

pub(crate) fn next_subagent_id() -> String {
    let sequence = SUBAGENT_ID_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // The random tail keeps two processes on one account, and this generator and the tool's own
    // (`child_session_id_for_visible_spawn`), from ever minting the same id: the session row is
    // written with INSERT OR REPLACE, so a collision would overwrite another agent's row.
    format!("sub-{}-{sequence}-{}", now_millis(), unique_id_tail())
}

/// Maximum sub-agent nesting depth. A sub-agent spawned directly by a root
/// session counts as one live ancestor; spawning is refused once the parent's
/// chain already reaches this many live ancestors — a backstop against runaway
/// recursive fan-out (a sub-agent that re-spawns itself without bound). Mirrors
/// Claude Code's 5-level background cap.
/// ponytail: const, not a setting — promote to DaemonSettings only if tuning is needed.
pub(crate) const MAX_SUBAGENT_DEPTH: usize = 5;

/// Count live ancestors of `session_id` inclusive by walking parent links.
/// Stops at `MAX_SUBAGENT_DEPTH + 1` so a corrupt parent cycle can't spin forever.
pub(crate) fn subagent_chain_depth(state: &DaemonState, session_id: &str) -> usize {
    let mut depth = 0;
    let mut current = Some(session_id.to_string());
    while let Some(id) = current {
        let Some(session) = state.get_session(&id) else {
            break;
        };
        depth += 1;
        if depth > MAX_SUBAGENT_DEPTH {
            break;
        }
        current = session.parent_session_id.clone();
    }
    depth
}

/// Depth backstop: refuse to spawn deeper than [`MAX_SUBAGENT_DEPTH`] so a
/// sub-agent that re-spawns itself cannot build an unbounded chain. The
/// per-agent wall-clock ceiling bounds runtime; this bounds nesting.
pub(super) fn check_subagent_depth(state: &DaemonState, parent_id: &str) -> Result<(), String> {
    if subagent_chain_depth(state, parent_id) >= MAX_SUBAGENT_DEPTH {
        return Err(format!(
            "sub-agent nesting limit reached ({MAX_SUBAGENT_DEPTH} levels) — refusing to spawn deeper from {parent_id}"
        ));
    }
    Ok(())
}

/// Per-role spawn limit: a parent whose role has `spawnable-roles` in
/// `[orchestration.agents.<role>]` may spawn only those roles. A root session (no role) and a role
/// with no list are unrestricted here.
/// A role's `toolset` that names no profile would leave the sub-agent with no tool to work with,
/// and its answer would look like any other: refuse the spawn and say which names exist.
pub(crate) fn check_role_toolset(
    config: &rightkit_agent_config::HostConfig,
    role: &str,
) -> Result<(), String> {
    let Some(toolset) = config
        .orchestration
        .agents
        .get(role)
        .map(|agent| agent.toolset.trim())
        .filter(|toolset| !toolset.is_empty())
    else {
        return Ok(());
    };
    let profiles = crate::api_toolsets::toolset_profiles_for_config(config);
    if profiles.iter().any(|profile| profile.id == toolset) {
        return Ok(());
    }
    let known: Vec<&str> = profiles.iter().map(|profile| profile.id.as_str()).collect();
    Err(format!(
        "role '{role}' has toolset '{toolset}', which is not a known profile — refusing to spawn. \
         Known: {}",
        known.join(", ")
    ))
}

pub(super) fn check_spawnable_roles(parent: &LiveSession, role: &str) -> Result<(), String> {
    let Some(parent_role) = parent.role.as_deref() else {
        return Ok(());
    };
    let config = load_workspace_config_granted(
        std::path::Path::new(parent.workspace_root.trim()),
        session_config_granted(&parent.id),
    );
    let Some(allowed) = config
        .orchestration
        .agents
        .get(parent_role)
        .map(|agent| &agent.spawnable_roles)
        .filter(|roles| !roles.is_empty())
    else {
        return Ok(());
    };
    if allowed
        .iter()
        .any(|allowed_role| allowed_role.trim() == role)
    {
        return Ok(());
    }
    Err(format!(
        "role '{parent_role}' may spawn only {} (spawnable-roles); '{role}' is not one of them",
        allowed.join(", ")
    ))
}

/// R13 (CR-42/43) tier ceiling: a bounded parent (one whose role is
/// registered) may not spawn a child registered at a higher escalation tier,
/// and an unregistered child role fails closed. A root or custom-role parent
/// is not tier-restricted.
pub(super) fn check_subagent_tier(
    state: &DaemonState,
    parent: &LiveSession,
    role: &str,
    task_id: &str,
    task_text: &str,
    options: &rightkit_agent_coding_tools::SubagentSpawnOptions,
) -> Result<(), String> {
    let Some(parent_role) = parent.role.clone() else {
        return Ok(());
    };
    let Some(parent_descriptor) = state.agent_registry.get(&parent_role) else {
        return Ok(());
    };
    let Some(child_descriptor) = state.agent_registry.get(role) else {
        return Err(format!(
            "sub-agent role '{role}' is not registered, so its escalation tier \
             cannot be checked against spawning agent '{parent_role}'s ceiling \
             — refusing to spawn"
        ));
    };
    let profile = Profile::new(parent_descriptor.escalation_tier, 3);
    let task = native_spawn_task_spec(
        task_id.to_string(),
        task_text.to_string(),
        options,
        child_descriptor.escalation_tier,
    );
    if let Err(violation) = resolve_invocation(&task, &profile) {
        return Err(format!(
            "sub-agent role '{role}' (tier {}) exceeds spawning agent \
             '{parent_role}'s tier ceiling: {violation}",
            child_descriptor.escalation_tier
        ));
    }
    Ok(())
}

/// Serialises sub-agent admissions daemon-wide so the run-tree concurrency cap
/// is exact (round 2 L2). Held only for the admission itself, never while a
/// child runs.
pub(super) static SUBAGENT_ADMISSION_GATE: tokio::sync::Mutex<()> =
    tokio::sync::Mutex::const_new(());

/// Woken (under the ledger lock) whenever a sub-agent budget slot is released
/// or an admission is rolled back, so queued over-cap spawns re-run admission.
pub(super) static SUBAGENT_SLOT_FREED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Longest a spawn waits for a concurrent slot before the refusal returns.
/// Only a spawn with `SubagentSpawnOptions::queue_when_full` (the spawn tool's
/// background path, which runs in a detached task and so parks no turn, and a
/// child that can only read) waits; any other blocking spawn is refused at once (zero wait) because its caller's turn
/// would otherwise sit parked behind the cap (issue 481).
pub(super) const SUBAGENT_BACKGROUND_QUEUE_MAX_WAIT: std::time::Duration =
    std::time::Duration::from_secs(30 * 60);

/// Resolves when the parent session is interrupted (its turn cancelled),
/// including one already interrupted when the wait starts (the same reading
/// `DaemonState::session_cancelling` uses). Pends forever for a parent without
/// an interrupt channel.
pub(super) async fn wait_parent_interrupt(parent: &LiveSession) {
    let Some(tx) = parent.interrupt_tx.as_ref() else {
        return std::future::pending().await;
    };
    let mut rx = tx.subscribe();
    if *rx.borrow_and_update() {
        return;
    }
    loop {
        if rx.changed().await.is_err() {
            return std::future::pending().await;
        }
        let interrupted = *rx.borrow();
        if interrupted {
            return;
        }
    }
}

/// Lane C3 (task 2): per-run sub-agent budget gate. Consults the parent's
/// `RunBudgetLedger` after the depth backstop and refuses concurrent
/// overloads and cumulative exhaustion. Admission advances both counters;
/// from `Admit` on the returned slot owns them, so every exit (an early `?`,
/// a failed send, or the spawn future being dropped by a caller's shorter
/// timeout) releases it through `Drop`, persisting any rollback.
pub(super) async fn admit_subagent_budget(
    state: &DaemonState,
    parent: &std::sync::Arc<LiveSession>,
    parent_id: &str,
    role: &str,
    queue_when_full: bool,
) -> Result<SubagentBudgetSlot<LiveSession>, String> {
    // A background or read-only spawn (`queue_when_full`) over the per-session concurrent
    // cap waits for a free slot (up to `SUBAGENT_BACKGROUND_QUEUE_MAX_WAIT`)
    // instead of being refused; each wake re-runs the whole admission.
    // Other blocking spawns, and the cumulative and run-tree caps, fail at once.
    let wait = if queue_when_full {
        SUBAGENT_BACKGROUND_QUEUE_MAX_WAIT
    } else {
        std::time::Duration::ZERO
    };
    let deadline = tokio::time::Instant::now() + wait;
    let mut queued_logged = false;
    loop {
        if let Some(slot) =
            admit_subagent_budget_once(state, parent, parent_id, role, deadline, &mut queued_logged)
                .await?
        {
            return Ok(slot);
        }
    }
}

/// One admission attempt. `Ok(None)` means the concurrent cap was full and a
/// slot has since been released (or the wait was spuriously woken): retry.
pub(super) async fn admit_subagent_budget_once(
    state: &DaemonState,
    parent: &std::sync::Arc<LiveSession>,
    parent_id: &str,
    role: &str,
    deadline: tokio::time::Instant,
    queued_logged: &mut bool,
) -> Result<Option<SubagentBudgetSlot<LiveSession>>, String> {
    let effective_budget = effective_run_budget(state, parent_id);
    // Each session keeps its own ledger, so without this a spawn-capable
    // child (e.g. `auditor`) could fan out geometrically: every level gets a
    // fresh `concurrent_max`. Bound the whole run tree's concurrency too
    // (audit 2026-11-05 orchestration M6). Checked before the parent's ledger
    // is locked, so no two ledger locks are ever held at once.
    //
    // Round 2 L2: the tree sum and the parent's admission below are one
    // check-then-act, so concurrent spawns from sibling parents could each see
    // `cap - 1` and all admit. Admissions are serialised through one gate held
    // until `try_admit` has counted this child. Only admission takes the gate,
    // and it is taken before any ledger or storage lock, so the existing
    // ledger-then-storage order is unchanged and no cycle is possible.
    let _admission_gate = SUBAGENT_ADMISSION_GATE.lock().await;
    check_run_tree_capacity(state, parent_id, role).await?;
    let persisted_cumulative = if let Some(storage) = state.storage.as_ref() {
        storage
            .lock()
            .await
            .restore_run_budget(parent_id)
            .map_err(|error| {
                format!("failed to restore sub-agent budget for {parent_id}: {error}")
            })?
    } else {
        None
    };
    let mut ledger = parent.run_budget.lock().await;
    ledger.configure(effective_budget, persisted_cumulative);
    match ledger.try_admit() {
        BudgetDecision::Admit => {}
        BudgetDecision::RefuseConcurrent {
            concurrent_limit,
            concurrent_in_flight,
            cumulative_limit,
            cumulative_used,
        } => {
            let refusal = format!(
                "sub-agent concurrent budget exhausted (limit {concurrent_limit}, in-flight {concurrent_in_flight}, cumulative {cumulative_used}/{cumulative_limit}) — refusing to spawn {role} from {parent_id}"
            );
            if tokio::time::Instant::now() >= deadline {
                return Err(refusal);
            }
            // Queue instead of refusing: register for the next slot release
            // while the ledger lock is still held (every release notifies under
            // that lock, so no wakeup can be lost), then free the gate and the
            // ledger and wait. The caller re-runs the full admission.
            let freed = SUBAGENT_SLOT_FREED.notified();
            tokio::pin!(freed);
            let _ = freed.as_mut().enable();
            drop(ledger);
            drop(_admission_gate);
            if !*queued_logged {
                *queued_logged = true;
                tracing::info!(
                    parent_id,
                    role,
                    concurrent_limit,
                    concurrent_in_flight,
                    "sub-agent spawn queued until a concurrent slot frees"
                );
            }
            tokio::select! {
                _ = &mut freed => {}
                _ = tokio::time::sleep_until(deadline) => return Err(refusal),
                _ = wait_parent_interrupt(parent) => {
                    // Deleting, archiving, killing or rebinding a session removes it from
                    // the live map and also sets its interrupt flag, so the flag is the one
                    // wake-up for both. Only the map tells the two apart.
                    let ended = state
                        .get_session(parent_id)
                        .is_none_or(|live| !std::sync::Arc::ptr_eq(&live, parent));
                    return Err(if ended {
                        "sub-agent spawn cancelled while queued: parent session ended".to_string()
                    } else {
                        format!(
                            "sub-agent spawn cancelled while queued: parent {parent_id} was interrupted (role {role})"
                        )
                    })
                }
            }
            return Ok(None);
        }
        BudgetDecision::RefuseCumulative {
            concurrent_limit,
            concurrent_in_flight,
            cumulative_limit,
            cumulative_used,
        } => {
            return Err(format!(
                "sub-agent cumulative budget exhausted (used {cumulative_used}/{cumulative_limit}, running {concurrent_in_flight}/{concurrent_limit}) — no more sub-agents can start in this session; refusing to spawn {role} from {parent_id}"
            ));
        }
    }
    let mut slot = SubagentBudgetSlot::admitted(parent.clone());
    if let Some(storage) = state.storage.as_ref() {
        slot = slot.with_persistence(storage_run_budget_persist(
            storage.clone(),
            parent_id.to_string(),
        ));
        if let Err(error) = storage
            .lock()
            .await
            .upsert_run_budget(parent_id, ledger.cumulative_used())
        {
            ledger.rollback_after_admit();
            slot.disarm();
            SUBAGENT_SLOT_FREED.notify_waiters();
            return Err(format!(
                "failed to persist sub-agent budget admission for {parent_id}: {error}"
            ));
        }
    }
    Ok(Some(slot))
}

/// The root session of `session_id`'s sub-agent tree, found through
/// `parent_of`. Bounded like [`subagent_chain_depth`] so a corrupt parent
/// cycle cannot spin.
pub(super) fn subagent_tree_root_with(
    session_id: &str,
    parent_of: impl Fn(&str) -> Option<String>,
) -> String {
    let mut current = session_id.to_string();
    for _ in 0..=MAX_SUBAGENT_DEPTH {
        match parent_of(&current) {
            Some(parent) => current = parent,
            None => break,
        }
    }
    current
}

/// Concurrency cap for a whole run tree: the root's per-session cap times the
/// nesting limit. Linear in depth, where per-session ledgers alone allow
/// `concurrent_max ^ depth`.
pub(super) fn run_tree_concurrent_cap(root_concurrent_max: u32) -> u32 {
    root_concurrent_max.saturating_mul(MAX_SUBAGENT_DEPTH as u32)
}

pub(super) fn run_tree_capacity_verdict(
    tree_in_flight: u32,
    cap: u32,
    root_id: &str,
    role: &str,
    parent_id: &str,
) -> Result<(), String> {
    if tree_in_flight >= cap {
        return Err(format!(
            "sub-agent run-tree concurrent budget exhausted (limit {cap}, in-flight {tree_in_flight} under root {root_id}) — refusing to spawn {role} from {parent_id}"
        ));
    }
    Ok(())
}

pub(super) async fn check_run_tree_capacity(
    state: &DaemonState,
    parent_id: &str,
    role: &str,
) -> Result<(), String> {
    let parent_of = |id: &str| {
        state
            .get_session(id)
            .and_then(|session| session.parent_session_id.clone())
    };
    let root_id = subagent_tree_root_with(parent_id, parent_of);
    let sessions: Vec<std::sync::Arc<LiveSession>> = lock_recover(&state.sessions, "sessions")
        .values()
        .cloned()
        .collect();
    let mut tree_in_flight: u32 = 0;
    for session in sessions {
        if subagent_tree_root_with(&session.id, parent_of) != root_id {
            continue;
        }
        let in_flight = session.run_budget.lock().await.concurrent_in_flight();
        tree_in_flight = tree_in_flight.saturating_add(in_flight);
    }
    let cap = run_tree_concurrent_cap(effective_run_budget(state, &root_id).concurrent_max);
    run_tree_capacity_verdict(tree_in_flight, cap, &root_id, role, parent_id)
}

/// A short, human-readable title for a sub-agent's task.
///
/// Handoff briefs are markdown, so taking the first 60 raw characters produced
/// agent cards reading `## Handoff Brief\n\n### Goal\nRun the wh` — heading
/// syntax, a mid-word cut, and none of the actual task. Skip heading and label
/// lines, take the first real sentence, and cut on a word boundary.
pub(super) fn handoff_task_title(task_text: &str) -> String {
    const MAX: usize = 60;
    let first_line = task_text
        .lines()
        .map(str::trim)
        .find(|line| {
            !line.is_empty()
                && !line.starts_with('#')
                && !line.starts_with("**")
                && !line.starts_with('-')
                && !line.starts_with('>')
        })
        .unwrap_or_else(|| task_text.trim());

    if first_line.chars().count() <= MAX {
        return first_line.to_string();
    }
    // Cut on the last word boundary that fits, so titles never end mid-word.
    let head: String = first_line.chars().take(MAX).collect();
    let trimmed = match head.rsplit_once(' ') {
        Some((left, _)) if left.chars().count() >= MAX / 2 => left,
        _ => head.as_str(),
    };
    format!("{}…", trimmed.trim_end_matches(['.', ',', ';', ':']))
}

pub(super) fn ensure_parent_agent_roster(
    parent: &LiveSession,
    sub_session_id: &str,
    role: &str,
    model: &str,
    provider: Option<&str>,
) {
    lock_recover(&parent.agent_roster, "session.agent_roster").ensure(
        sub_session_id,
        role,
        model,
        provider,
    );
}

pub(super) fn record_parent_agent_usage(
    parent: &LiveSession,
    sub_session_id: &str,
    prompt_tokens: i32,
    completion_tokens: i32,
    cache_read_tokens: i32,
    cost_usd: Option<f64>,
) {
    lock_recover(&parent.agent_roster, "session.agent_roster").record_usage(
        sub_session_id,
        prompt_tokens.max(0) as u64,
        completion_tokens.max(0) as u64,
        cache_read_tokens.max(0) as u64,
        cost_usd,
    );
}

pub(super) fn record_parent_agent_tool(
    parent: &LiveSession,
    sub_session_id: &str,
    tool_name: &str,
) {
    lock_recover(&parent.agent_roster, "session.agent_roster")
        .record_tool(sub_session_id, tool_name);
}

pub(super) fn set_parent_agent_status(parent: &LiveSession, sub_session_id: &str, status: &str) {
    lock_recover(&parent.agent_roster, "session.agent_roster").set_status(sub_session_id, status);
}

pub(super) fn mirror_to_ancestor_rosters(
    state: &DaemonState,
    parent_id: &str,
    apply: impl Fn(&mut crate::agent_roster::AgentRoster),
) {
    for ancestor in state.live_ancestors_of(parent_id) {
        {
            let mut roster = lock_recover(&ancestor.agent_roster, "session.agent_roster");
            apply(&mut roster);
        }
        publish_agent_roster(&ancestor);
    }
}

/// Paths a sub-agent's file-writing tool call names (`write_file`, `edit_file`, `multi_edit`
/// by `path`; `apply_patch` by the `*** Update File:` / `*** Add File:` / `*** Delete File:`
/// headers of its `patch`), for the typed sub-agent result.
pub(super) fn collect_subagent_touched_paths(
    tool_name: &str,
    arguments_json: &str,
    out: &mut std::collections::BTreeSet<String>,
) {
    if !matches!(
        tool_name,
        "write_file" | "edit_file" | "multi_edit" | "apply_patch"
    ) {
        return;
    }
    let Ok(args) = serde_json::from_str::<serde_json::Value>(arguments_json) else {
        return;
    };
    if tool_name == "apply_patch" {
        let Some(patch) = args["patch"].as_str().or_else(|| args["input"].as_str()) else {
            return;
        };
        for line in patch.lines() {
            for header in ["*** Update File: ", "*** Add File: ", "*** Delete File: "] {
                if let Some(path) = line.strip_prefix(header) {
                    let path = path.trim();
                    if !path.is_empty() {
                        out.insert(path.to_string());
                    }
                }
            }
        }
    } else if let Some(path) = args["path"].as_str() {
        if !path.trim().is_empty() {
            out.insert(path.to_string());
        }
    }
}

/// Whether a child may write to the workspace: false when its own toolset (role configuration
/// or role pack) is a read-only profile, or its allowed tools hold no mutating tool.
pub(super) fn subagent_may_write(
    role: &str,
    options: &rightkit_agent_coding_tools::SubagentSpawnOptions,
    config: &rightkit_agent_config::HostConfig,
    pack_toolset: Option<String>,
) -> bool {
    let configured = config
        .orchestration
        .agents
        .get(role)
        .map(|agent| agent.toolset.trim().to_string())
        .filter(|toolset| !toolset.is_empty());
    let from_pack = pack_toolset.map(|toolset| {
        crate::api_toolsets::role_pack_toolset_profile(&toolset)
            .map(str::to_string)
            .unwrap_or(toolset)
    });
    for name in [configured, from_pack].into_iter().flatten() {
        if let Ok(profile) =
            rightkit_agent_server_session::defaults::resolve_toolset_profile_with_config(
                &name, config,
            )
        {
            if profile.read_only {
                return false;
            }
        }
    }
    if !options.allowed_tools.is_empty() {
        let mutating = crate::api_toolsets::builtin_toolset_profiles()
            .into_iter()
            .find(|profile| profile.id == "reader")
            .map(|profile| profile.disallowed_tools);
        if let Some(mutating) = mutating {
            if !options
                .allowed_tools
                .iter()
                .any(|tool| mutating.contains(tool))
            {
                return false;
            }
        }
    }
    true
}

/// Leads the result of a sub-agent that ran out of turns before it finished.
pub(crate) const SUBAGENT_TURN_LIMIT_NOTE: &str = "[This sub-agent ran out of turns before it finished. What follows is its own summary of the work so far, not a completed result.]";

/// Fold one child event into its completion state. An assistant message only
/// records the latest content (it is interim: steer, tool turns and summaries
/// also emit them); only the typed terminal `SessionTurnFinished` status
/// settles the child. Returns `None` while the child is still running.
pub(super) fn settle_subagent_event(
    event: &ProtocolEvent,
    last_content: &mut String,
) -> Option<Result<String, String>> {
    match event {
        ProtocolEvent::AssistantMessageCompleted {
            message: rightkit_agent_engine_protocol::TranscriptMessage::Assistant { content, .. },
            ..
        } => {
            *last_content = content.clone();
            None
        }
        // ORCH-04: a child that spent its turn budget ends `completed` with a summary. Mark the
        // text so the parent reads it as cut off, never as a finished result.
        ProtocolEvent::OrchestrationObservationRecorded { observation, .. }
            if observation.kind == rightkit_agent_engine_core::TURN_LIMIT_OBSERVATION_KIND =>
        {
            *last_content = format!("{SUBAGENT_TURN_LIMIT_NOTE}\n\n{last_content}");
            None
        }
        ProtocolEvent::SessionTurnFinished { status, .. } => Some(match status.as_str() {
            "completed" => Ok(std::mem::take(last_content)),
            "cancelled" => Err("sub-agent interrupted".to_string()),
            other => Err(format!("sub-agent turn {other}")),
        }),
        _ => None,
    }
}

/// Text published when a session's engine task dies by panic. The prefix is
/// the typed marker `subagent_error_kind` classifies as a failed child (never
/// a resource-limit cutoff).
pub(crate) fn engine_task_panic_failure(
    session_id: &str,
    seq: i64,
    join_error: &tokio::task::JoinError,
) -> Option<ProtocolEvent> {
    if !join_error.is_panic() {
        return None;
    }
    Some(ProtocolEvent::RunFailed {
        session_id: session_id.to_string(),
        seq,
        created_at: now_iso(),
        error: format!(
            "{}: {join_error}",
            crate::orchestrator::SUBAGENT_PANIC_PREFIX
        ),
        kind: "other".to_string(),
        hint: String::new(),
    })
}

/// Persist session status `failed` (so `terminal_status` and restart-safe
/// readers see the child as failed, never pending or completed).
pub(crate) async fn persist_session_failed(storage: &crate::api::SharedStorage, session_id: &str) {
    if let Err(error) = storage
        .lock()
        .await
        .update_session_status(session_id, "failed", &now_iso())
    {
        tracing::error!(session_id = %session_id, error = %error, "failed to persist failed status after engine task panic");
    }
}

/// Like [`supervise_session_engine_task`], and when `storage` is supplied also
/// persists session status `failed` on panic, before the typed `RunFailed` is
/// published, so no observer can see the failure event with a stale status.
pub(crate) fn supervise_session_engine_task_persisting(
    handle: tokio::task::JoinHandle<()>,
    conduit: std::sync::Arc<rightkit_agent_engine_core::conduit::Conduit>,
    session_id: String,
    storage: Option<crate::api::SharedStorage>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if let Err(error) = handle.await {
            let seq = conduit.next_seq();
            if let Some(event) = engine_task_panic_failure(&session_id, seq, &error) {
                tracing::error!(session_id = %session_id, error = %error, "session engine task panicked");
                if let Some(storage) = storage.as_ref() {
                    persist_session_failed(storage, &session_id).await;
                }
                conduit.publish(event);
            }
        }
        // This may be the last owner of the conduit. What the engine published last is broadcast only
        // once it is stored, so hold the conduit until then.
        let _ = conduit
            .durable_settled(std::time::Duration::from_secs(5))
            .await;
    })
}

/// Run the configured `SubagentStart` hooks for a child session that is about
/// to receive its task (tools rule 58). Returns the hook errors, which are
/// logged and never block the child.
pub(crate) async fn run_subagent_start_hooks(
    bus: &rightkit_hooks::agent_hooks::HookBus,
    sub_id: &str,
    role: &str,
) -> Vec<String> {
    let report = bus
        .run_event_hooks(
            "SubagentStart",
            sub_id,
            Some(role),
            None,
            &[("RIGHTKIT_HOOK_ROLE", role.to_string())],
        )
        .await;
    for error in &report.errors {
        tracing::warn!(session_id = %sub_id, %error, "SubagentStart hook error (non-blocking)");
    }
    report.errors
}

pub(crate) fn subagent_wall_clock_ceiling(state: &DaemonState) -> std::time::Duration {
    std::time::Duration::from_secs(
        (lock_recover(&state.settings, "settings").max_wall_clock_minutes as u64).max(1) * 60,
    )
}

/// Compute the effective run sub-agent budget for a parent session.
///
/// Source of truth:
/// - `max_workers` from `DaemonSettingsStore` (config.toml `budget.max_workers`)
/// - The team preset's `max_workers` if the goal mentions the team name.
///
/// Returns a [`RunSubagentBudget`] whose `concurrent_max` is `effective_max_workers`
/// and whose `cumulative_max` is 4× that value (the conservative lifetime
/// multiplier the bin has used since the per-run budget was introduced).
pub(crate) fn effective_run_budget(state: &DaemonState, parent_id: &str) -> RunSubagentBudget {
    let configured = lock_recover(&state.settings, "settings").max_workers as usize;
    // Look up the parent session's goal text to see if a team preset applies.
    let team_preset = state.get_session(parent_id).and_then(|parent| {
        let goal = lock_recover(&parent.goal, "session.goal").clone();
        goal.and_then(|goal_text| {
            // Also picks up teams another process saved since this one read the file.
            crate::api_stores::refresh_team_store(&state.team_store_path, &state.live_teams);
            let teams = lock_recover(&state.live_teams, "live_teams").clone();
            let snapshot: Vec<rightkit_agent_coding_tools::TeamDefinition> = teams
                .values()
                .filter_map(|team| team.max_workers.map(|_| team.clone()))
                .collect();
            crate::orchestrator::find_team_preset_for_goal(&goal_text, &snapshot)
        })
    });
    let concurrent = effective_max_workers(configured, team_preset.as_ref()).max(1) as u32;
    run_budget_from_concurrent(concurrent)
}

/// The run budget for a concurrent cap: cumulative is 4x concurrent.
pub(super) fn run_budget_from_concurrent(concurrent: u32) -> RunSubagentBudget {
    let cumulative = concurrent.saturating_mul(4).max(concurrent);
    RunSubagentBudget::default()
        .with_concurrent(concurrent)
        .with_cumulative(cumulative)
}

/// Per-LLM-response ceiling on worker-spawning tool calls for the engine
/// (`SessionEngineConfig::max_worker_tool_calls`; 0 = unlimited): the run's
/// cumulative sub-agent cap from the same budget the daemon ledger uses, not
/// the concurrent cap. The ledger (`admit_subagent_budget`) is the one
/// concurrency authority, so over-cap background spawns reach it and queue
/// instead of being dropped by the engine (issue 481).
pub(crate) fn engine_worker_call_cap(configured_max_workers: usize) -> usize {
    let concurrent = effective_max_workers(configured_max_workers, None).max(1) as u32;
    match run_budget_from_concurrent(concurrent).cumulative_max {
        u32::MAX => 0,
        cumulative => cumulative as usize,
    }
}

/// Expose the underlying `effective_max_workers` so the budget builder can
/// reuse the same `configured vs team.min(configured)` rule the conductor
/// task graph already uses.
pub(super) fn effective_max_workers(
    configured: usize,
    team: Option<&rightkit_agent_coding_tools::TeamDefinition>,
) -> usize {
    match (
        configured,
        team.and_then(|t| t.max_workers).map(|n| n as usize),
    ) {
        (0, Some(team_max)) => team_max,
        (configured, Some(team_max)) => configured.min(team_max).max(1),
        _ => configured,
    }
}

/// Provider for a split-mode model with no explicit provider-id: the one
/// `[provider-routes.*]` whose declared model matches, else the provider
/// derived from the model slug. When several routes declare the model, each
/// is a different account or key that would pay: the parent's own route wins
/// if it is one of them, and otherwise the spawn is refused with the routes
/// named, never settled by picking the first.
pub(super) fn split_provider_for_model(
    config: &rightkit_agent_config::HostConfig,
    model: &str,
    parent_provider: Option<&str>,
) -> Result<String, String> {
    let mut routes: Vec<&String> = config
        .provider_routes
        .iter()
        .filter(|(_, route)| route.model.trim().eq_ignore_ascii_case(model.trim()))
        .map(|(key, _)| key)
        .collect();
    routes.sort();
    match routes.as_slice() {
        [] => Ok(crate::model_policy::provider_id_for_model_slug(model).to_string()),
        [only] => Ok((*only).clone()),
        several => {
            if let Some(parent) = parent_provider
                .map(str::trim)
                .filter(|parent| several.iter().any(|key| key.as_str() == *parent))
            {
                return Ok(parent.to_string());
            }
            let names = several
                .iter()
                .map(|key| format!("'{key}'"))
                .collect::<Vec<_>>()
                .join(", ");
            Err(format!(
                "model '{}' is declared by more than one provider route ({names}), and each is a different \
                 account that would pay for this sub-agent; name the provider (provider-id, or \
                 `<provider>/<model>`) — refusing to spawn",
                model.trim()
            ))
        }
    }
}

pub(super) fn native_spawn_task_spec(
    task_id: String,
    payload: String,
    options: &rightkit_agent_coding_tools::SubagentSpawnOptions,
    requested_tier: u8,
) -> TaskSpec {
    let task = TaskSpec::new(task_id, payload).with_tier(requested_tier);
    match native_spawn_route(options) {
        Some((provider_id, model_id)) => task.with_model_override(provider_id, model_id),
        None => task,
    }
}

impl DaemonState {
    /// Root-controller handoffs fence new daemon intake until ownership has
    /// moved to a destination runtime.
    pub fn handoff_intake_is_fenced(&self, session_id: &str) -> bool {
        let _controller = &self.handoff_controller;
        rightkit_agent_coding_tools::handoff::HandoffController::is_in_flight(session_id)
    }
}

/// Out-slot for the typed `RunFailed.kind` a sub-agent failed with. The wire
/// kind travels beside the failure text so outcome classification uses the
/// type; it stays `None` for failures that carried no kind (spawn refusals,
/// wall-clock ceiling, conduit closure), which classify by their text.
pub(crate) type SubagentFailureKindSlot = std::sync::Arc<std::sync::Mutex<Option<String>>>;

impl rightkit_agent_coding_tools::SubagentSpawner for DaemonState {
    fn spawn(
        &self,
        role: &str,
        task: &str,
        parent_session_id: &str,
        options: rightkit_agent_coding_tools::SubagentSpawnOptions,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>> {
        self.spawn_with_failure_kind(
            role,
            task,
            parent_session_id,
            options,
            SubagentFailureKindSlot::default(),
        )
    }

    fn concurrent_cap(&self, parent_session_id: &str) -> Option<usize> {
        match effective_run_budget(self, parent_session_id).concurrent_max {
            u32::MAX => None,
            cap => Some(cap as usize),
        }
    }

    fn only_reads(&self, role: &str, parent_session_id: &str) -> bool {
        let Some(parent) = self.get_session(parent_session_id) else {
            return false;
        };
        let config = rightkit_agent_config::ConfigLoader::new().load_files_for_workspace_granted(
            std::path::Path::new(parent.workspace_root.trim()),
            session_config_granted(&parent.id),
        );
        config
            .orchestration
            .agents
            .get(role)
            .and_then(|agent| {
                rightkit_agent_server_session::defaults::resolve_toolset_profile_with_config(
                    agent.toolset.trim(),
                    &config,
                )
                .ok()
            })
            .is_some_and(|profile| profile.read_only)
    }
}
