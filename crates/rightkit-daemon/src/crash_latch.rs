//! The crash-loop latch of a supervisor over a [`crate::PrivateChild`] (Pulse #570, ES-14).
//!
//! A restart budget ([`crate::supervisor::SupervisorEvent::Exhausted`]) that runs out is not the
//! end of the supervisor: it pauses ([`EXHAUST_PAUSE`]) and supervises again. [`AFTER`] exhaustions
//! inside [`WINDOW_MS`] latch it: it stays alive and idle for [`COOLDOWN_MS`] after the last one
//! and then supervises again, so a binary that cannot start is not relaunched at budget speed all
//! day. A child that stays ready for [`CLEARS_AFTER`] clears the latch.
//!
//! The decisions are made from the supervisor process's own list ([`CrashLatch`]). The record in
//! `engine-latch.json` (`version`, `pid`, `exhaustedMs`, `latchedUntilMs`) is written for a reader
//! (a status command) to show and is never read back to hold a start back: a stale file from an
//! older build or an earlier session cannot refuse a child. [`CrashLatch::new`] deletes any file
//! already there.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

/// Exhaustions inside this window count toward the latch.
pub const WINDOW_MS: u64 = 30 * 60 * 1000;
/// This many exhaustions inside the window latch the supervisor.
pub const AFTER: usize = 3;
/// A latched supervisor stays alive and idle this long after the last exhaustion, then
/// supervises again.
pub const COOLDOWN_MS: u64 = 15 * 60 * 1000;
/// How many latches a supervisor sits out, each twice as long as the one before. The next one
/// is final: it stops supervising.
pub const LATCHES_BEFORE_GIVING_UP: u32 = 2;
/// The exit code of a supervisor that gave up. A host that runs it starts no other one until it
/// is asked to.
pub const EXIT_GAVE_UP: i32 = 72;
/// A child that stays ready this long clears the latch.
pub const CLEARS_AFTER: Duration = Duration::from_secs(600);
/// The pause after an exhaustion that does not latch, before supervising again.
pub const EXHAUST_PAUSE: Duration = Duration::from_secs(30);
/// How often an idle (latched or pausing) supervisor logs that it is still waiting.
pub const IDLE_LOG_EVERY: Duration = Duration::from_secs(60);
/// The record's layout version. A file without it was written by a build that ran under a
/// LaunchAgent or logon task, which no longer exist; it never holds anything back.
pub const FILE_VERSION: u64 = 2;

/// What one exhausted budget did to the latch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exhaustion {
    /// Exhaustions inside the window, this one included.
    pub count: usize,
    /// When the latch lets go (Unix ms), `None` when this one did not latch.
    pub until_ms: Option<u64>,
}

impl Exhaustion {
    /// How long the first latch stays idle, when this one latched. Later latches are longer:
    /// [`CrashLatch::cooldown`] knows this one's length.
    pub fn cooldown(&self) -> Option<Duration> {
        self.until_ms.map(|_| Duration::from_millis(COOLDOWN_MS))
    }
}

/// A restart the record says is pending.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Pause {
    /// The crash latch holds, as opposed to the short pause after one exhausted budget.
    pub latched: bool,
    /// Whole seconds until the next restart, rounded up.
    pub retry_in_s: u64,
}

/// The pause the record at `path` reports now: `None` when nothing is pending, the record is
/// another version, or the supervisor that wrote it is gone.
pub fn read_pause(path: &Path) -> Option<Pause> {
    let text = std::fs::read_to_string(path).ok()?;
    let saved: serde_json::Value = serde_json::from_str(&text).ok()?;
    let supervisor = u32::try_from(saved["pid"].as_u64()?).ok()?;
    if saved["version"].as_u64() != Some(FILE_VERSION) || !crate::pid_alive(supervisor) {
        return None;
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())?;
    let latched_until = saved["latchedUntilMs"]
        .as_u64()
        .filter(|until| *until > now_ms);
    let until = latched_until.or_else(|| {
        let last = saved["exhaustedMs"].as_array()?.last()?.as_u64()?;
        let pause = u64::try_from(EXHAUST_PAUSE.as_millis()).ok()?;
        Some(last.saturating_add(pause)).filter(|until| *until > now_ms)
    })?;
    Some(Pause {
        latched: latched_until.is_some(),
        retry_in_s: (until - now_ms).div_ceil(1000),
    })
}

/// The exhausted restart budgets of this supervisor process.
#[derive(Debug, Default)]
pub struct CrashLatch {
    exhaustions: Vec<u64>,
    /// Latches since a child last stayed ready.
    latches: u32,
    gave_up: bool,
}

impl CrashLatch {
    /// A fresh session's latch with no history.
    pub fn new() -> Self {
        Self::default()
    }

    /// The exhaustion times (Unix ms) inside the window, oldest first.
    pub fn exhaustions(&self) -> &[u64] {
        &self.exhaustions
    }

