// `services/outbox.rs` — outbox health and tick-history recorder.
//
// The service owns the live outbox tick history used by runtime health. The
// actual send/retry/quit-drain flows still live in `sync.rs`.

use crate::runtime::health::ServiceHealth;
use crate::runtime::service::{RuntimeService, ServicePhase};

/// Number of recent outbox ticks the service retains for health reporting.
const OUTBOX_TICK_HISTORY: usize = 16;

/// One outbox tick's outcome. Used by `OutboxService::health_snapshot` to
/// surface the most recent drain: any `failed > 0`, including a partial
/// success, marks the service degraded and sets `ServiceHealth::last_error`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OutboxTickOutcome {
    pub sent: usize,
    pub failed: usize,
    pub at_ms: i64,
}

/// The managed outbox service, registered once by the core so the sync-side
/// send paths can report tick outcomes without a window handle.
static INSTALLED: std::sync::OnceLock<std::sync::Arc<OutboxService>> = std::sync::OnceLock::new();

pub(crate) fn install(svc: std::sync::Arc<OutboxService>) {
    if INSTALLED.set(svc).is_err() {
        crate::write_perf_diag("outbox service already installed; keeping the first");
    }
}

pub(crate) fn installed() -> Option<std::sync::Arc<OutboxService>> {
    INSTALLED.get().cloned()
}

pub struct OutboxService {
    /// Most recent tick outcomes (newest at index 0). The slice length is
    /// capped at `OUTBOX_TICK_HISTORY`; older entries are dropped.
    recent: std::sync::Mutex<Vec<OutboxTickOutcome>>,
    /// Detail and time of the newest tick's failure; cleared by a clean tick.
    last_failure: std::sync::Mutex<Option<(String, i64)>>,
    /// Time of the newest tick with no failures (ms since epoch, 0 = none).
    last_success_ms: std::sync::atomic::AtomicI64,
}

impl OutboxService {
    pub fn new() -> Self {
        Self {
            recent: std::sync::Mutex::new(Vec::with_capacity(OUTBOX_TICK_HISTORY)),
            last_failure: std::sync::Mutex::new(None),
            last_success_ms: std::sync::atomic::AtomicI64::new(0),
        }
    }

    /// Record the outcome of a drain tick.
    pub fn record_tick(&self, outcome: OutboxTickOutcome) {
        if let Ok(mut recent) = self.recent.lock() {
            recent.insert(0, outcome);
            if recent.len() > OUTBOX_TICK_HISTORY {
                recent.truncate(OUTBOX_TICK_HISTORY);
            }
        }
        if outcome.failed > 0 {
            if let Ok(mut e) = self.last_failure.lock() {
                *e = Some((
                    format!(
                        "outbox tick failed {} of {}",
                        outcome.failed,
                        outcome.sent + outcome.failed
                    ),
                    outcome.at_ms,
                ));
            }
        } else {
            self.last_success_ms
                .store(outcome.at_ms, std::sync::atomic::Ordering::Relaxed);
            if let Ok(mut e) = self.last_failure.lock() {
                *e = None;
            }
        }
    }

    /// Record the tick outcome in the service's history. The caller calls
    /// this from the existing outbox flows in `sync.rs`.
    pub fn finish_tick(&self, sent: usize, failed: usize) {
        let at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        self.record_tick(OutboxTickOutcome {
            sent,
            failed,
            at_ms,
        });
    }
}

impl RuntimeService for OutboxService {
    fn name(&self) -> &'static str {
        "outbox"
    }

    fn health_snapshot(&self) -> ServiceHealth {
        let last_failure = self.last_failure.lock().ok().and_then(|e| e.clone());
        let last_tick = self.recent.lock().ok().and_then(|r| r.first().copied());
        let phase = if last_failure.is_some() {
            ServicePhase::Degraded
        } else {
            ServicePhase::Idle
        };
        let (last_error, last_error_ms) = match last_failure {
            Some((error, at_ms)) => (Some(error), Some(at_ms)),
            None => (None, None),
        };
        let last_success_ms = self
            .last_success_ms
            .load(std::sync::atomic::Ordering::Relaxed);
        let mut h = ServiceHealth {
            name: self.name(),
            phase: phase.as_str(),
            last_success_ms: (last_success_ms > 0).then_some(last_success_ms),
            last_error_ms,
            last_error,
            timings: Default::default(),
        };
        // Mirror the most recent outcome so runtime_health has a compact
        // observation without querying the outbox table again.
        if let Some(t) = last_tick {
            let mut stat = crate::runtime::health::TimingStat::default();
            stat.record(t.sent as u128 + t.failed as u128);
            h.timings.insert("outbox_tick_total", stat);
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_tick_keeps_history_bounded() {
        let svc = OutboxService::new();
        for i in 0..(OUTBOX_TICK_HISTORY + 4) {
            svc.record_tick(OutboxTickOutcome {
                sent: i,
                failed: 0,
                at_ms: i as i64,
            });
        }
        let recent = svc.recent.lock().unwrap();
        assert_eq!(recent.len(), OUTBOX_TICK_HISTORY);
        // Newest is at index 0; oldest at the end.
        assert_eq!(recent[0].at_ms, (OUTBOX_TICK_HISTORY + 3) as i64);
        assert_eq!(recent.last().unwrap().at_ms, 4);
    }

    #[test]
    fn a_failed_tick_degrades_the_service_until_a_clean_one() {
        let svc = OutboxService::new();
        svc.record_tick(OutboxTickOutcome {
            sent: 0,
            failed: 1,
            at_ms: 1,
        });
        assert_eq!(svc.health_snapshot().phase, "degraded");
        assert!(svc.health_snapshot().last_error.is_some());
        svc.record_tick(OutboxTickOutcome {
            sent: 1,
            failed: 0,
            at_ms: 2,
        });
        assert_eq!(svc.health_snapshot().phase, "idle");
        assert!(svc.health_snapshot().last_error.is_none());
    }
}
