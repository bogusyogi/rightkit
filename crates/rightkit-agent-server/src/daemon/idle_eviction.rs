//! Idle resource minimization (DL-010).
//!
//! Ported from prime-agent's `daemon-supervisor.ts` idle sweep.  The sweep
//! refreshes worker summaries before making a decision, passivates idle child
//! sessions, fences mutations while whole worker trees are rechecked, and
//! evicts only workers that remain eligible.  The timer is an unref-equivalent
//! Tokio task: it is not a blocking thread or a process-lifetime handle, and
//! dropping the controller cancels it.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::residency::{
    can_evict_worker, idle_eviction_sweep_interval, IdleEvictionMinutes, WorkerResidencySnapshot,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct DrainState {
    active_mutations: usize,
    fenced: bool,
}

/// Error returned when the existing mutation set does not drain in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MutationDrainTimeout;

impl std::fmt::Display for MutationDrainTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("timed out draining daemon mutations for idle eviction")
    }
}

impl std::error::Error for MutationDrainTimeout {}

/// Admission fence shared by mutating handlers and an idle sweep.
///
/// The sweep fences the gate, then waits for the admitted mutation count to
/// reach zero before it rechecks and evicts.
#[derive(Debug, Clone, Default)]
pub struct MutationDrainFence {
    state: Arc<(Mutex<DrainState>, Condvar)>,
}

impl MutationDrainFence {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fence new mutations and wait for admitted mutations to finish.
    pub fn try_begin_eviction(
        &self,
        timeout: Duration,
    ) -> Result<MutationDrainGuard, MutationDrainTimeout> {
        let (lock, condition) = &*self.state;
        let deadline = Instant::now() + timeout;
        let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.fenced = true;
        while state.active_mutations != 0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                state.fenced = false;
                condition.notify_all();
                return Err(MutationDrainTimeout);
            }
            let (next, wait) = condition
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
            if wait.timed_out() && state.active_mutations != 0 {
                state.fenced = false;
                condition.notify_all();
                return Err(MutationDrainTimeout);
            }
        }
        Ok(MutationDrainGuard {
            state: Arc::clone(&self.state),
        })
    }

    pub fn is_fenced(&self) -> bool {
        let (lock, _) = &*self.state;
        lock.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .fenced
    }

    pub fn active_mutations(&self) -> usize {
        let (lock, _) = &*self.state;
        lock.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .active_mutations
    }
}

/// Guard held while the caller performs the final whole-tree recheck and
/// eviction. Dropping it reopens mutation admission even on an error path.
pub struct MutationDrainGuard {
    state: Arc<(Mutex<DrainState>, Condvar)>,
}

impl Drop for MutationDrainGuard {
    fn drop(&mut self) {
        let (lock, condition) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.fenced = false;
        condition.notify_all();
    }
}

/// The mutation fence an idle sweep raises before it evicts, and how long it waits for admitted
/// mutations to drain.
#[derive(Debug, Clone, Copy)]
pub struct EvictionDrain<'a> {
    pub fence: &'a MutationDrainFence,
    pub timeout: Duration,
}

/// Counts and failure visibility for one idle sweep.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct IdleEvictionSweepReport {
    pub refreshed_workers: usize,
    pub refresh_failures: usize,
    pub passivated_workers: usize,
    pub passivation_failures: usize,
    pub evicted_workers: usize,
    pub eviction_failures: usize,
    pub drain_timed_out: bool,
}

