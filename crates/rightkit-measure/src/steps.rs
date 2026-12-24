//! Time spent in each step of a repeating loop: atomic totals and call counts, off until the
//! host switches it on, reported and reset once per interval. The host names the steps and logs
//! the report.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

pub struct StepTimers<const N: usize> {
    names: [&'static str; N],
    every: Duration,
    on: AtomicBool,
    micros: [AtomicU64; N],
    calls: [AtomicU64; N],
    ticks: AtomicU64,
    since: Mutex<Option<Instant>>,
}

impl<const N: usize> StepTimers<N> {
    pub const fn new(names: [&'static str; N], every: Duration) -> Self {
        Self {
            names,
            every,
            on: AtomicBool::new(false),
            micros: [const { AtomicU64::new(0) }; N],
            calls: [const { AtomicU64::new(0) }; N],
            ticks: AtomicU64::new(0),
            since: Mutex::new(None),
        }
    }

    /// Switches on when the file `marker` is there, so a study can be asked for on one
    /// computer; says whether it did.
    pub fn switch_on_if_marked(&self, marker: Option<&std::path::Path>) -> bool {
        let marked = marker.is_some_and(std::path::Path::is_file);
        if marked {
            self.switch_on();
        }
        marked
    }

    pub fn switch_on(&self) {
        *self.since.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        self.on.store(true, Ordering::Relaxed);
    }

    /// The start of a step, while on.
    pub fn begin(&self) -> Option<Instant> {
        self.on.load(Ordering::Relaxed).then(Instant::now)
    }

    /// Adds the time since `began` to the step at `step`; a step outside the names is ignored.
    pub fn end(&self, step: usize, began: Option<Instant>) {
        if let (Some(began), Some(total), Some(calls)) =
            (began, self.micros.get(step), self.calls.get(step))
        {
            let micros = began.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;
            total.fetch_add(micros, Ordering::Relaxed);
            calls.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Counts one pass of the loop. Once per interval, while on, returns the report fields
    /// (`seconds`, `ticks`, then `<name>_ms` and `<name>_calls`) and resets the counters.
    pub fn tick(&self) -> Option<Vec<(String, String)>> {
        if !self.on.load(Ordering::Relaxed) {
            return None;
        }
        self.ticks.fetch_add(1, Ordering::Relaxed);
        let mut since = self.since.lock().unwrap_or_else(PoisonError::into_inner);
        let started = (*since)?;
        if started.elapsed() < self.every {
            return None;
        }
        let seconds = started.elapsed().as_secs().to_string();
        *since = Some(Instant::now());
        drop(since);
        let ticks = self.ticks.swap(0, Ordering::Relaxed).to_string();
        let mut fields: Vec<(String, String)> = vec![
            ("seconds".to_string(), seconds),
            ("ticks".to_string(), ticks),
        ];
        for ((name, total), calls) in self.names.iter().zip(&self.micros).zip(&self.calls) {
            let micros = total.swap(0, Ordering::Relaxed);
            let calls = calls.swap(0, Ordering::Relaxed);
            fields.push((format!("{name}_ms"), (micros / 1000).to_string()));
            fields.push((format!("{name}_calls"), calls.to_string()));
        }
        Some(fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_timed_only_where_the_marker_file_is() {
        let steps: StepTimers<1> = StepTimers::new(["a"], Duration::from_secs(1));
        assert!(!steps.switch_on_if_marked(None));
        assert!(!steps.switch_on_if_marked(Some(std::path::Path::new("no-such-marker"))));
        assert!(steps.begin().is_none());
        let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert!(steps.switch_on_if_marked(Some(&here)));
        assert!(steps.begin().is_some());
    }
}
