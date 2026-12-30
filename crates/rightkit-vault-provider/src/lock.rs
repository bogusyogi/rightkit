//! When an open app locks itself. Pure: the host passes the clock and what it remembers.

/// Away for this long, the app locks on return.
pub const BACKGROUND_GRACE_SECONDS: u64 = 300;
/// Untouched for this long, the app locks.
pub const IDLE_SECONDS: u64 = 300;

/// Whether an unlocked app must lock now. Times are seconds on one clock. A clock that moved backwards locks.
pub fn must_lock(now: u64, last_activity: u64, backgrounded_at: Option<u64>) -> bool {
    let older_than = |then: u64, limit: u64| now.checked_sub(then).is_none_or(|age| age >= limit);
    older_than(last_activity, IDLE_SECONDS)
        || backgrounded_at.is_some_and(|at| older_than(at, BACKGROUND_GRACE_SECONDS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_locks_when_idle_when_long_away_and_when_the_clock_goes_back() {
        assert!(!must_lock(1_299, 1_000, None));
        assert!(must_lock(1_300, 1_000, None));
        assert!(!must_lock(1_299, 1_200, Some(1_000)));
        assert!(must_lock(1_300, 1_200, Some(1_000)));
        assert!(must_lock(999, 1_000, None));
    }
}
