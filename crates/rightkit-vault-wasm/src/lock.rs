//! When a web vault locks (P0.4, finding S3). The page reports events and draws the answer; it holds no rule.
//!
//! The rules apply from the moment keys exist, not from the moment a screen says "unlocked": a setup that has created a
//! vault and is still showing its recovery sheet locks when left idle like any other. The sheet itself survives the lock
//! (`sheet.rs`), so locking loses nothing.
#![deny(unsafe_code)]

/// Idle time after which a tab holding keys locks.
pub const DEFAULT_IDLE_MS: u64 = 5 * 60_000;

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

/// The lock state of one tab.
#[derive(Debug, Clone, Copy)]
pub struct LockPolicy {
    idle_ms: u64,
    keys_held: bool,
    last_activity_ms: u64,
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
        }
    }

    pub fn keys_held(&self) -> bool {
        self.keys_held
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
}
