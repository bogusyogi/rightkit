//! A saved storage scan cut down to what a caller reads at a glance. The host supplies the
//! sentences and words the ages.

use std::cmp::Reverse;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The sentences a summary carries.
#[derive(Clone, Copy, Debug)]
pub struct SummaryWords<'a> {
    /// Why there is nothing to summarise.
    pub never_scanned: &'a str,
    /// What the figures are as of.
    pub note: &'a str,
    /// Why the growth could not be read.
    pub no_growth: &'a str,
}

fn is_summary(row: &Value) -> bool {
    row["summary"].as_bool().unwrap_or(false)
}

/// The first `top` of what grew and what shrank.
pub fn growth_summary(growth: &Value, top: usize) -> Value {
    let pick = |key: &str| -> Vec<Value> {
        growth[key]
            .as_array()
            .map(|items| items.iter().take(top).cloned().collect())
            .unwrap_or_default()
    };
    json!({
        "available": growth["available"].as_bool().unwrap_or(false),
        "since": growth["since"],
        "reason": growth["reason"],
        "grown": pick("grown"),
        "shrunk": pick("shrunk"),
    })
}

/// `status` is the scan status, `saved` the last scan (anything but an object when there is
/// none) and `growth` the growth report, `None` when it could not be read.
pub fn scan_summary(
    status: &Value,
    saved: &Value,
    growth: Option<&Value>,
    top: usize,
    words: &SummaryWords<'_>,
    age_text: impl Fn(u64) -> String,
) -> Value {
    let growth = growth.map_or_else(
        || json!({"available": false, "reason": words.no_growth}),
        |value| growth_summary(value, top),
    );
    let running = status["running"].clone();
    let Some(view) = saved.as_object() else {
        return json!({
            "saved": false,
            "running": running,
            "reason": words.never_scanned,
            "growth": growth,
        });
    };
    let rows: Vec<Value> = view
        .get("rows")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut folders: Vec<&Value> = rows
        .iter()
        .filter(|row| row["is_dir"].as_bool().unwrap_or(false) && !is_summary(row))
        .collect();
    folders.sort_by_key(|row| Reverse(row["bytes"].as_u64().unwrap_or(0)));
    let largest: Vec<Value> = folders
        .iter()
        .take(top)
        .map(|row| {
            json!({
                "name": row["name"],
                "path": row["path"],
                "bytes": row["bytes"],
                "modified": row["modified"],
            })
        })
        .collect();
    let smaller_files_bytes = rows
        .iter()
        .find(|row| is_summary(row))
        .map(|row| row["bytes"].clone())
        .unwrap_or(json!(0));
    let total = view.get("volume_total").and_then(Value::as_u64);
    let free = view.get("volume_free").and_then(Value::as_u64);
    let free_percent = match (total, free) {
        (Some(t), Some(f)) if t > 0 => Some((f as f64 * 1000.0 / t as f64).round() / 10.0),
        _ => None,
    };
    let volume_source: Value = if total.is_some() {
        json!("df")
    } else {
        Value::Null
    };
    let age_seconds = status["age_seconds"].as_u64().or_else(|| {
        let at = view.get("scanned_at").and_then(Value::as_u64)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        Some(now.saturating_sub(at))
    });
    let flag = |key: &str| view.get(key).and_then(Value::as_bool).unwrap_or(false);
    json!({
        "saved": true,
        "root": view.get("root"),
        "root_label": view.get("root_label"),
        "scanned_at": view.get("scanned_at"),
        "age_seconds": age_seconds,
        "age_text": age_seconds.map(age_text),
        "from_snapshot": view.get("from_snapshot"),
        "live_refresh": status["live_refresh"],
        "running": running,
        "running_root": status["running_root"],
        "note": words.note,
        "volume": {
            "source": volume_source,
            "total_bytes": total,
            "free_bytes": free,
            "free_percent": free_percent,
        },
        "coverage": {
            "complete": !flag("incomplete"),
            "limited": flag("limited"),
            "needs_access": flag("needs_access"),
            "unread_items": view.get("unread").and_then(Value::as_u64).unwrap_or(0),
            "total_children": view.get("total_children"),
            "listed_children": rows.len(),
            "listed_bytes": rows.iter().map(|row| row["bytes"].as_u64().unwrap_or(0)).sum::<u64>(),
        },
        "largest_folders": largest,
        "smaller_files_bytes": smaller_files_bytes,
        "growth": growth,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS: SummaryWords<'_> = SummaryWords {
        never_scanned: "never",
        note: "note",
        no_growth: "none",
    };

    #[test]
    fn the_largest_folders_leave_out_files_and_the_summary_row() {
        let saved = json!({"rows": [
            {"name": "a", "is_dir": true, "bytes": 1},
            {"name": "f", "is_dir": false, "bytes": 9},
            {"name": "rest", "is_dir": true, "summary": true, "bytes": 7},
            {"name": "b", "is_dir": true, "bytes": 2},
        ]});
        let out = scan_summary(&json!({}), &saved, None, 5, &WORDS, |_| String::new());
        assert_eq!(out["largest_folders"][0]["name"], "b");
        assert_eq!(out["largest_folders"][1]["name"], "a");
        assert_eq!(out["smaller_files_bytes"], 7);
        assert_eq!(out["growth"]["reason"], "none");
    }
}

/// A serialized report's folders, largest attributed allocation first, as
/// `(path, (logical bytes, attributed bytes))`.
pub fn rank_folders(folders: &[serde_json::Value]) -> Vec<(String, (u64, u64))> {
    let mut by_path = std::collections::BTreeMap::<String, (u64, u64)>::new();
    for f in folders {
        if let Some(path) = f["path"].as_str() {
            by_path.insert(
                path.to_string(),
                (
                    f["logical_bytes"].as_u64().unwrap_or(0),
                    f["attributed_allocation_bytes"].as_u64().unwrap_or(0),
                ),
            );
        }
    }
    let mut ranked: Vec<_> = by_path.into_iter().collect();
    ranked.sort_by(|a, b| b.1.1.cmp(&a.1.1).then_with(|| a.0.cmp(&b.0)));
    ranked
}

/// What a finding says deleting it would free.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reclaim {
    Between(u64, u64),
    AtLeast(u64),
    Unknown,
}

