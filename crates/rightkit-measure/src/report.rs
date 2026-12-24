use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::{Latency, Operation, Tier, Window, append, read};

const MIB: f64 = 1024.0 * 1024.0;
const HOUR_MS: f64 = 3_600_000.0;
const WARM_UP_MS: u64 = 30 * 60_000;
const DRIFT_SPAN_MS: u64 = 6 * 3_600_000;
const SLOPE_POINTS: usize = 1_000;
const SLOPE_MINIMUM: usize = 10;

/// The parts of an application that figures are reported for. The names and the mappings are the
/// host's; `cli` (operations named `cli.*`) and the `heap.<part>` and `blocks.<part>` gauges are
/// understood here.
#[derive(Clone, Copy, Debug)]
pub struct Subsystems {
    pub names: fn() -> Vec<&'static str>,
    pub of_method: fn(&str) -> &'static str,
    pub of_gauge: fn(&str) -> &'static str,
}

/// A gauge in megabytes that a soak report checks against a ceiling, and the report field it fills.
#[derive(Clone, Copy, Debug)]
pub struct Budget<'a> {
    pub field: &'a str,
    pub gauge: &'a str,
    pub megabytes: u64,
}

/// The most memory the file index may hold before a report marks it over budget.
pub const INDEX_BUDGET: Budget<'static> = Budget {
    field: "fileIndexBudget",
    gauge: "index.heapMb",
    megabytes: 512,
};

pub fn windows(dir: &Path, since: u64, until: u64) -> io::Result<Vec<Window>> {
    let mut held: Vec<Window> = Vec::new();
    let mut floor = u64::MAX;
    for tier in Tier::ALL {
        let older: Vec<Window> = read::<Window>(&tier.store(dir))?
            .into_iter()
            .filter(|window| window.ts.saturating_add(tier.width_ms()) <= floor)
            .collect();
        floor = older.iter().map(|window| window.ts).fold(floor, u64::min);
        held.extend(older);
    }
    held.retain(|window| window.ts >= since && window.ts < until);
    held.sort_by_key(|window| window.ts);
    Ok(held)
}

pub fn roll(dir: &Path, from: Tier, to: Tier, now: u64) -> io::Result<()> {
    let width = to.width_ms();
    let store = to.store(dir);
    let start = read::<Window>(&store)?
        .iter()
        .map(|window| window.ts.saturating_add(width))
        .max()
        .unwrap_or(0);
    let upto = now - now % width;
    let mut buckets: BTreeMap<u64, Window> = BTreeMap::new();
    for window in read::<Window>(&from.store(dir))? {
        if window.ts < start || window.ts >= upto {
            continue;
        }
        let bucket = window.ts - window.ts % width;
        match buckets.get_mut(&bucket) {
            Some(held) => held.merge(&window),
            None => {
                buckets.insert(
                    bucket,
                    Window {
                        ts: bucket,
                        ..window
                    },
                );
            }
        }
    }
    for window in buckets.values() {
        append(&store, window)?;
    }
    Ok(())
}

fn merged(windows: &[Window]) -> Window {
    let mut all = Window::default();
    for window in windows {
        all.merge(window);
    }
    all
}

fn round(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn percentile_of(mut values: Vec<f64>, percent: usize) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let rank = (values.len() * percent).div_ceil(100).max(1);
    values.get(rank - 1).copied()
}

fn slope(points: &[(u64, u64)]) -> Option<(f64, f64, f64)> {
    let stride = points.len().div_ceil(SLOPE_POINTS).max(1);
    let points: Vec<(u64, u64)> = points.iter().copied().step_by(stride).collect();
    let n = points.len();
    if n < SLOPE_MINIMUM {
        return None;
    }
    let mut slopes = Vec::with_capacity(n * (n - 1) / 2);
    for (index, (at, value)) in points.iter().enumerate() {
        for (later, next) in points.iter().skip(index + 1) {
            if later > at {
                slopes.push((*next as f64 - *value as f64) / ((later - at) as f64 / HOUR_MS));
            }
        }
    }
    slopes.sort_by(f64::total_cmp);
    let count = slopes.len();
    let spread = 1.645 * (n as f64 * (n as f64 - 1.0) * (2.0 * n as f64 + 5.0) / 18.0).sqrt();
    let low = ((count as f64 - spread) / 2.0).floor().max(0.0) as usize;
    let high = (((count as f64 + spread) / 2.0).ceil() as usize).min(count.saturating_sub(1));
    Some((
        *slopes.get(count / 2)?,
        *slopes.get(low)?,
        *slopes.get(high)?,
    ))
}

fn segments<'a>(windows: &'a [Window], name: &str) -> Vec<Vec<(u64, &'a super::Process)>> {
    let mut out: Vec<Vec<(u64, &super::Process)>> = Vec::new();
    for window in windows {
        let Some(process) = window.p.get(name) else {
            continue;
        };
        match out.last_mut() {
            Some(segment) if segment.last().is_some_and(|(_, held)| held.g == process.g) => {
                segment.push((window.ts, process));
            }
            _ => out.push(vec![(window.ts, process)]),
        }
    }
    out
}

