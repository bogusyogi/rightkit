//! What a host needs to watch a live index: rolling windows over growing counters, a wake-up for its
//! supervising threads and the one-line state of a set of volumes. The host sets the limits.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// How much a growing counter rose over the last `span`.
#[derive(Debug, Default)]
pub struct CounterWindow(VecDeque<(Instant, u64)>);

impl CounterWindow {
    pub const fn new() -> CounterWindow {
        CounterWindow(VecDeque::new())
    }

    /// Records `value` at `now` and returns its rise since the start of the window.
    pub fn push(&mut self, now: Instant, value: u64, span: Duration) -> u64 {
        self.0.push_back((now, value));
        while self.0.len() > 1 && now.duration_since(self.0[1].0) >= span {
            self.0.pop_front();
        }
        value.saturating_sub(self.0.front().map_or(value, |first| first.1))
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// Full rescans of one volume over the last `span`, counted both as begun and as finished.
#[derive(Debug, Default)]
pub struct RescanWindow(VecDeque<(Instant, u32, u32)>);

impl RescanWindow {
    pub const fn new() -> RescanWindow {
        RescanWindow(VecDeque::new())
    }

    /// Records the two totals at `now`. True when either rose by `limit` or more in the window.
    pub fn repeating(
        &mut self,
        now: Instant,
        begun: u32,
        done: u32,
        span: Duration,
        limit: u32,
    ) -> bool {
        self.0.push_back((now, begun, done));
        while self.0.len() > 1 && now.duration_since(self.0[1].0) >= span {
            self.0.pop_front();
        }
        let (_, begun_before, done_before) = self.0.front().copied().unwrap_or((now, begun, done));
        begun.saturating_sub(begun_before) >= limit || done.saturating_sub(done_before) >= limit
    }
}

/// A wake-up that is kept until the next wait takes it; several before a wait count as one.
#[derive(Debug, Default)]
pub struct Signal {
    fired: Mutex<bool>,
    wake: Condvar,
}

impl Signal {
    pub const fn new() -> Signal {
        Signal {
            fired: Mutex::new(false),
            wake: Condvar::new(),
        }
    }

    pub fn notify(&self) {
        *self.fired.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_all();
    }

    /// Returns at the next notification, or after `timeout`.
    pub fn wait(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut fired = self.fired.lock().unwrap_or_else(|e| e.into_inner());
        while !*fired {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            fired = self
                .wake
                .wait_timeout(fired, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        *fired = false;
    }
}

/// The state of an index over several volumes and why. `building` is the volume being crawled and
/// the seconds it has taken so far.
pub fn running_state(
    total: usize,
    ready: usize,
    building: Option<&(String, u64)>,
    failure: Option<&str>,
    last_failure: Option<&str>,
) -> (&'static str, Option<String>) {
    if total == 0 {
        return match last_failure {
            Some(reason) => ("failed", Some(reason.to_string())),
            None => (
                "starting",
                Some("no volume is loaded yet; the first crawl is starting".into()),
            ),
        };
    }
    if let Some((mount, seconds)) = building {
        return (
            "building",
            Some(format!(
                "building {mount} ({seconds} s so far); {ready} of {total} volumes ready"
            )),
        );
    }
    if ready == 0 {
        let reason = failure
            .or(last_failure)
            .unwrap_or("no volume is ready")
            .to_string();
        return ("failed", Some(reason));
    }
    ("running", None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_counter_window_forgets_what_is_older_than_its_span() {
        let start = Instant::now();
        let span = Duration::from_secs(10);
        let mut window = CounterWindow::new();
        assert_eq!(window.push(start, 100, span), 0);
        assert_eq!(window.push(start + Duration::from_secs(5), 130, span), 30);
        assert_eq!(window.push(start + Duration::from_secs(15), 150, span), 20);
    }

    #[test]
    fn rescans_repeat_only_within_the_span() {
        let start = Instant::now();
        let span = Duration::from_secs(10);
        let mut window = RescanWindow::new();
        assert!(!window.repeating(start, 0, 0, span, 2));
        assert!(window.repeating(start + Duration::from_secs(1), 2, 0, span, 2));
        assert!(!window.repeating(start + Duration::from_secs(30), 3, 1, span, 2));
    }

    #[test]
    fn a_notification_before_a_wait_is_kept() {
        let signal = Signal::new();
        signal.notify();
        let began = Instant::now();
        signal.wait(Duration::from_secs(30));
        assert!(began.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn no_volumes_and_no_failure_is_starting() {
        assert_eq!(running_state(0, 0, None, None, None).0, "starting");
        assert_eq!(
            running_state(2, 0, None, Some("x"), None).1.as_deref(),
            Some("x")
        );
        assert_eq!(running_state(2, 1, None, None, None), ("running", None));
    }
}
