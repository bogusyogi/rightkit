//! The idle-eviction mutation fence and the sweep's process-lifetime counters.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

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

/// Process-local idle-eviction mutation fence, mirroring `CLIENT_SUPERVISOR`'s
/// `OnceLock` pattern above. One fence per daemon process guards every
/// mutating session handler against a concurrent eviction sweep.
static IDLE_MUTATION_FENCE: std::sync::OnceLock<MutationDrainFence> = std::sync::OnceLock::new();

pub fn idle_mutation_fence() -> &'static MutationDrainFence {
    IDLE_MUTATION_FENCE.get_or_init(MutationDrainFence::new)
}

pub static IDLE_PASSIVATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static IDLE_EVICTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Content-free process-lifetime counters from completed idle sweeps.
pub fn idle_resource_metrics() -> serde_json::Value {
    serde_json::json!({
        "passivations": IDLE_PASSIVATIONS.load(Ordering::Relaxed),
        "evictions": IDLE_EVICTIONS.load(Ordering::Relaxed),
        "mutationDrainFenced": idle_mutation_fence().is_fenced(),
        "activeMutations": idle_mutation_fence().active_mutations(),
    })
}