fn warmed(
    segment: &[(u64, &super::Process)],
    pick: impl Fn(&super::Process) -> Option<u64>,
) -> Vec<(u64, u64)> {
    let start = segment.first().map_or(0, |(at, _)| *at);
    segment
        .iter()
        .filter(|(at, _)| *at >= start + WARM_UP_MS)
        .filter_map(|(at, process)| pick(process).map(|value| (*at, value)))
        .collect()
}

fn cpu_percents(windows: &[Window], name: &str) -> Vec<f64> {
    windows
        .iter()
        .filter_map(|window| window.p.get(name))
        .filter(|process| process.w > 0)
        .filter_map(|process| process.cpu.map(|ms| ms as f64 / (process.w as f64 * 10.0)))
        .collect()
}

impl Subsystems {
    fn of_operation(&self, name: &str) -> &'static str {
        if name.starts_with("cli.") {
            "cli"
        } else {
            (self.of_method)(name)
        }
    }

    fn of_gauge_name<'a>(&self, name: &'a str) -> &'a str {
        let (head, rest) = name.split_once('.').unwrap_or((name, ""));
        match head {
            "heap" | "blocks" => rest,
            _ => (self.of_gauge)(head),
        }
    }

    fn all(&self) -> Vec<&'static str> {
        let mut names = (self.names)();
        names.push("cli");
        names
    }

    #[must_use]
    pub fn knows(&self, name: &str) -> bool {
        self.all().contains(&name)
    }
}

pub fn table(windows: &[Window], subsystems: &Subsystems) -> Vec<Value> {
    let all = merged(windows);
    subsystems
        .all()
        .into_iter()
        .filter_map(|name| row(windows, &all, subsystems, name))
        .collect()
}

fn row(windows: &[Window], all: &Window, subsystems: &Subsystems, name: &str) -> Option<Value> {
    let process = all.p.get(name);
    let heap = all.q.get(&format!("heap.{name}"));
    let operations: Vec<(&String, &Operation)> = all
        .o
        .iter()
        .filter(|(method, _)| subsystems.of_operation(method) == name)
        .collect();
    if process.is_none() && heap.is_none() && operations.is_empty() {
        return None;
    }
    let percents = cpu_percents(windows, name);
    let cpu_mean = process.and_then(|p| {
        p.cpu
            .filter(|_| p.w > 0)
            .map(|ms| round(ms as f64 / (p.w as f64 * 10.0)))
    });
    let last_segment = segments(windows, name).pop().unwrap_or_default();
    let footprint_slope = slope(&warmed(&last_segment, |p| p.fp.map(|fp| fp[1])));
    let per_second = |total: Option<u64>| {
        let seconds = process.map(|p| p.w).filter(|w| *w > 0)?;
        total.map(|total| total as f64 / seconds as f64)
    };
    let worst = operations
        .iter()
        .filter_map(|(method, op)| op.percentile(95).map(|latency| (*method, latency)))
        .max_by_key(|(_, latency)| (latency.ms(), matches!(latency, Latency::Over(_))));
    let counted = (!operations.is_empty()).then(|| {
        operations
            .iter()
            .fold((0u64, 0u64), |(n, errors), (_, op)| {
                (n + op.n, errors + op.errors())
            })
    });
    Some(json!({
        "subsystem": name,
        "cpuMeanPercent": cpu_mean,
        "cpuP95Percent": percentile_of(percents, 95).map(round),
        "footprintMb": process.and_then(|p| p.fp).map(|fp| fp[0]),
        "footprintMbPerHour": footprint_slope.map(|(value, _, _)| round(value)),
        "heapMb": heap.map(|gauge| round(gauge.l as f64 / MIB)),
        "writeMbPerHour": per_second(process.and_then(|p| p.wr)).map(|b| round(b * 3600.0 / MIB)),
        "wakeupsPerSecond": per_second(process.and_then(|p| p.wk)).map(round),
        "networkBytes": Value::Null,
        "requests": counted.map(|(n, _)| n),
        "errors": counted.map(|(_, errors)| errors),
        "worstP95": worst.map(|(method, latency)| json!({ "method": method, "latency": latency.text() })),
    }))
}

fn operations(all: &Window, subsystems: &Subsystems, name: &str) -> Vec<Value> {
    all.o
        .iter()
        .filter(|(method, _)| subsystems.of_operation(method) == name)
        .map(|(method, op)| {
            json!({
                "method": method,
                "count": op.n,
                "p50": op.percentile(50).map(Latency::text),
                "p95": op.percentile(95).map(Latency::text),
                "p99": op.percentile(99).map(Latency::text),
                "maxMs": op.x,
                "totalMs": op.s,
                "errors": op.e,
            })
        })
        .collect()
}

