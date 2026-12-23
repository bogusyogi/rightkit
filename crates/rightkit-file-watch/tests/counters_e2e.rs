//! rightkit#1282 acceptance: overflow a real watcher, read the non-zero counters from
//! `status()`, and see them reset only when a watcher starts again.

use rightkit_file_watch::{Granularity, TypedOptions, TypedWatcher, WatchEvent, WatchMetrics};
use std::num::NonZeroUsize;
use std::path::Path;
use std::time::{Duration, Instant};

/// Writes `name(n)` for n = 0, 1, .. until the counters satisfy `done`, without ever receiving an event.
fn churn_until(
    watcher: &TypedWatcher,
    dir: &Path,
    name: impl Fn(u32) -> String,
    done: impl Fn(&WatchMetrics) -> bool,
) -> WatchMetrics {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut n = 0u32;
    loop {
        let metrics = watcher.status().metrics;
        if done(&metrics) {
            return metrics;
        }
        assert!(Instant::now() < deadline, "counters stayed at {metrics:?}");
        std::fs::write(dir.join(name(n)), b"x").unwrap();
        n += 1;
        std::thread::yield_now();
    }
}

#[test]
fn overflow_and_drops_are_numbers_that_only_a_restart_resets() {
    let dir = tempfile::tempdir().unwrap();
    let options = TypedOptions::new().queue_capacity(NonZeroUsize::new(1).unwrap());
    let new_file = |n| format!("file-{n}");
    let watcher = TypedWatcher::watch_with(dir.path(), options).unwrap();

    let full = churn_until(&watcher, dir.path(), new_file, |m| {
        m.overflow_total > 0 && m.dropped_total > 0
    });
    assert_eq!(full.queue_capacity, 1);

    // Reading the gap and the backlog takes nothing off the cumulative counters.
    assert_eq!(watcher.try_recv(), Ok(WatchEvent::Overflow));
    while watcher.recv_timeout(Duration::from_millis(200)).is_ok() {}
    let drained = watcher.status().metrics;
    assert!(drained.overflow_total >= full.overflow_total);
    assert!(drained.dropped_total >= full.dropped_total);
    assert!(drained.received_total > 0);

    drop(watcher);
    let fresh_dir = tempfile::tempdir().unwrap();
    let fresh = TypedWatcher::watch_with(fresh_dir.path(), TypedOptions::new()).unwrap();
    let metrics = fresh.status().metrics;
    assert_eq!(metrics.overflow_total, 0);
    assert_eq!(metrics.dropped_total, 0);
    assert_eq!(metrics.coalesced_total, 0);
}

#[test]
fn merged_records_are_counted_as_coalesced() {
    let dir = tempfile::tempdir().unwrap();
    let options = TypedOptions::new().granularity(Granularity::Directory);
    let watcher = TypedWatcher::watch_with(dir.path(), options).unwrap();

    let metrics = churn_until(
        &watcher,
        dir.path(),
        // Rewriting one file repeats one identical directory record.
        |_| "same".into(),
        |m| m.coalesced_total > 0,
    );
    assert_eq!(metrics.dropped_total, 0);
}
