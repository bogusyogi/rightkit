//! Structural diff of two timelines.

use std::collections::BTreeMap;

use rightkit_timeline::TimelineStore;
use serde::Serialize;
use serde_json::Value;

const MAX_DIFF_ENTRIES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffChange {
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiffEntry {
    pub path: String,
    pub change: DiffChange,
    pub before: Option<Value>,
    pub after: Option<Value>,
}

fn flatten(v: &Value, path: &str, out: &mut BTreeMap<String, Value>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                flatten(x, &format!("{path}.{k}"), out);
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                let key = x
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| i.to_string());
                flatten(x, &format!("{path}[{key}]"), out);
            }
        }
        leaf => {
            out.insert(path.to_string(), leaf.clone());
        }
    }
}

/// Changed paths, sorted, at most 500, and whether more were left out. Arrays of
/// objects with an `id` are keyed by it.
pub fn timeline_diff(before: &TimelineStore, after: &TimelineStore) -> (Vec<DiffEntry>, bool) {
    let mut a = BTreeMap::new();
    let mut b = BTreeMap::new();
    flatten(
        &serde_json::to_value(before.timeline()).expect("timeline serializes"),
        "",
        &mut a,
    );
    flatten(
        &serde_json::to_value(after.timeline()).expect("timeline serializes"),
        "",
        &mut b,
    );
    let mut out = Vec::new();
    for (path, old) in &a {
        match b.get(path) {
            None => out.push(DiffEntry {
                path: path.clone(),
                change: DiffChange::Removed,
                before: Some(old.clone()),
                after: None,
            }),
            Some(new) if new != old => out.push(DiffEntry {
                path: path.clone(),
                change: DiffChange::Changed,
                before: Some(old.clone()),
                after: Some(new.clone()),
            }),
            _ => {}
        }
    }
    for (path, new) in &b {
        if !a.contains_key(path) {
            out.push(DiffEntry {
                path: path.clone(),
                change: DiffChange::Added,
                before: None,
                after: Some(new.clone()),
            });
        }
    }
    out.sort_by(|x, y| x.path.cmp(&y.path));
    let truncated = out.len() > MAX_DIFF_ENTRIES;
    out.truncate(MAX_DIFF_ENTRIES);
    (out, truncated)
}
