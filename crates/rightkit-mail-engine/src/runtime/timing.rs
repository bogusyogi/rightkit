// `timing.rs` — scoped repository timer + perf-diag emission with sampled +
// always-slow logging. Sampled by default, full only under
// `RUNTIME_TIMING_FULL=1`, always log operations above the threshold.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

/// Milliseconds elapsed since the first timing call, on the monotonic clock.
/// Never 0, so callers can use 0 for "never".
pub(crate) fn now_monotonic_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

const REPOSITORY_SLOW_MS: u128 = 100;

/// Sample rate denominator, read once per process. `1` = log every operation;
/// `20` = log 1-in-20. `RUNTIME_TIMING_SAMPLE` is a denominator; default `20`
/// (i.e. 5%). `RUNTIME_TIMING_FULL=1` short-circuits to 1.
fn sample_denominator() -> u64 {
    static DENOMINATOR: OnceLock<u64> = OnceLock::new();
    *DENOMINATOR.get_or_init(|| {
        if std::env::var("RUNTIME_TIMING_FULL")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        {
            return 1;
        }
        std::env::var("RUNTIME_TIMING_SAMPLE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(20)
    })
}

pub fn should_log(op: &'static str) -> bool {
    let denom = sample_denominator();
    if denom <= 1 {
        return true;
    }
    // Cheap deterministic counter: (now + op_hash) % denom. Not crypto, but
    // avoids a global AtomicU64 increment that would be a contention point
    // across every hot path.
    let h = hash_str(op) as u64;
    let n = now_monotonic_ms().wrapping_add(h);
    n.is_multiple_of(denom)
}

/// Tiny FNV-1a. Avoids dragging `std::hash::Hasher` into hot paths and gives
/// us a stable per-op sample seed.
fn hash_str(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn should_log_slow(ms: u128) -> bool {
    ms >= REPOSITORY_SLOW_MS
}

/// Record a completed operation. Returns the observed duration in ms so
/// callers can feed it into a `TimingStat` without measuring again.
///
/// Logs to the perf diag sink when:
///   - `RUNTIME_TIMING_FULL=1`, OR
///   - sampled and `should_log(op)` returns true, OR
///   - duration is at or above `REPOSITORY_SLOW_MS` (always).
pub fn record(op: &'static str, started: Instant) -> u128 {
    let ms = started.elapsed().as_millis();
    if should_log(op) || should_log_slow(ms) {
        log_line(op, ms, "ok");
    }
    ms
}

/// Record the time spent WAITING for a `state.inner.lock()` / `state.reader.lock()`
/// acquisition — distinct from the total operation time, which `record()`
/// covers. Always logged when the wait crosses `LOCK_WAIT_SLOW_MS`; otherwise
/// sampled. No new service, no abstraction: piggybacks on `write_perf_diag`.
const LOCK_WAIT_SLOW_MS: u128 = 250;

pub fn record_lock_wait(which: &'static str, started: Instant) -> u128 {
    let ms = started.elapsed().as_millis();
    // L13: feed the foreground-writer-wait budget tracker. "writer" is the
    // label used for the interactive (foreground command) writer-lock
    // acquisition — NOT "reader" or "writer_fallback", which measure
    // reader-path/background-fallback waits, a different signal. See
    // `runtime::lock_budget` doc comment for why only this label counts.
    if which == "writer" {
        crate::runtime::lock_budget::record_foreground_wait(ms);
    }
    if should_log(which) || ms >= LOCK_WAIT_SLOW_MS {
        // Greppable format mirrors `record()`: `RTM lock reader wait_ms=12`.
        // `wait_ms=` (not `ms=`) so a single grep for `RTM lock ` separates
        // lock-wait from op-total.
        let line = format!(
            "RTM lock {} wait_ms={} slow_threshold={}",
            which, ms, LOCK_WAIT_SLOW_MS
        );
        crate::write_perf_diag(&line);
    }
    ms
}

/// Minimum gap between fallback warnings, regardless of how many distinct
/// callers hit it in that window — a busy fallback period (reader connection
/// missing/dead) would otherwise flood `write_perf_diag` once per read.
const READER_FALLBACK_WARN_MIN_GAP_MS: u64 = 5_000;

/// `now_monotonic_ms` value of the last emitted reader-fallback
/// warning. `0` means "never emitted yet".
static LAST_READER_FALLBACK_WARN_MS: AtomicU64 = AtomicU64::new(0);

/// Emit one rate-limited warning when `with_reader` (either the
/// `commands/mod.rs` or `runtime/repos/sqlite/read.rs` copy) falls back to
/// the writer connection because the reader is unavailable. Falling back
/// silently re-serializes that read behind the writer mutex, which is the
/// exact contention this lane (L3) exists to surface — so it's worth a log
/// line, but not one per read while the reader stays down.
pub fn record_reader_fallback(caller_op: &'static str) {
    let now = now_monotonic_ms();
    let last = LAST_READER_FALLBACK_WARN_MS.load(Ordering::Relaxed);
    if !fallback_warn_due(last, now) {
        return;
    }
    // Best-effort CAS: if another thread just won the race, skip — the
    // warning already went out for this window.
    if LAST_READER_FALLBACK_WARN_MS
        .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let line = format!(
        "RTM warn reader_fallback caller={} — reader connection unavailable, read served from writer lock",
        caller_op
    );
    crate::write_perf_diag(&line);
}

fn fallback_warn_due(last: u64, now: u64) -> bool {
    last == 0 || now.saturating_sub(last) >= READER_FALLBACK_WARN_MIN_GAP_MS
}

fn log_line(op: &'static str, ms: u128, tail: &str) {
    // Routed through the existing `write_perf_diag` (redacted, rotating)
    // so the format is consistent with sync.rs / apply_and_release. Format
    // is intentionally greppable: `RTM repo list_threads ms=12 ok`.
    let line = format!("RTM repo {} ms={} {}", op, ms, tail);
    crate::write_perf_diag(&line);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_operation_is_always_logged_from_the_threshold() {
        assert!(!should_log_slow(REPOSITORY_SLOW_MS - 1));
        assert!(should_log_slow(REPOSITORY_SLOW_MS));
    }
}
