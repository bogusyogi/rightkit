//! Slow-call diagnostics for the engine's db access helpers.
//! The decision is a pure function over thresholds; the only side effect is one
//! warn line per slow call through `write_perf_diag`. Lines carry the operation
//! label, the connection kind and two millisecond durations, never SQL text,
//! parameters, addresses, subjects or message content.
use std::time::Duration;

/// A lock wait strictly above this many milliseconds emits a warn line.
pub(crate) const LOCK_WAIT_WARN_MS: u64 = 50;
/// A closure run strictly above this many milliseconds emits a warn line.
pub(crate) const RUN_WARN_MS: u64 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SlowThresholds {
    pub(crate) lock_wait: Duration,
    pub(crate) run: Duration,
}

pub(crate) const DEFAULT_THRESHOLDS: SlowThresholds = SlowThresholds {
    lock_wait: Duration::from_millis(LOCK_WAIT_WARN_MS),
    run: Duration::from_millis(RUN_WARN_MS),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DbConn {
    Writer,
    Reader,
}

impl DbConn {
    fn as_str(self) -> &'static str {
        match self {
            DbConn::Writer => "writer",
            DbConn::Reader => "reader",
        }
    }
}

/// Decision only: true when either duration is strictly over its threshold.
pub(crate) fn is_slow(lock_wait: Duration, run: Duration, thresholds: SlowThresholds) -> bool {
    lock_wait > thresholds.lock_wait || run > thresholds.run
}

/// Format the single warn line for a slow call.
pub(crate) fn slow_call_line(
    op: &'static str,
    conn: DbConn,
    lock_wait: Duration,
    run: Duration,
) -> String {
    format!(
        "RTM warn db_slow op={op} conn={} lock_wait_ms={} run_ms={}",
        conn.as_str(),
        lock_wait.as_millis(),
        run.as_millis()
    )
}

/// Emit one warn line when the call exceeded a threshold; otherwise do nothing.
/// Called after the connection lock is released.
pub(crate) fn report_if_slow(op: &'static str, conn: DbConn, lock_wait: Duration, run: Duration) {
    if is_slow(lock_wait, run, DEFAULT_THRESHOLDS) {
        crate::write_perf_diag(&slow_call_line(op, conn, lock_wait, run));
    }
}
