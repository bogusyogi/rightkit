//! Session-owned media lifecycle guard used by setup capture.
//!
//! This module deliberately has no app or platform dependencies. The host supplies its
//! media-control callbacks.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Clone, Copy)]
pub struct MediaLifecycle {
    begin: fn(&str),
    restore: fn(&str, &str),
}

impl MediaLifecycle {
    pub const fn new(begin: fn(&str), restore: fn(&str, &str)) -> Self {
        Self { begin, restore }
    }
}

/// Cloneable handle; the worker thread holds one clone. Media is restored by
/// an explicit `restore` or, failing that, when the LAST clone drops. Each
/// clone used to restore on its own drop, so the worker's clone (dropped when
/// it was joined) always won with "capture_guard_drop" and every normal stop
/// or cancel was logged as a leak.
#[derive(Clone)]
pub struct MediaPauseGuard {
    inner: Arc<GuardInner>,
}

struct GuardInner {
    session_id: String,
    restored: AtomicBool,
    lifecycle: MediaLifecycle,
}

impl GuardInner {
    fn restore(&self, reason: &str) {
        if !self.restored.swap(true, Ordering::AcqRel) {
            (self.lifecycle.restore)(&self.session_id, reason);
        }
    }
}

impl MediaPauseGuard {
    pub fn begin(session_id: &str, lifecycle: MediaLifecycle) -> Self {
        (lifecycle.begin)(session_id);
        Self {
            inner: Arc::new(GuardInner {
                session_id: session_id.to_string(),
                restored: AtomicBool::new(false),
                lifecycle,
            }),
        }
    }

    pub fn restore(&self, reason: &str) {
        self.inner.restore(reason);
    }

    pub fn restore_for_session(&self, session_id: &str, reason: &str) -> bool {
        if self.inner.session_id != session_id {
            return false;
        }
        self.restore(reason);
        true
    }
}

impl Drop for GuardInner {
    fn drop(&mut self) {
        self.restore("capture_guard_drop");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn begin(session: &str) {
        EVENTS.with_borrow_mut(|events| events.push(format!("begin {session}")));
    }

    fn restore(session: &str, reason: &str) {
        EVENTS.with_borrow_mut(|events| events.push(format!("restore {session} {reason}")));
    }

    fn guard(session: &str) -> MediaPauseGuard {
        MediaPauseGuard::begin(session, MediaLifecycle::new(begin, restore))
    }

    fn take_events() -> Vec<String> {
        EVENTS.take()
    }

    #[test]
    fn explicit_restore_is_session_owned_and_idempotent() {
        let first = guard("a");
        first.restore("capture_stopped");
        first.restore("duplicate_stop");
        drop(first);
        assert_eq!(take_events(), ["begin a", "restore a capture_stopped"]);
    }

    #[test]
    fn dropping_unfinished_capture_restores_once() {
        drop(guard("b"));
        assert_eq!(take_events(), ["begin b", "restore b capture_guard_drop"]);
    }

    #[test]
    fn cloned_worker_guard_shares_session_ownership() {
        let owner = guard("c");
        let worker = owner.clone();
        worker.restore("capture_read_failed");
        drop(worker);
        drop(owner);
        assert_eq!(take_events(), ["begin c", "restore c capture_read_failed"]);
    }

    #[test]
    fn mismatched_session_cannot_restore_media() {
        let owned = guard("owned");
        assert!(!owned.restore_for_session("another", "stale_stop"));
        owned.restore_for_session("owned", "capture_stopped");
        drop(owned);
        assert_eq!(
            take_events(),
            ["begin owned", "restore owned capture_stopped"]
        );
    }

    #[test]
    fn separate_sessions_never_restore_each_other() {
        let first = guard("first");
        let second = guard("second");
        first.restore("capture_cancelled");
        drop(first);
        drop(second);
        assert_eq!(
            take_events(),
            [
                "begin first",
                "begin second",
                "restore first capture_cancelled",
                "restore second capture_guard_drop",
            ]
        );
    }

    /// The worker's clone drops first, when it is joined; the explicit reason must be logged.
    #[test]
    fn worker_clone_drop_does_not_preempt_explicit_restore() {
        let owner = guard("d");
        drop(owner.clone());
        owner.restore_for_session("d", "capture_stopped");
        drop(owner);
        assert_eq!(take_events(), ["begin d", "restore d capture_stopped"]);
    }
}
