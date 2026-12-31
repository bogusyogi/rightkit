//! A watch of the GUI thread and of one heartbeat the host keeps: it reports a stall, the recovery
//! from it, and a heartbeat going stale and coming back.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Runtime};

#[derive(Clone, Copy)]
pub struct LivenessOptions {
    pub every: Duration,
    pub stalled: Duration,
    /// A stall still going is reported again after this long.
    pub repeat: Duration,
    pub beat_stale: Duration,
}

impl LivenessOptions {
    /// A check every 5 s, a stall after 15 s, said again each minute; the host sets how old its
    /// heartbeat may be.
    pub fn standard(beat_stale: Duration) -> Self {
        Self {
            every: Duration::from_secs(5),
            stalled: Duration::from_secs(15),
            repeat: Duration::from_secs(60),
            beat_stale,
        }
    }
}

/// A beat source that is not read while the heartbeat is kept elsewhere, as by a resident engine.
pub fn beat_unless(
    elsewhere: impl Fn() -> bool,
    mut age: impl FnMut() -> Option<u64>,
) -> impl FnMut() -> Option<Option<u64>> {
    move || (!elsewhere()).then(&mut age)
}

pub enum Liveness {
    Stalled { ms: u64 },
    Recovered { ms: u64 },
    BeatStale { age_ms: u64 },
    BeatRecovered,
}

#[derive(Default)]
struct State {
    stalled_logged_ms: Option<u64>,
    beat_stale: bool,
}

impl State {
    fn main_thread(&mut self, options: &LivenessOptions, lag: u64, note: &impl Fn(Liveness)) {
        if lag >= millis(options.stalled) {
            if self
                .stalled_logged_ms
                .is_none_or(|logged| lag >= logged + millis(options.repeat))
            {
                note(Liveness::Stalled { ms: lag });
                self.stalled_logged_ms = Some(lag);
            }
        } else if let Some(logged) = self.stalled_logged_ms.take() {
            note(Liveness::Recovered {
                ms: logged.max(lag),
            });
        }
    }

    fn beat(&mut self, options: &LivenessOptions, age_ms: Option<u64>, note: &impl Fn(Liveness)) {
        let stale = age_ms.filter(|age| *age > millis(options.beat_stale));
        if stale.is_some() != self.beat_stale {
            self.beat_stale = stale.is_some();
            note(match stale {
                Some(age_ms) => Liveness::BeatStale { age_ms },
                None => Liveness::BeatRecovered,
            });
        }
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(millis)
        .unwrap_or(0)
}

/// Blocks until the event loop stops taking work; run it on its own thread. `beat` answers `None`
/// when there is no heartbeat to judge this round, else its age (`Some(None)`: not written).
pub fn watch<R: Runtime>(
    app: &AppHandle<R>,
    options: LivenessOptions,
    mut beat: impl FnMut() -> Option<Option<u64>>,
    note: impl Fn(Liveness),
) {
    let answered = Arc::new(AtomicU64::new(now_ms()));
    let mut state = State::default();
    loop {
        let stamp = answered.clone();
        if app
            .run_on_main_thread(move || stamp.store(now_ms(), Ordering::Relaxed))
            .is_err()
        {
            return;
        }
        rightkit_wait::named("the next main-thread liveness check").settle(options.every);
        let lag = now_ms().saturating_sub(answered.load(Ordering::Relaxed));
        state.main_thread(&options, lag, &note);
        if let Some(age_ms) = beat() {
            state.beat(&options, age_ms, &note);
        }
    }
}

#[cfg(test)]
#[path = "../tests/private/liveness.rs"]
mod tests;
