//! When a web vault locks (P0.4, finding S3). The page reports events and draws the answer; it holds no rule.
//!
//! The rules apply from the moment keys exist, not from the moment a screen says "unlocked": a setup that has created a
//! vault and is still showing its recovery sheet locks when left idle like any other. The sheet itself survives the lock
//! (`sheet.rs`), so locking loses nothing.
#![deny(unsafe_code)]

/// Idle time after which a tab holding keys locks.
pub const DEFAULT_IDLE_MS: u64 = 30 * 60_000;

/// Why the keys are dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockReason {
    Idle,
    PageHidden,
    OtherTab,
    Manual,
}

/// Something that happened in the page. Times are epoch milliseconds from the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockEvent {
    /// The worker is about to hold keys: create, unlock, or a setup step that opens the vault. Sent before the call.
    KeysHeld,
    /// Input in this tab, or a vault command.
    Activity,
    /// The periodic check, and a return to a visible page.
    Tick,
    /// `pagehide`, or `pageshow` from the back-forward cache.
    PageHidden,
    OtherTabLocked,
    LockPressed,
}

/// The session phase of one browser tab, owned by Rust rather than TypeScript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPhase {
    Loading,
    Unenrolled,
    Locked,
    Unlocked,
    Unsupported,
}

impl SessionPhase {
    pub const fn as_str(self) -> &'static str {
        match self {
            SessionPhase::Loading => "loading",
            SessionPhase::Unenrolled => "unenrolled",
            SessionPhase::Locked => "locked",
            SessionPhase::Unlocked => "unlocked",
            SessionPhase::Unsupported => "unsupported",
        }
    }
}

/// Session lifecycle events reported by the UI shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvent {
    Unsupported,
    StatusLocked,
    StatusUnenrolled,
    BeginOpening,
    CancelOpening,
    Opened,
    Lock,
}

/// The lock and session state of one tab.
#[derive(Debug, Clone, Copy)]
pub struct LockPolicy {
    idle_ms: u64,
    keys_held: bool,
    last_activity_ms: u64,
    phase: SessionPhase,
    opening: u32,
    lock_seq: u32,
}

impl Default for LockPolicy {
    fn default() -> Self {
        LockPolicy::new(DEFAULT_IDLE_MS)
    }
}

impl LockPolicy {
    pub fn new(idle_ms: u64) -> LockPolicy {
        LockPolicy {
            idle_ms,
            keys_held: false,
            last_activity_ms: 0,
            phase: SessionPhase::Loading,
            opening: 0,
            lock_seq: 0,
        }
    }

    pub fn keys_held(&self) -> bool {
        self.keys_held
    }

    pub fn phase(&self) -> SessionPhase {
        self.phase
    }

    /// True while unlocked or while an unlock/enroll/signup call that may hold keys is in flight.
    pub fn is_unlocked(&self) -> bool {
        self.phase == SessionPhase::Unlocked || self.opening > 0
    }

    /// Monotonic count of local locks, so an in-flight unlock knows if a lock raced with it.
    pub fn lock_seq(&self) -> u32 {
        self.lock_seq
    }

    /// Apply one session lifecycle transition and return the resulting phase.
    pub fn session_event(&mut self, event: SessionEvent) -> SessionPhase {
        match event {
            SessionEvent::Unsupported => {
                if self.phase == SessionPhase::Loading {
                    self.phase = SessionPhase::Unsupported;
                }
            }
            SessionEvent::StatusLocked => {
                if self.phase == SessionPhase::Loading {
                    self.phase = SessionPhase::Locked;
                }
            }
            SessionEvent::StatusUnenrolled => {
                if self.phase == SessionPhase::Loading {
                    self.phase = SessionPhase::Unenrolled;
                }
            }
            SessionEvent::BeginOpening => {
                self.opening = self.opening.saturating_add(1);
            }
            SessionEvent::CancelOpening => {
                self.opening = self.opening.saturating_sub(1);
                if !self.is_unlocked() {
                    self.lock_seq = self.lock_seq.wrapping_add(1);
                    self.keys_held = false;
                }
            }
            SessionEvent::Opened => {
                self.opening = 0;
                self.phase = SessionPhase::Unlocked;
            }
            SessionEvent::Lock => {
                if self.is_unlocked() {
                    self.opening = 0;
                    self.keys_held = false;
                    self.lock_seq = self.lock_seq.wrapping_add(1);
                    self.phase = SessionPhase::Locked;
                }
            }
        }
        self.phase
    }

