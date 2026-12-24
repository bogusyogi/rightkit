//! Running a tool that only one copy may own at a time: waiting for a copy someone else started to
//! leave, and noticing when our own child keeps leaving because it lost that race.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How our child's runs have gone. One `static` per supervised tool.
pub struct Ownership {
    lost: AtomicU32,
    ready: AtomicBool,
    started: Mutex<Option<Instant>>,
}

impl Ownership {
    pub const fn new() -> Self {
        Ownership {
            lost: AtomicU32::new(0),
            ready: AtomicBool::new(false),
            started: Mutex::new(None),
        }
    }

    pub fn started(&self) {
        *self.started.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        self.ready.store(false, Ordering::SeqCst);
    }

    pub fn ready(&self) {
        self.ready.store(true, Ordering::SeqCst);
        self.lost.store(0, Ordering::SeqCst);
    }

    /// A clean exit within `within` of starting, before ever being ready, is a lost race; returns
    /// how many there have been in a row.
    pub fn exited(&self, success: bool, within: Duration) -> Option<u32> {
        let early = self
            .started
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|at| at.elapsed() < within);
        (success && early && !self.ready.load(Ordering::SeqCst))
            .then(|| self.lost.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// Whether the next launch should first wait, for at most `max` losses in a row.
    pub fn should_wait(&self, max: u32) -> bool {
        let lost = self.lost.load(Ordering::SeqCst);
        lost > 0 && lost <= max
    }
}

impl Default for Ownership {
    fn default() -> Self {
        Self::new()
    }
}

/// Waits while `held` says the tool is still someone else's, at most `limit`, checking every
/// `every`; returns at once when `stopping` is set.
pub fn wait_while(
    limit: Duration,
    every: Duration,
    stopping: &AtomicBool,
    mut held: impl FnMut() -> bool,
) {
    let until = Instant::now() + limit;
    while held() && Instant::now() < until && !stopping.load(Ordering::SeqCst) {
        rightkit_wait::named("rightkit-daemon tool handover pause").settle(every);
    }
}

/// The last line of a log that is not blank and not a JSON record, cut to `max_chars` characters.
pub fn last_plain_line(tail: &[u8], max_chars: usize) -> Option<String> {
    String::from_utf8_lossy(tail)
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('{'))
        .map(|line| line.chars().take(max_chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_clean_exits_count_until_one_run_is_ready() {
        let owner = Ownership::new();
        owner.started();
        assert_eq!(owner.exited(true, Duration::from_secs(60)), Some(1));
        assert!(owner.should_wait(6));
        owner.started();
        owner.ready();
        assert_eq!(owner.exited(true, Duration::from_secs(60)), None);
        assert!(!owner.should_wait(6));
    }

    #[test]
    fn the_last_plain_line_skips_records_and_blanks() {
        assert_eq!(
            last_plain_line(b"first\nstore is locked\n{\"a\":1}\n\n", 200).as_deref(),
            Some("store is locked")
        );
        assert_eq!(last_plain_line(b"{}\n", 200), None);
    }
}
