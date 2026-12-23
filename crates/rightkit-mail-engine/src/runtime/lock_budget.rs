// `lock_budget.rs` — rolling-window p95 tracker for FOREGROUND writer-lock
// waits, feeding sync backpressure (L13).
//
// `timing::record_lock_wait("writer", ...)` already measures every wait on
// `state.inner.lock()`. This module adds a bounded ring buffer of RECENT
// foreground writer waits (reader/writer_fallback waits are excluded — they
// are background-sync-caused, not caused BY foreground work waiting on
// background work) and computes a p95 over a trailing window. When p95
// crosses `LOCK_WAIT_BUDGET_MS`, `should_pause()` returns true so the sync
// scheduler can pause between batches until foreground contention clears.
//
// No new service, no channel — a `Mutex<VecDeque<Sample>>` behind a handful
// of free functions, consistent with the rest of `runtime::timing`.

use std::collections::VecDeque;
use std::sync::Mutex;

use crate::runtime::timing::now_monotonic_ms;

/// Budget: foreground writer-lock-wait p95 above this is considered
/// contended enough to ask the sync scheduler to back off. Doc'd as a
/// constant (not env-tunable) per the lane spec — this is a correctness
/// guardrail, not a debug knob.
pub const LOCK_WAIT_BUDGET_MS: u128 = 250;

/// Rolling window: only samples from the last N ms count toward the p95.
/// 30s balances "reacts to a real contention episode" against "doesn't
/// oscillate on a single slow query".
pub const LOCK_WAIT_WINDOW_MS: u64 = 30_000;

/// Hard cap on stored samples regardless of window — a runaway burst of
/// foreground calls (hundreds/sec) must not grow this buffer unbounded.
const MAX_SAMPLES: usize = 2_000;

struct Sample {
    at_ms: u64,
    wait_ms: u128,
}

static WINDOW: Mutex<VecDeque<Sample>> = Mutex::new(VecDeque::new());

/// Record a foreground writer-lock wait. Called from the writer's
/// `record_lock_wait("writer", ...)` call sites only — NOT reader or
/// writer_fallback waits, which are a different signal (background sync
/// waiting on itself, not foreground waiting on background).
pub fn record_foreground_wait(wait_ms: u128) {
    let now = now_monotonic_ms();
    // Timing samples only: a window left by a panicked holder is still usable.
    let mut w = WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    w.push_back(Sample {
        at_ms: now,
        wait_ms,
    });
    prune(&mut w, now);
}

fn prune(w: &mut VecDeque<Sample>, now: u64) {
    while let Some(front) = w.front() {
        if now.saturating_sub(front.at_ms) > LOCK_WAIT_WINDOW_MS {
            w.pop_front();
        } else {
            break;
        }
    }
    while w.len() > MAX_SAMPLES {
        w.pop_front();
    }
}

/// p95 wait, in ms, over the current trailing window. `None` if no samples
/// have landed in the window.
fn p95_ms(w: &VecDeque<Sample>) -> Option<u128> {
    if w.is_empty() {
        return None;
    }
    let mut waits: Vec<u128> = w.iter().map(|s| s.wait_ms).collect();
    waits.sort_unstable();
    let idx = ((waits.len() as f64) * 0.95).ceil() as usize;
    let idx = idx.saturating_sub(1).min(waits.len() - 1);
    Some(waits[idx])
}

fn over_budget(w: &mut VecDeque<Sample>, now: u64) -> bool {
    prune(w, now);
    p95_ms(w).is_some_and(|p95| p95 > LOCK_WAIT_BUDGET_MS)
}

/// Should the sync scheduler pause between batches right now? True while the
/// p95 of the trailing window is over budget; an empty window is not contended.
pub fn should_pause() -> bool {
    let now = now_monotonic_ms();
    let mut w = WINDOW
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    over_budget(&mut w, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    // A window of its own: the process-wide one is shared with every other test.
    fn window(waits: &[(usize, u128)]) -> VecDeque<Sample> {
        waits
            .iter()
            .flat_map(|&(n, wait_ms)| {
                (0..n).map(move |_| Sample {
                    at_ms: 1_000,
                    wait_ms,
                })
            })
            .collect()
    }

    #[test]
    fn sync_pauses_only_while_recent_waits_are_over_budget() {
        assert!(over_budget(&mut window(&[(20, 400)]), 1_000));
        assert!(!over_budget(&mut window(&[(20, 10)]), 1_000));
        let later = 1_000 + LOCK_WAIT_WINDOW_MS + 1;
        assert!(!over_budget(&mut window(&[(20, 400)]), later));
    }

    #[test]
    fn p95_matches_hand_computed_value_for_known_distribution() {
        // 95 at 10 ms then 5 at 500 ms: the 95th value is the last 10.
        assert_eq!(p95_ms(&window(&[(95, 10), (5, 500)])), Some(10));
    }
}