/// Run one refresh/passivation/whole-tree-eviction sweep.
///
/// This is the supervisor seam. `refresh` must obtain fresh summaries, rather
/// than reusing a prior sweep. `passivate_children` owns per-child traversal;
/// it receives the same policy and timestamp so descendants can be checked
/// with [`super::residency::can_passivate_session`]. `evict_worker` must stop
/// the complete worker tree, not only its root session.
pub fn run_idle_eviction_sweep<W, Workers, Refresh, Passivate, Evict>(
    workers: Workers,
    policy: IdleEvictionMinutes,
    now_ms: u128,
    drain: EvictionDrain<'_>,
    mut refresh: Refresh,
    mut passivate_children: Passivate,
    mut evict_worker: Evict,
) -> IdleEvictionSweepReport
where
    W: Clone + PartialEq,
    Workers: IntoIterator<Item = W>,
    Refresh: FnMut(&W) -> Result<WorkerResidencySnapshot, String>,
    Passivate: FnMut(&W, &WorkerResidencySnapshot, IdleEvictionMinutes, u128) -> Result<(), String>,
    Evict: FnMut(&W) -> Result<(), String>,
{
    let EvictionDrain {
        fence: drain,
        timeout: drain_timeout,
    } = drain;
    let mut report = IdleEvictionSweepReport::default();
    let mut refreshed: Vec<(W, WorkerResidencySnapshot)> = Vec::new();
    for worker in workers {
        match refresh(&worker) {
            Ok(snapshot) => {
                report.refreshed_workers += 1;
                refreshed.push((worker, snapshot));
            }
            Err(_) => report.refresh_failures += 1,
        }
    }

    // As in prime-agent, whole-tree candidates do not receive child work:
    // stopping the worker releases the complete tree. Other workers get a
    // best-effort child passivation pass, and failed refreshes are removed
    // from this sweep rather than treated as evictable.
    let mut candidates = Vec::new();
    for (worker, snapshot) in &mut refreshed {
        if can_evict_worker(snapshot, policy, now_ms) {
            candidates.push(worker.clone());
            continue;
        }
        if passivate_children(worker, snapshot, policy, now_ms).is_ok() {
            report.passivated_workers += 1;
        } else {
            report.passivation_failures += 1;
        }
    }

    let Ok(_fence) = drain.try_begin_eviction(drain_timeout) else {
        report.drain_timed_out = true;
        return report;
    };

    // Re-read every candidate under the mutation fence. A successful first
    // refresh is not sufficient evidence: a mutation may have made scheduled
    // or busy work appear after candidate selection.
    let mut evictable = Vec::new();
    for worker in candidates {
        match refresh(&worker) {
            Ok(snapshot) if can_evict_worker(&snapshot, policy, now_ms) => {
                evictable.push(worker);
            }
            Ok(_) | Err(_) => {}
        }
    }
    for worker in evictable {
        match evict_worker(&worker) {
            Ok(()) => report.evicted_workers += 1,
            Err(_) => report.eviction_failures += 1,
        }
    }
    report
}

/// Worker-id prefix for the claims [`claim_idle_root_sessions`] makes.
const IDLE_ROOT_WORKER_PREFIX: &str = "idle-root:";

/// Make idle root sessions eviction candidates for the next sweep.
///
/// The sweep only evaluates supervisor workers, and plain sessions are never
/// claimed by one, so without this pass they stay resident for the daemon's
/// lifetime. A root session is claimed while it has no active turn, no human
/// (SSE/TUI) subscriber (an open TUI/desktop view holds one) and no attached
/// client, and the claim is released as soon as any of those stops being true.
///
/// Only human subscribers count: internal subscriptions (the session's
/// projection task, the scheduler) are permanent receivers on the conduit, so
/// `subscriber_count()` is never zero for a live session.
///
/// Known race: a subscriber arriving between this pass and the sweep in the
/// same tick is not re-checked under the mutation fence; the next tick
/// releases the claim.
pub(crate) fn claim_idle_root_sessions(state: &crate::api::DaemonState) {
    // Root sessions in memory with a turn/subscriber-idle flag; the sessions
    // lock is dropped before the supervisor is touched.
    let roots: Vec<(String, bool)> = {
        let sessions = crate::api::lock_recover(&state.sessions, "sessions");
        sessions
            .iter()
            .filter(|(_, session)| session.parent_session_id.is_none())
            .map(|(id, session)| {
                let idle = !session.live_turn_handle.is_active()
                    && session.conduit.human_subscriber_count() == 0;
                (id.clone(), idle)
            })
            .collect()
    };
    let idle_roots: std::collections::HashMap<String, bool> = roots
        .into_iter()
        .map(|(id, idle)| {
            let idle = idle && crate::api_clients::supervisor_attached_client_count(&id) == 0;
            (id, idle)
        })
        .collect();

    let owners = crate::api_clients::supervisor_worker_owners();
    for owner in &owners {
        if owner.worker_id.0.starts_with(IDLE_ROOT_WORKER_PREFIX)
            && !idle_roots
                .get(owner.session_id.0.as_str())
                .copied()
                .unwrap_or(false)
        {
            crate::api_clients::supervisor_release_worker(&owner.worker_id.0);
        }
    }
    for (id, idle) in &idle_roots {
        if *idle && !owners.iter().any(|owner| &owner.session_id.0 == id) {
            crate::api_clients::supervisor_claim_worker(
                &format!("{IDLE_ROOT_WORKER_PREFIX}{id}"),
                id,
            );
        }
    }
}

