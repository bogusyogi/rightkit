//! Repeat-and-percentile timing for latency benchmarks.

use serde::Serialize;
use std::time::Instant;

/// Latency of one measured operation over `n` runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BenchMetric {
    /// Operation name.
    pub name: String,
    /// Median, in milliseconds.
    pub p50_ms: u128,
    /// 95th percentile, in milliseconds.
    pub p95_ms: u128,
    /// Slowest run, in milliseconds.
    pub max_ms: u128,
    /// Rows (or items) the last run returned.
    pub rows: usize,
    /// Number of timed runs.
    pub n: usize,
}

/// The `p` quantile (0.0 to 1.0, nearest rank) of `samples`; sorts the slice. 0 when empty.
pub fn percentile_ms(samples: &mut [u128], p: f64) -> u128 {
    if samples.is_empty() {
        return 0;
    }
    samples.sort_unstable();
    percentile_sorted_ms(samples, p)
}

/// Nearest-rank `p` quantile of an already-sorted slice; 0 when empty.
pub(crate) fn percentile_sorted_ms(sorted: &[u128], p: f64) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = ((sorted.len() as f64) * p.clamp(0.0, 1.0)).ceil() as usize;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

/// Run `f` once as a warmup, then `n` timed times, and report its latency.
/// `f` returns the number of rows it produced. The first error stops the run.
pub fn measure_many<F>(name: &str, n: usize, mut f: F) -> Result<BenchMetric, String>
where
    F: FnMut() -> Result<usize, String>,
{
    // One warmup pass so the first cold-cache sample doesn't dominate p95/max.
    f().map_err(|e| format!("{name} warmup failed: {e}"))?;
    let mut samples: Vec<u128> = Vec::with_capacity(n);
    let mut rows = 0;
    for _ in 0..n {
        let started = Instant::now();
        rows = f().map_err(|e| format!("{name} failed: {e}"))?;
        samples.push(started.elapsed().as_millis());
    }
    samples.sort_unstable();
    Ok(BenchMetric {
        name: name.to_string(),
        p50_ms: percentile_sorted_ms(&samples, 0.50),
        p95_ms: percentile_sorted_ms(&samples, 0.95),
        max_ms: samples.last().copied().unwrap_or(0),
        rows,
        n,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_use_nearest_rank() {
        let mut s = [5, 1, 4, 2, 3];
        assert_eq!(percentile_ms(&mut s, 0.5), 3);
        assert_eq!(percentile_ms(&mut s, 1.0), 5);
        assert_eq!(percentile_ms(&mut s, 0.0), 1);
        assert_eq!(percentile_ms(&mut [], 0.5), 0);

        // 12 distinct samples at 0.95: ceil(12 * 0.95) = ceil(11.4) = 12 -> 12th sample.
        let mut twelve = [12, 3, 7, 1, 9, 5, 11, 2, 8, 4, 10, 6];
        assert_eq!(percentile_ms(&mut twelve, 0.95), 12);

        // Even sample count at 0.50: ceil(4 * 0.5) = 2 -> 2nd sample.
        let mut even = [40, 10, 30, 20];
        assert_eq!(percentile_ms(&mut even, 0.50), 20);
    }

    #[test]
    fn measure_many_counts_runs_and_stops_on_error() {
        let m = measure_many("ok", 3, || Ok(7)).unwrap();
        assert_eq!((m.n, m.rows), (3, 7));
        assert!(measure_many("bad", 3, || Err("boom".into())).is_err());
    }
}
