//! When the web vault syncs by itself (P1.7): right after unlock, right after a local change, then every 60 seconds, with
//! a doubling wait after a failure and the server's `Retry-After` honoured. The page only keeps a timer running.
#![deny(unsafe_code)]

pub const POLL_MS: u64 = 60_000;
/// The wait after a local change, so a burst of edits makes one pass.
pub const CHANGE_DELAY_MS: u64 = 1_000;
const MAX_BACKOFF_MS: u64 = 15 * 60_000;

/// How a pass ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassEnd {
    Done,
    Failed {
        retry_after_seconds: Option<u64>,
    },
    /// Revoked, rolled back or refused: nothing syncs again until the vault is unlocked again.
    Stop,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SyncSchedule {
    due_ms: Option<u64>,
    running: bool,
    changed_while_running: bool,
    failures: u32,
}

impl SyncSchedule {
    /// The vault opened with a sync address.
    pub fn start(&mut self, now_ms: u64) {
        *self = SyncSchedule {
            due_ms: Some(now_ms),
            ..SyncSchedule::default()
        };
    }

    /// The vault locked.
    pub fn stop(&mut self) {
        *self = SyncSchedule::default();
    }

    pub fn local_change(&mut self, now_ms: u64) {
        if self.running {
            self.changed_while_running = true;
        } else if let Some(due) = self.due_ms {
            // A change never shortens a wait the server or a failure asked for.
            if self.failures == 0 {
                self.due_ms = Some(due.min(now_ms.saturating_add(CHANGE_DELAY_MS)));
            }
        }
    }

    /// True when a pass must run now. The caller runs it and reports with `finished`.
    pub fn begin(&mut self, now_ms: u64) -> bool {
        let due = !self.running && self.due_ms.is_some_and(|due| now_ms >= due);
        if due {
            self.running = true;
        }
        due
    }

    pub fn finished(&mut self, end: PassEnd, now_ms: u64) {
        if !self.running {
            return;
        }
        self.running = false;
        let changed = std::mem::take(&mut self.changed_while_running);
        let wait = match end {
            PassEnd::Stop => {
                self.due_ms = None;
                return;
            }
            PassEnd::Done => {
                self.failures = 0;
                if changed {
                    CHANGE_DELAY_MS
                } else {
                    POLL_MS
                }
            }
            PassEnd::Failed {
                retry_after_seconds,
            } => {
                self.failures = self.failures.saturating_add(1);
                let doubled = POLL_MS.saturating_mul(1 << self.failures.min(8).saturating_sub(1));
                doubled
                    .min(MAX_BACKOFF_MS)
                    .max(retry_after_seconds.unwrap_or(0).saturating_mul(1000))
            }
        };
        self.due_ms = Some(now_ms.saturating_add(wait));
    }

    /// Milliseconds until the next pass, for the page's one timer. `None` when nothing is scheduled.
    pub fn next_in(&self, now_ms: u64) -> Option<u64> {
        if self.running {
            return None;
        }
        self.due_ms.map(|due| due.saturating_sub(now_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polls_every_minute_and_soon_after_a_change() {
        let mut s = SyncSchedule::default();
        assert!(!s.begin(0));
        s.start(0);
        assert!(s.begin(0));
        assert!(!s.begin(0), "one pass at a time");
        s.finished(PassEnd::Done, 10);
        assert_eq!(s.next_in(10), Some(POLL_MS));
        s.local_change(20);
        assert_eq!(s.next_in(20), Some(CHANGE_DELAY_MS));
    }

    #[test]
    fn a_change_during_a_pass_is_not_lost() {
        let mut s = SyncSchedule::default();
        s.start(0);
        assert!(s.begin(0));
        s.local_change(1);
        s.finished(PassEnd::Done, 2);
        assert_eq!(s.next_in(2), Some(CHANGE_DELAY_MS));
    }

    #[test]
    fn failures_back_off_and_stop_is_final() {
        let mut s = SyncSchedule::default();
        s.start(0);
        let failed = PassEnd::Failed {
            retry_after_seconds: None,
        };
        let mut now = 0;
        for expected in [POLL_MS, 2 * POLL_MS, 4 * POLL_MS] {
            now += s.next_in(now).unwrap_or(0);
            assert!(s.begin(now));
            s.finished(failed, now);
            assert_eq!(s.next_in(now), Some(expected));
            s.local_change(now);
            assert_eq!(s.next_in(now), Some(expected));
        }
        now += 4 * POLL_MS;
        assert!(s.begin(now));
        s.finished(
            PassEnd::Failed {
                retry_after_seconds: Some(3600),
            },
            now,
        );
        assert_eq!(s.next_in(now), Some(3_600_000));
        now += 3_600_000;
        assert!(s.begin(now));
        s.finished(PassEnd::Stop, now);
        assert_eq!(s.next_in(now), None);
        assert!(!s.begin(u64::MAX));
    }
}