/// The lower and upper bytes of a scan's `accounting.reclaim`, only when the scan bounded them:
/// no other state claims a range.
pub fn bounded_reclaim(reclaim: &serde_json::Value) -> Option<(Option<u64>, Option<u64>)> {
    (reclaim["state"].as_str() == Some("Bounded")).then(|| {
        (
            reclaim["lower_bytes"].as_u64(),
            reclaim["upper_bytes"].as_u64(),
        )
    })
}

/// Reads a serialized finding's deletion estimate.
pub fn reclaim_estimate(finding: &serde_json::Value) -> Reclaim {
    match (
        finding["deletion_estimate_lower"].as_u64(),
        finding["deletion_estimate_upper"].as_u64(),
    ) {
        (Some(l), Some(u)) => Reclaim::Between(l, u),
        (Some(l), None) => Reclaim::AtLeast(l),
        (None, _) => Reclaim::Unknown,
    }
}

#[cfg(test)]
mod reclaim_tests {
    use super::*;

    #[test]
    fn only_a_bounded_reclaim_claims_a_range() {
        let bounded = serde_json::json!({"state": "Bounded", "lower_bytes": 1, "upper_bytes": 9});
        assert_eq!(bounded_reclaim(&bounded), Some((Some(1), Some(9))));
        let unknown = serde_json::json!({"state": "Unknown", "lower_bytes": 1, "upper_bytes": 9});
        assert_eq!(bounded_reclaim(&unknown), None);
    }
}
