//! Measured runs: the time words a range is given in, the run and knob records, and the change
//! between two report tables.

use std::collections::BTreeMap;

use rightkit_time::DateTime;
use serde_json::{Map, Value, json};

/// Milliseconds in a span such as `15m`, `24h` or `7d`.
pub fn span(text: &str) -> Option<u64> {
    let unit = text.chars().last()?;
    let number: u64 = text.strip_suffix(unit)?.parse().ok()?;
    let seconds = match unit {
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        _ => return None,
    };
    number.checked_mul(seconds * 1000)
}

/// Epoch milliseconds for `now`, a span ago, or an ISO 8601 time; `None` for anything else.
pub fn moment(text: &str, now: u64) -> Option<u64> {
    if text == "now" {
        return Some(now);
    }
    if let Some(ago) = span(text) {
        return Some(now.saturating_sub(ago));
    }
    DateTime::parse_rfc3339(text)
        .and_then(|at| u64::try_from(at.unix_seconds()).ok())
        .map(|seconds| seconds.saturating_mul(1000))
}

/// The `start` records, each with `end`: the earlier of its planned end, once passed, and its
/// `stop` record; null while the run is open.
pub fn list(records: &[Value], now: u64) -> Vec<Value> {
    records
        .iter()
        .filter(|record| record["kind"] == "start")
        .map(|start| {
            let began = start["ts"].as_u64().unwrap_or(0);
            let planned = start["durationMs"]
                .as_u64()
                .map(|ms| began.saturating_add(ms))
                .filter(|end| *end <= now);
            let stopped = records
                .iter()
                .find(|record| record["kind"] == "stop" && record["id"] == start["id"])
                .and_then(|record| record["ts"].as_u64());
            let mut run = start.clone();
            run["end"] = json!(match (planned, stopped) {
                (Some(planned), Some(stopped)) => Some(planned.min(stopped)),
                (planned, stopped) => planned.or(stopped),
            });
            run
        })
        .collect()
}

/// The knob values in force at `at`: the values published now, with every later `knob` record
/// undone.
pub fn knobs_at(
    mut values: BTreeMap<String, Value>,
    records: &[Value],
    at: u64,
) -> BTreeMap<String, Value> {
    let mut seen: Vec<String> = Vec::new();
    for record in records {
        let Some(key) = record["key"].as_str() else {
            continue;
        };
        if record["kind"] != "knob"
            || record["ts"].as_u64().is_none_or(|ts| ts <= at)
            || seen.iter().any(|held| held == key)
        {
            continue;
        }
        seen.push(key.to_string());
        values.insert(key.to_string(), record["from"].clone());
    }
    values
}

/// Numeric change per subsystem from the `first` table's rows to the `second`'s.
pub fn deltas(first: &[Value], second: &[Value]) -> Vec<Value> {
    second
        .iter()
        .filter_map(|later| {
            let earlier = first
                .iter()
                .find(|row| row["subsystem"] == later["subsystem"])?;
            let mut change = Map::new();
            change.insert("subsystem".into(), later["subsystem"].clone());
            for (field, value) in later.as_object()? {
                if let (Some(now), Some(then)) = (value.as_f64(), earlier[field].as_f64()) {
                    change.insert(field.clone(), json!(((now - then) * 100.0).round() / 100.0));
                }
            }
            Some(Value::Object(change))
        })
        .collect()
}

/// The knobs whose value differs, as `{knob, a, b}`.
pub fn knob_changes(
    before: &BTreeMap<String, Value>,
    after: &BTreeMap<String, Value>,
) -> Vec<Value> {
    let mut keys: Vec<&String> = before.keys().chain(after.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|key| before.get(*key) != after.get(*key))
        .map(|key| json!({ "knob": key, "a": before.get(key), "b": after.get(key) }))
        .collect()
}
