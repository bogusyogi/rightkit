//! The memory cap of a supervised child: when to read it, when it is over, and how often a cap may
//! restart it. The host reads the child, logs, and does the restart.

use crate::memory_guard as guard;
use std::time::{Duration, Instant};

/// What one reading asks of the host.
#[derive(Debug, Clone, PartialEq)]
pub enum ChildStep {
    Nothing,
    /// Log this footprint.
    Sample {
        bytes: u64,
    },
    /// The reading failed; said at most once per [`guard::UNREADABLE_LOG_EVERY`].
    Unreadable(String),
    /// Over the cap, restart or stop the child.
    /// An adopted child is marked first with [`ChildCapWatch::closing`].
    OverCap {
        bytes: u64,
    },
    /// Over the cap but restarted `recent` times already in the window; said once per episode.
    Exhausted {
        bytes: u64,
        recent: usize,
    },
}

pub struct ChildCapWatch {
    restart_window: Duration,
    restarts_in_window: usize,
    cooldown: Duration,
    next: Option<Instant>,
    pid: u32,
    level: usize,
    previous: Option<u64>,
    last_logged: Option<Instant>,
    unreadable_logged: Option<Instant>,
    cooldown_until: Option<Instant>,
    cap_restarts: guard::CapRestarts,
    closed_pid: u32,
    exhausted_logged: bool,
}

impl ChildCapWatch {
    pub fn new(restart_window: Duration, restarts_in_window: usize, cooldown: Duration) -> Self {
        ChildCapWatch {
            restart_window,
            restarts_in_window,
            cooldown,
            next: None,
            pid: 0,
            level: 0,
            previous: None,
            last_logged: None,
            unreadable_logged: None,
            cooldown_until: None,
            cap_restarts: guard::CapRestarts::default(),
            closed_pid: 0,
            exhausted_logged: false,
        }
    }

    /// Whether a reading is due now.
    pub fn due(&mut self) -> bool {
        let now = Instant::now();
        if self.next.is_some_and(|at| now < at) || self.cooldown_until.is_some_and(|at| now < at) {
            return false;
        }
        self.cooldown_until = None;
        true
    }

    /// The guard is off or there is no child.
    pub fn idle(&mut self, pid: u32) {
        self.forget();
        self.pid = pid;
        self.next = Some(Instant::now() + guard::FAST_TICK);
    }

    fn forget(&mut self) {
        self.level = 0;
        self.previous = None;
        self.last_logged = None;
    }

    fn cool_down(&mut self) {
        self.cooldown_until = Some(Instant::now() + self.cooldown);
        self.forget();
    }

    /// Marks that `pid` is being asked to stop; true when it was asked before and is still here.
    pub fn closing(&mut self, pid: u32) -> bool {
        let before = self.closed_pid == pid;
        self.closed_pid = pid;
        before
    }

    pub fn read(&mut self, pid: u32, cap: u64, footprint: Result<u64, String>) -> ChildStep {
        if self.pid != pid {
            self.pid = pid;
            self.forget();
        }
        let mut wait = guard::TICK;
        let step = match footprint {
            Ok(bytes) => {
                self.unreadable_logged = None;
                let step = match guard::judge(bytes, cap, &mut self.level, self.last_logged) {
                    guard::Verdict::Fine => ChildStep::Nothing,
                    guard::Verdict::Log => {
                        self.last_logged = Some(Instant::now());
                        ChildStep::Sample { bytes }
                    }
                    guard::Verdict::Exceeded => {
                        let recent = self.cap_restarts.recent(self.restart_window);
                        if recent >= self.restarts_in_window {
                            let first = !self.exhausted_logged;
                            self.exhausted_logged = true;
                            self.cool_down();
                            return if first {
                                ChildStep::Exhausted { bytes, recent }
                            } else {
                                ChildStep::Nothing
                            };
                        }
                        self.exhausted_logged = false;
                        self.cap_restarts.note();
                        self.cool_down();
                        return ChildStep::OverCap { bytes };
                    }
                };
                wait = guard::next_wait(bytes, cap, self.previous);
                self.previous = Some(bytes);
                step
            }
            Err(error) => {
                self.previous = None;
                if self
                    .unreadable_logged
                    .is_none_or(|at| at.elapsed() >= guard::UNREADABLE_LOG_EVERY)
                {
                    self.unreadable_logged = Some(Instant::now());
                    ChildStep::Unreadable(error)
                } else {
                    ChildStep::Nothing
                }
            }
        };
        self.next = Some(Instant::now() + wait);
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cap_restarts_only_so_often_and_says_so_once() {
        let mut watch = ChildCapWatch::new(Duration::from_secs(600), 1, Duration::ZERO);
        assert_eq!(watch.read(7, 10, Ok(20)), ChildStep::OverCap { bytes: 20 });
        assert_eq!(
            watch.read(7, 10, Ok(20)),
            ChildStep::Exhausted {
                bytes: 20,
                recent: 1
            }
        );
        assert_eq!(watch.read(7, 10, Ok(20)), ChildStep::Nothing);
        assert!(!watch.closing(7));
        assert!(watch.closing(7));
    }
}
