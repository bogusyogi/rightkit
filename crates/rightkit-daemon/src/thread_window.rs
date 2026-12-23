//! What this process used between two thread snapshots, as a log or metrics body.

use std::time::Duration;

use rightkit_child_process::{thread_deltas, ProcessThreads, ThreadDelta};
use serde_json::{json, Value};

const MB: u64 = 1024 * 1024;

/// Rates over `elapsed` and the `top` threads by CPU time.
pub fn thread_window(
    earlier: &ProcessThreads,
    current: &ProcessThreads,
    elapsed: Duration,
    top: usize,
) -> Value {
    let rates = current.usage.rates_since(&earlier.usage, elapsed);
    let mb_per_s = |bytes: Option<f64>| bytes.map(|b| (b / MB as f64 * 100.0).round() / 100.0);
    let mut busiest: Vec<ThreadDelta> = thread_deltas(&earlier.threads, &current.threads).threads;
    busiest.sort_by(|a, b| {
        b.cpu_seconds
            .unwrap_or(0.0)
            .total_cmp(&a.cpu_seconds.unwrap_or(0.0))
    });
    let busiest: Vec<Value> = busiest
        .iter()
        .take(top)
        .map(|thread| {
            json!({
                "name": thread.name.as_deref().unwrap_or("?"),
                "cpuMs": thread.cpu_seconds.map(|s| (s * 1000.0).round() as u64),
                "wakeups": thread.wakeups,
                "new": thread.started_in_window,
            })
        })
        .collect();
    json!({
        "seconds": elapsed.as_secs(),
        "cpuPercent": (rates.cpu_percent * 10.0).round() / 10.0,
        "wakeupsPerS": rates.wakeups_per_second.map(|w| w.round()),
        "diskReadMbPerS": mb_per_s(rates.disk_read_bytes_per_second),
        "diskWriteMbPerS": mb_per_s(rates.disk_write_bytes_per_second),
        "busiestThreads": busiest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_over_one_snapshot_names_its_length() {
        let now = rightkit_child_process::process_usage_with_threads().expect("usage");
        let body = thread_window(&now, &now, Duration::from_secs(60), 2);
        assert_eq!(body["seconds"], 60);
        assert!(body["busiestThreads"].as_array().expect("threads").len() <= 2);
    }
}