pub fn show(windows: &[Window], subsystems: &Subsystems, name: &str) -> Value {
    let all = merged(windows);
    let gauges: Map<String, Value> = all
        .q
        .iter()
        .filter(|(gauge, _)| subsystems.of_gauge_name(gauge) == name)
        .map(|(gauge, value)| (gauge.clone(), json!({ "last": value.l, "max": value.m })))
        .collect();
    json!({
        "subsystem": name,
        "coveredSeconds": all.w,
        "row": row(windows, &all, subsystems, name),
        "process": all.p.get(name),
        "operations": operations(&all, subsystems, name),
        "gauges": gauges,
    })
}

pub fn own(windows: &[Window]) -> Value {
    let all = merged(windows);
    let cost = all.own.filter(|_| all.w > 0);
    json!({
        "coveredSeconds": all.w,
        "workMs": cost.map(|own| own.us / 1000),
        "workPercent": cost.map(|own| round(own.us as f64 / (all.w as f64 * 10_000.0))),
        "bytesWritten": cost.map(|own| own.bytes),
        "bytesPerDay": cost.map(|own| own.bytes.saturating_mul(86_400) / all.w),
    })
}

fn slope_value(found: Option<(f64, f64, f64)>) -> Value {
    found.map_or(Value::Null, |(value, low, high)| {
        json!({ "perHour": round(value), "low90": round(low), "high90": round(high) })
    })
}

fn process_report(windows: &[Window], name: &str) -> Value {
    let found = segments(windows, name);
    let per_segment: Vec<Value> = found
        .iter()
        .map(|segment| {
            let footprint = warmed(segment, |p| p.fp.map(|fp| fp[1]));
            json!({
                "startMb": footprint.first().map(|(_, mb)| *mb),
                "endMb": footprint.last().map(|(_, mb)| *mb),
                "maxMb": footprint.iter().map(|(_, mb)| *mb).max(),
                "samples": footprint.len(),
                "footprintMb": slope_value(slope(&footprint)),
                "threads": slope_value(slope(&warmed(segment, |p| p.thr.map(|v| v[1])))),
                "handles": slope_value(slope(&warmed(segment, |p| p.h.map(|v| v[1])))),
            })
        })
        .collect();
    let all = merged(windows);
    let held = all.p.get(name);
    let per_day = |total: Option<u64>| {
        let seconds = held.map(|p| p.w).filter(|w| *w > 0)?;
        total.map(|bytes| round(bytes as f64 / MIB * 86_400.0 / seconds as f64))
    };
    let percents = cpu_percents(windows, name);
    let cpu_mean =
        (!percents.is_empty()).then(|| round(percents.iter().sum::<f64>() / percents.len() as f64));
    json!({
        "segments": per_segment,
        "restarts": found.len().saturating_sub(1),
        "cpuMeanPercent": cpu_mean,
        "cpuMaxPercent": percents.iter().copied().reduce(f64::max).map(round),
        "cpuP95Percent": percentile_of(percents, 95).map(round),
        "readMbPerDay": per_day(held.and_then(|p| p.rd)),
        "writeMbPerDay": per_day(held.and_then(|p| p.wr)),
    })
}

pub fn soak(
    windows: &[Window],
    since: u64,
    until: u64,
    only: Option<&str>,
    subsystems: &Subsystems,
    budget: Budget<'_>,
) -> Value {
    let all = merged(windows);
    let processes: Map<String, Value> = all
        .p
        .keys()
        .filter(|name| only.is_none_or(|wanted| wanted == name.as_str()))
        .map(|name| (name.clone(), process_report(windows, name)))
        .collect();
    let within = |from: u64, to: u64| {
        let part: Vec<Window> = windows
            .iter()
            .filter(|window| window.ts >= from && window.ts < to)
            .cloned()
            .collect();
        merged(&part)
    };
    let first = within(since, since.saturating_add(DRIFT_SPAN_MS));
    let last = within(until.saturating_sub(DRIFT_SPAN_MS), until);
    let drift: Vec<Value> = all
        .o
        .iter()
        .filter(|(method, _)| only.is_none_or(|wanted| wanted == subsystems.of_operation(method)))
        .map(|(method, op)| {
            json!({
                "method": method,
                "count": op.n,
                "errors": op.e,
                "p95First6h": first.o.get(method).and_then(|o| o.percentile(95)).map(Latency::text),
                "p95Last6h": last.o.get(method).and_then(|o| o.percentile(95)).map(Latency::text),
            })
        })
        .collect();
    let checked = all.q.get(budget.gauge).map(|gauge| {
        json!({
            "budgetMb": budget.megabytes,
            "maxMb": gauge.m,
            "pass": gauge.m <= budget.megabytes,
        })
    });
    let mut report = json!({
        "since": since,
        "until": until,
        "coveredSeconds": all.w,
        "gapSeconds": (until.saturating_sub(since) / 1000).saturating_sub(all.w),
        "processes": processes,
        "operations": drift,
        "overhead": own(windows),
    });
    report[budget.field] = json!(checked);
    report
}