    /// Records one exhausted budget at `now_ms`; the answer says whether it latched.
    pub fn record_exhaustion(&mut self, now_ms: u64) -> Exhaustion {
        self.exhaustions
            .retain(|at| now_ms.saturating_sub(*at) <= WINDOW_MS);
        self.exhaustions.push(now_ms);
        let full = self.exhaustions.len() >= AFTER;
        self.gave_up = full && self.latches >= LATCHES_BEFORE_GIVING_UP;
        let until_ms = (full && !self.gave_up)
            .then(|| now_ms.saturating_add(COOLDOWN_MS * u64::from(2u32.pow(self.latches))));
        if until_ms.is_some() {
            self.latches += 1;
        }
        Exhaustion {
            count: self.exhaustions.len(),
            until_ms,
        }
    }

    /// How long the last latch stays idle: each is twice as long as the one before.
    pub fn cooldown(&self) -> Duration {
        Duration::from_millis(COOLDOWN_MS * u64::from(2u32.pow(self.latches.saturating_sub(1))))
    }

    /// The latches are used up: stop for good.
    pub fn gave_up(&self) -> bool {
        self.gave_up
    }

    /// A child stayed ready long enough: the streak is over. Returns whether there was one.
    pub fn clear(&mut self) -> bool {
        let had = !self.exhaustions.is_empty() || self.latches > 0;
        self.exhaustions.clear();
        self.latches = 0;
        self.gave_up = false;
        had
    }

    /// The record's JSON for process `pid`, with the time the latch lets go when latched.
    pub fn record_json(&self, pid: u32, until_ms: Option<u64>) -> String {
        serde_json::json!({
            "version": FILE_VERSION,
            "pid": pid,
            "exhaustedMs": self.exhaustions,
            "latchedUntilMs": until_ms,
        })
        .to_string()
    }

    /// Writes the record to `path` (atomic, not durable: a lost record only loses the report).
    pub fn write(&self, path: &Path, until_ms: Option<u64>) -> Result<(), String> {
        let body = self.record_json(std::process::id(), until_ms);
        let options = rightkit_fs::AtomicOptions {
            durable: false,
            ..Default::default()
        };
        rightkit_fs::atomic_write_with(path, options, |file| file.write_all(body.as_bytes()))
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn third_exhaustion_inside_the_window_latches() {
        let mut latch = CrashLatch::new();
        assert_eq!(latch.record_exhaustion(1_000).until_ms, None);
        assert_eq!(latch.record_exhaustion(2_000).until_ms, None);
        let third = latch.record_exhaustion(3_000);
        assert_eq!(third.count, 3);
        assert_eq!(third.until_ms, Some(3_000 + COOLDOWN_MS));
        assert_eq!(third.cooldown(), Some(Duration::from_millis(COOLDOWN_MS)));
    }

    #[test]
    fn each_latch_is_longer_and_the_one_after_the_last_is_final() {
        let mut latch = CrashLatch::new();
        let mut now = 0;
        let mut pauses = Vec::new();
        loop {
            now += 1_000;
            let exhaustion = latch.record_exhaustion(now);
            if latch.gave_up() {
                break;
            }
            if let Some(until) = exhaustion.until_ms {
                assert_eq!(until - now, latch.cooldown().as_millis() as u64);
                pauses.push(latch.cooldown());
                now = until;
            }
            assert!(pauses.len() <= 2, "it never stopped: {pauses:?}");
        }
        assert_eq!(
            pauses,
            [
                Duration::from_millis(COOLDOWN_MS),
                Duration::from_millis(2 * COOLDOWN_MS)
            ]
        );
        // A healthy child starts the count again.
        latch.clear();
        latch.record_exhaustion(now);
        assert!(!latch.gave_up());
    }

    #[test]
    fn old_exhaustions_fall_out_of_the_window() {
        let mut latch = CrashLatch::new();
        latch.record_exhaustion(0);
        latch.record_exhaustion(1);
        let late = latch.record_exhaustion(WINDOW_MS + 10);
        assert_eq!(late.count, 1);
        assert_eq!(late.until_ms, None);
    }

    #[test]
    fn clear_reports_whether_anything_was_there() {
        let mut latch = CrashLatch::new();
        assert!(!latch.clear());
        latch.record_exhaustion(5);
        assert!(latch.clear());
        assert!(latch.exhaustions().is_empty());
    }

    #[test]
    fn a_reader_sees_the_latch_its_live_supervisor_wrote_and_nothing_from_another_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("latch.json");
        let mut latch = CrashLatch::new();
        let now = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        latch.record_exhaustion(now);
        latch.write(&path, Some(now + COOLDOWN_MS)).unwrap();
        assert!(read_pause(&path).is_some_and(|p| p.latched && p.retry_in_s > 0));
        std::fs::write(&path, r#"{"version":1}"#).unwrap();
        assert_eq!(read_pause(&path), None);
    }
}