/// A repeating, unref-equivalent idle sweep timer.
///
/// Tokio tasks do not keep the process alive after the runtime begins
/// shutting down, unlike a dedicated blocking thread. The task is also
/// explicitly aborted on drop, so a stopped daemon cannot retain a timer.
pub struct IdleEvictionLoop {
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
}

impl IdleEvictionLoop {
    pub fn start<F>(interval: Duration, sweep: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let interval = if interval.is_zero() {
            idle_eviction_sweep_interval(IdleEvictionMinutes::minutes(1))
        } else {
            interval
        };
        let (cancel, mut cancelled) = tokio::sync::oneshot::channel();
        let sweep = Arc::new(sweep);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(interval) => sweep(),
                    _ = &mut cancelled => break,
                }
            }
        });
        Self {
            cancel: Some(cancel),
            task,
        }
    }
}

impl Drop for IdleEvictionLoop {
    fn drop(&mut self) {
        self.cancel.take();
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;
    use crate::daemon::residency::{SessionResidencySnapshot, WorkerLifecycle};

    fn idle_worker(now_ms: u128) -> WorkerResidencySnapshot {
        WorkerResidencySnapshot {
            lifecycle: WorkerLifecycle::Ready,
            is_connected: true,
            is_stopping: false,
            has_owner_client: false,
            is_preparing_update_restart: false,
            sessions: vec![SessionResidencySnapshot {
                is_session_active: false,
                has_active_descendant: false,
                attached_clients: 0,
                has_registered_heartbeat: false,
                has_registered_cron_job: false,
                has_durable_scheduled_work: false,
                last_activity_at_ms: Some(now_ms - 10 * 60_000),
            }],
        }
    }

    #[test]
    fn mutation_permits_drain_and_reopen_the_fence() {
        let fence = MutationDrainFence::new();
        // One admitted mutation that has not finished.
        fence.state.0.lock().unwrap().active_mutations = 1;
        assert_eq!(fence.active_mutations(), 1);
        assert!(fence.try_begin_eviction(Duration::from_millis(20)).is_err());
        assert!(
            !fence.is_fenced(),
            "a timed-out drain must reopen the fence"
        );
        fence.state.0.lock().unwrap().active_mutations = 0;

        let guard = fence.try_begin_eviction(Duration::from_secs(1)).unwrap();
        assert!(fence.is_fenced());
        drop(guard);
        assert!(!fence.is_fenced());
    }

    #[test]
    fn sweep_refreshes_candidates_under_fence_before_eviction() {
        let now = 1_000_000;
        let fence = MutationDrainFence::new();
        let refreshes = Arc::new(AtomicUsize::new(0));
        let refresh_count = Arc::clone(&refreshes);
        let evictions = Arc::new(AtomicUsize::new(0));
        let eviction_count = Arc::clone(&evictions);
        let report = run_idle_eviction_sweep(
            vec!["worker"],
            IdleEvictionMinutes::minutes(5),
            now,
            EvictionDrain {
                fence: &fence,
                timeout: Duration::from_secs(1),
            },
            move |_| {
                refresh_count.fetch_add(1, Ordering::SeqCst);
                Ok(idle_worker(now))
            },
            |_worker, _snapshot, _policy, _now| Ok(()),
            move |_| {
                eviction_count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        );
        assert_eq!(report.refreshed_workers, 1);
        assert_eq!(report.evicted_workers, 1);
        assert_eq!(refreshes.load(Ordering::SeqCst), 2);
        assert_eq!(evictions.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn passivation_failure_does_not_make_a_protected_worker_evictable() {
        let now = 1_000_000;
        let fence = MutationDrainFence::new();
        let report = run_idle_eviction_sweep(
            vec!["worker"],
            IdleEvictionMinutes::minutes(5),
            now,
            EvictionDrain {
                fence: &fence,
                timeout: Duration::from_secs(1),
            },
            move |_| {
                let mut worker = idle_worker(now);
                worker.sessions[0].attached_clients = 1;
                Ok(worker)
            },
            |_worker, _snapshot, _policy, _now| Err("worker unavailable".to_string()),
            |_worker| Ok(()),
        );
        assert_eq!(report.passivation_failures, 1);
        assert_eq!(report.evicted_workers, 0);
    }

    #[tokio::test]
    async fn idle_loop_can_be_cancelled_without_waiting_for_interval() {
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&calls);
        let loop_handle = IdleEvictionLoop::start(Duration::from_secs(60), move || {
            observed.fetch_add(1, Ordering::SeqCst);
        });
        drop(loop_handle);
        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
}
