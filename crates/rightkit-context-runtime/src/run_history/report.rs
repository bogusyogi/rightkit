//! Parity with the old store: the same totals per device, and the rows that differ.

use super::view::{Devices, Row};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// How long a check takes, over the runs that have it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckTime {
    pub name: String,
    pub count: usize,
    pub median_ms: f64,
    pub p95_ms: f64,
}

/// Totals of one device.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct DeviceSummary {
    /// Runs per day (UTC, `YYYY-MM-DD`) and outcome. Replaced runs do not count.
    pub daily: BTreeMap<String, BTreeMap<String, u64>>,
    pub open_problems: u64,
    pub recovered_problems: u64,
    pub torn: u64,
    pub unended: u64,
    pub quarantined: u64,
    /// The ten checks with the highest 95th percentile.
    pub slowest: Vec<CheckTime>,
}

/// Both sides' totals and what differs. Devices are keyed by name, empty for this one.
#[derive(Debug, Clone, Serialize)]
pub struct ParityReport {
    pub old: BTreeMap<String, DeviceSummary>,
    pub new: BTreeMap<String, DeviceSummary>,
    /// One line for each device whose totals differ and each row only one side holds.
    pub differences: Vec<String>,
}

impl ParityReport {
    pub fn matches(&self) -> bool {
        self.differences.is_empty()
    }
}

/// Totals of rows per device. Conflict and unread rows name no origin and count for this
/// device, whose journal they are from.
pub fn summarize(rows: &[Row], devices: &Devices<'_>) -> BTreeMap<String, DeviceSummary> {
    let mut out: BTreeMap<String, DeviceSummary> = BTreeMap::new();
    let mut times: BTreeMap<String, BTreeMap<&str, Vec<f64>>> = BTreeMap::new();
    for row in rows {
        match row.row.as_str() {
            "run" if !row.replaced => {
                let device = devices.of(&row.origin);
                let summary = out.entry(device.clone()).or_default();
                let day = row.at.get(..10).unwrap_or_default().to_string();
                *summary
                    .daily
                    .entry(day)
                    .or_default()
                    .entry(row.outcome.clone())
                    .or_default() += 1;
                summary.unended += u64::from(row.end.is_empty());
                let checks = times.entry(device).or_default();
                for check in &row.checks {
                    checks.entry(&check.name).or_default().push(check.ms);
                }
            }
            "problem" => {
                let summary = out.entry(row.device.clone()).or_default();
                if row.passed_at.is_empty() {
                    summary.open_problems += 1;
                } else {
                    summary.recovered_problems += 1;
                }
            }
            "conflict" => out.entry(String::new()).or_default().quarantined += 1,
            "unread" if row.why == "torn" => out.entry(String::new()).or_default().torn += 1,
            _ => {}
        }
    }
    for (device, checks) in times {
        let mut all: Vec<CheckTime> = checks
            .into_iter()
            .map(|(name, mut ms)| {
                ms.sort_by(f64::total_cmp);
                let at = |percent: usize| ms[(ms.len() * percent).div_ceil(100).max(1) - 1];
                CheckTime {
                    name: name.to_string(),
                    count: ms.len(),
                    median_ms: at(50),
                    p95_ms: at(95),
                }
            })
            .collect();
        all.sort_by(|a, b| b.p95_ms.total_cmp(&a.p95_ms).then(a.name.cmp(&b.name)));
        all.truncate(10);
        out.entry(device).or_default().slowest = all;
    }
    out
}

/// Compares the old store's rows (as `rundb/parity` writes them) with the new ones.
pub fn compare(old: &[Row], new: &[Row], devices: &Devices<'_>) -> ParityReport {
    let (old_totals, new_totals) = (summarize(old, devices), summarize(new, devices));
    let names: BTreeSet<&String> = old_totals.keys().chain(new_totals.keys()).collect();
    let mut differences: Vec<String> = names
        .into_iter()
        .filter(|name| old_totals.get(*name) != new_totals.get(*name))
        .map(|name| format!("totals of device '{name}' differ"))
        .collect();
    let lines = |rows: &[Row]| -> BTreeSet<String> {
        rows.iter()
            .filter_map(|row| serde_json::to_string(row).ok())
            .collect()
    };
    let (a, b) = (lines(old), lines(new));
    differences.extend(a.difference(&b).map(|row| format!("only old: {row}")));
    differences.extend(b.difference(&a).map(|row| format!("only new: {row}")));
    ParityReport {
        old: old_totals,
        new: new_totals,
        differences,
    }
}