    /// The reason to lock now, or `None`. After a reason is returned no keys are held until the next `KeysHeld`.
    pub fn event(&mut self, event: LockEvent, now_ms: u64) -> Option<LockReason> {
        if event == LockEvent::KeysHeld {
            self.keys_held = true;
            self.last_activity_ms = now_ms;
            return None;
        }
        if !self.keys_held {
            return None;
        }
        // A clock moved backwards counts as expired: it must not extend the time keys are held.
        let expired = now_ms
            .checked_sub(self.last_activity_ms)
            .is_none_or(|idle| idle > self.idle_ms);
        let reason = match event {
            LockEvent::Activity if !expired => {
                self.last_activity_ms = now_ms;
                None
            }
            LockEvent::Activity | LockEvent::Tick => expired.then_some(LockReason::Idle),
            LockEvent::PageHidden => Some(LockReason::PageHidden),
            LockEvent::OtherTabLocked => Some(LockReason::OtherTab),
            LockEvent::LockPressed => Some(LockReason::Manual),
            LockEvent::KeysHeld => None,
        };
        if reason.is_some() {
            self.keys_held = false;
        }
        reason
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_created_during_setup_lock_when_idle() {
        let mut p = LockPolicy::new(1000);
        assert_eq!(p.event(LockEvent::KeysHeld, 0), None);
        assert_eq!(p.event(LockEvent::Tick, 1000), None);
        assert_eq!(p.event(LockEvent::Tick, 1001), Some(LockReason::Idle));
        assert!(!p.keys_held());
    }

    #[test]
    fn activity_extends_but_a_late_click_does_not_revive() {
        let mut p = LockPolicy::new(1000);
        p.event(LockEvent::KeysHeld, 0);
        assert_eq!(p.event(LockEvent::Activity, 900), None);
        assert_eq!(p.event(LockEvent::Tick, 1800), None);
        assert_eq!(p.event(LockEvent::Activity, 5000), Some(LockReason::Idle));
    }

    #[test]
    fn hidden_other_tab_and_clock_rollback_lock() {
        for (event, reason) in [
            (LockEvent::PageHidden, LockReason::PageHidden),
            (LockEvent::OtherTabLocked, LockReason::OtherTab),
            (LockEvent::LockPressed, LockReason::Manual),
        ] {
            let mut p = LockPolicy::default();
            p.event(LockEvent::KeysHeld, 10);
            assert_eq!(p.event(event, 11), Some(reason));
        }
        let mut p = LockPolicy::default();
        p.event(LockEvent::KeysHeld, 10_000);
        assert_eq!(p.event(LockEvent::Tick, 1), Some(LockReason::Idle));
    }

    #[test]
    fn nothing_locks_without_keys() {
        let mut p = LockPolicy::new(1);
        assert_eq!(p.event(LockEvent::PageHidden, 99), None);
    }

    #[test]
    fn session_phase_transitions_and_lock_sequence_live_in_rust() {
        let mut p = LockPolicy::default();
        assert_eq!(p.phase(), SessionPhase::Loading);
        assert!(!p.is_unlocked());
        assert_eq!(p.lock_seq(), 0);

        // First status sets phase once; later status replies do not overwrite it.
        assert_eq!(
            p.session_event(SessionEvent::StatusLocked),
            SessionPhase::Locked
        );
        assert_eq!(
            p.session_event(SessionEvent::StatusUnenrolled),
            SessionPhase::Locked
        );

        // Locking while already locked is a no-op.
        p.session_event(SessionEvent::Lock);
        assert_eq!(p.lock_seq(), 0);

        // An in-flight opening counts as unlocked so a racing lock terminates it and bumps lock_seq.
        p.session_event(SessionEvent::BeginOpening);
        assert!(p.is_unlocked());
        p.session_event(SessionEvent::Lock);
        assert_eq!(p.phase(), SessionPhase::Locked);
        assert!(!p.is_unlocked());
        assert_eq!(p.lock_seq(), 1);

        // Opening and then locking moves Unlocked -> Locked and bumps lock_seq.
        p.session_event(SessionEvent::Opened);
        assert_eq!(p.phase(), SessionPhase::Unlocked);
        assert!(p.is_unlocked());
        p.session_event(SessionEvent::Lock);
        assert_eq!(p.phase(), SessionPhase::Locked);
        assert_eq!(p.lock_seq(), 2);
    }
}
