//! Revealing the pill once the launch splash has closed, for a splash that can report its close
//! (no polling; [`crate::session_policy::schedule_reveal_after_splash`] is the polling form).

use std::sync::atomic::{AtomicBool, Ordering};

use crate::host_glue::Sink;

/// Log `pill_reveal_retry` (`reason=<reason>`) and reveal.
pub fn reveal_now(log: Sink, reason: &str, reveal: impl FnOnce()) {
    log("pill_reveal_retry", &format!("reason={reason}"));
    reveal();
}

/// Single flight: while one wait is pending a second call does nothing. Otherwise `hide` the pill,
/// hand `when_closed` the task, and reveal when the splash owner runs it.
pub fn reveal_when_closed(
    pending: &'static AtomicBool,
    log: Sink,
    reason: &'static str,
    hide: impl FnOnce(),
    when_closed: impl FnOnce(Box<dyn FnOnce() + Send>),
    reveal: impl FnOnce() + Send + 'static,
) {
    if pending.swap(true, Ordering::SeqCst) {
        return;
    }
    hide();
    when_closed(Box::new(move || {
        pending.store(false, Ordering::SeqCst);
        reveal_now(log, reason, reveal);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn quiet(_: &str, _: &str) {}

    #[test]
    fn a_pending_wait_swallows_a_second_call() {
        static PENDING: AtomicBool = AtomicBool::new(false);
        static REVEALS: AtomicUsize = AtomicUsize::new(0);
        let mut held = None;
        let reveal = || {
            REVEALS.fetch_add(1, Ordering::SeqCst);
        };
        reveal_when_closed(
            &PENDING,
            quiet,
            "a",
            || {},
            |task| held = Some(task),
            reveal,
        );
        reveal_when_closed(
            &PENDING,
            quiet,
            "b",
            || panic!("hidden twice"),
            |_| panic!("waited twice"),
            reveal,
        );
        held.expect("task registered")();
        assert_eq!(REVEALS.load(Ordering::SeqCst), 1);
        assert!(!PENDING.load(Ordering::SeqCst));
    }
}
