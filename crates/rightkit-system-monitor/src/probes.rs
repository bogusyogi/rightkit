//! Readings taken on demand: a [`Probe`] runs only while a panel holds a lease, keeps its last
//! good value with that value's age, and says `unsupported` or `unavailable` with no value
//! instead of a zero.

use crate::{Capability, Metric};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

const DEFAULT_TTL_MS: u64 = 6000;
const MAX_TTL_MS: u64 = 60_000;
const MAX_LEASES: usize = 128;

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The panels that are looking. A lease runs out unless renewed.
#[derive(Default)]
pub struct PanelLeases {
    held: Mutex<HashMap<String, Instant>>,
}

impl PanelLeases {
    /// Renews `panel`'s lease for `ttl_ms` (default 6 s, at most 60 s). `false` for an empty
    /// name or when 128 other panels already hold one.
    pub fn lease(&self, panel: &str, ttl_ms: Option<u64>, now: Instant) -> bool {
        let mut held = locked(&self.held);
        held.retain(|_, expiry| *expiry > now);
        if panel.is_empty() || (held.len() >= MAX_LEASES && !held.contains_key(panel)) {
            return false;
        }
        let ttl = ttl_ms.unwrap_or(DEFAULT_TTL_MS).clamp(1, MAX_TTL_MS);
        held.insert(panel.to_owned(), now + Duration::from_millis(ttl));
        true
    }

    /// The panel closed.
    pub fn release(&self, panel: &str) {
        locked(&self.held).remove(panel);
    }

    /// Whether any panel holds a lease at `now`.
    pub fn held(&self, now: Instant) -> bool {
        locked(&self.held).values().any(|expiry| *expiry > now)
    }
}

/// What one run of a probe found.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer<T> {
    Value(T),
    /// This machine or device cannot give the reading (no such GPU, SMART hidden).
    Unsupported,
    /// It could not be read this time.
    Failed,
}

impl<T: Clone> Answer<T> {
    /// A [`Metric`] as a probe answer. An absent value is never turned into a number.
    pub fn from_metric(metric: &Metric<T>) -> Self {
        match (&metric.capability, &metric.value) {
            (Capability::Unsupported, _) => Answer::Unsupported,
            (Capability::Available, Some(value)) => Answer::Value(value.clone()),
            _ => Answer::Failed,
        }
    }
}

/// How much a [`Reading`] can be trusted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeState {
    #[default]
    NotSampled,
    /// The value is from the last run.
    Current,
    /// The last run failed; the value is an earlier one.
    Stale,
    /// The last run failed and there is no earlier value.
    Unavailable,
    Unsupported,
}

/// A probe's answer to a reader. `value` and `age_ms` are both present or both absent.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reading<T> {
    pub state: ProbeState,
    pub value: Option<T>,
    pub age_ms: Option<u64>,
}

struct Kept<T> {
    state: ProbeState,
    last_good: Option<(T, Instant)>,
}

/// One reading taken on demand. [`Probe::read`] never runs anything, so it is safe on a UI
/// thread; call [`Probe::refresh`] from a worker.
pub struct Probe<T> {
    kept: Mutex<Kept<T>>,
    running: Mutex<()>,
}

impl<T> Default for Probe<T> {
    fn default() -> Self {
        Self {
            kept: Mutex::new(Kept {
                state: ProbeState::NotSampled,
                last_good: None,
            }),
            running: Mutex::new(()),
        }
    }
}

impl<T: Clone> Probe<T> {
    /// The last good value and its age at `now`.
    pub fn read(&self, now: Instant) -> Reading<T> {
        let kept = locked(&self.kept);
        Reading {
            state: kept.state,
            value: kept.last_good.as_ref().map(|(value, _)| value.clone()),
            age_ms: kept.last_good.as_ref().map(|(_, at)| {
                u64::try_from(now.saturating_duration_since(*at).as_millis()).unwrap_or(u64::MAX)
            }),
        }
    }

    /// Records what a run found at `at`. A failure keeps the last good value; `Unsupported`
    /// drops it.
    pub fn record(&self, answer: Answer<T>, at: Instant) {
        let mut kept = locked(&self.kept);
        match answer {
            Answer::Value(value) => {
                kept.last_good = Some((value, at));
                kept.state = ProbeState::Current;
            }
            Answer::Unsupported => {
                kept.last_good = None;
                kept.state = ProbeState::Unsupported;
            }
            Answer::Failed => {
                kept.state = if kept.last_good.is_some() {
                    ProbeState::Stale
                } else {
                    ProbeState::Unavailable
                };
            }
        }
    }

    /// Runs `sample` if a panel holds a lease and no run is under way, then returns the reading.
    pub fn refresh(&self, leases: &PanelLeases, sample: impl FnOnce() -> Answer<T>) -> Reading<T> {
        if leases.held(Instant::now()) {
            let running = match self.running.try_lock() {
                Ok(guard) => Some(guard),
                Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
                Err(TryLockError::WouldBlock) => None,
            };
            if running.is_some() {
                let answer = sample();
                self.record(answer, Instant::now());
            }
        }
        self.read(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probe_runs_only_while_a_panel_holds_a_lease() {
        let (leases, probe) = (PanelLeases::default(), Probe::<u32>::default());
        let idle = probe.refresh(&leases, || panic!("no panel is open"));
        assert_eq!(idle.state, ProbeState::NotSampled);
        assert_eq!((idle.value, idle.age_ms), (None, None));
        assert!(leases.lease("monitor", None, Instant::now()));
        assert_eq!(probe.refresh(&leases, || Answer::Value(7)).value, Some(7));
        leases.release("monitor");
        let closed = probe.refresh(&leases, || panic!("the panel closed"));
        assert_eq!(closed.value, Some(7));
    }

    #[test]
    fn a_failure_keeps_the_last_good_value_and_its_age() {
        let probe = Probe::<u32>::default();
        let start = Instant::now();
        probe.record(Answer::Value(40), start);
        probe.record(Answer::Failed, start + Duration::from_secs(5));
        let reading = probe.read(start + Duration::from_secs(9));
        assert_eq!(reading.state, ProbeState::Stale);
        assert_eq!((reading.value, reading.age_ms), (Some(40), Some(9000)));
    }

    #[test]
    fn an_unsupported_reading_is_never_zero() {
        let probe = Probe::<f32>::default();
        let metric = Metric {
            value: None,
            capability: Capability::Unsupported,
            label: "GPU".into(),
        };
        probe.record(Answer::from_metric(&metric), Instant::now());
        let json = serde_json::to_value(probe.read(Instant::now())).unwrap();
        assert_eq!(json["state"], "unsupported");
        assert!(json["value"].is_null());
    }
}
