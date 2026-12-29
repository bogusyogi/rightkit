//! Answer-time hash verification (Blueprint work order 02.5).
//!
//! Before an answer returns, the files it cites are re-hashed from disk, inside a budget of 250 ms,
//! 200 files and 8 MB. A cited file whose bytes differ from the indexed hash is `stale`; files
//! beyond the budget, or that cannot be read stably, are counted as `unverified: N`. The check
//! reads and never writes. It hashes content, so a same-size, same-time edit is caught.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::freshness::{stable_read_with_limit, StableReadError};
use crate::identity::content_digest;

pub const BUDGET: Duration = Duration::from_millis(250);
pub const MAX_FILES: usize = 200;
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Largest number of JSON values inspected while collecting cited paths.
const WALK_LIMIT: usize = 200_000;

/// A cited file and the hash the index holds for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cited {
    pub path: String,
    pub hash: String,
}

/// The result of one verification pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verification {
    pub cited: usize,
    pub fresh: usize,
    pub stale: Vec<String>,
    pub unverified: usize,
}

fn normalize(hash: &str) -> String {
    if hash.starts_with("xxh128:") {
        hash.to_owned()
    } else {
        format!("xxh128:{hash}")
    }
}

/// Collect every `(path, contentHash)` pair an answer carries, from evidence entries and nodes.
/// One entry per path; a path cited with two different hashes keeps the first.
pub fn cited_from_result(result: &Value) -> Vec<Cited> {
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    let mut stack: Vec<&Value> = vec![result];
    let mut budget = WALK_LIMIT;
    while let Some(value) = stack.pop() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        match value {
            Value::Object(map) => {
                if let (Some(Value::String(path)), Some(Value::String(hash))) =
                    (map.get("path"), map.get("contentHash"))
                {
                    if !hash.is_empty() {
                        found
                            .entry(path.replace('\\', "/"))
                            .or_insert_with(|| normalize(hash));
                    }
                }
                stack.extend(map.values());
            }
            Value::Array(items) => stack.extend(items.iter()),
            _ => {}
        }
    }
    found
        .into_iter()
        .map(|(path, hash)| Cited { path, hash })
        .collect()
}

/// Re-hash `cited` under the budget. Files past a limit are counted unverified, in order.
pub fn verify(
    root: &Path,
    cited: &[Cited],
    budget: Duration,
    max_files: usize,
    max_bytes: u64,
) -> Verification {
    let started = Instant::now();
    let mut outcome = Verification {
        cited: cited.len(),
        ..Verification::default()
    };
    let mut bytes_left = max_bytes;
    for (index, item) in cited.iter().enumerate() {
        if index >= max_files || started.elapsed() >= budget || bytes_left == 0 {
            outcome.unverified += cited.len() - index;
            break;
        }
        let Some(relative) = crate::dirty_files::safe_relative(&item.path) else {
            outcome.unverified += 1;
            continue;
        };
        match stable_read_with_limit(&root.join(&relative), bytes_left) {
            Ok(read) if !read.unstable => {
                bytes_left = bytes_left.saturating_sub(read.bytes.len() as u64);
                if read.content_digest == item.hash {
                    outcome.fresh += 1;
                } else {
                    outcome.stale.push(item.path.clone());
                }
            }
            Ok(_) => outcome.unverified += 1,
            Err(StableReadError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                outcome.stale.push(item.path.clone());
            }
            Err(_) => outcome.unverified += 1,
        }
    }
    outcome
}

/// JSON form carried on the answer as `citedHashCheck`.
pub fn to_value(outcome: &Verification) -> Value {
    json!({
        "cited": outcome.cited,
        "verifiedFresh": outcome.fresh,
        "stale": outcome.stale,
        "unverified": outcome.unverified,
        "budget": {"ms": BUDGET.as_millis() as u64, "files": MAX_FILES, "bytes": MAX_BYTES},
    })
}

/// Verify the files `result` cites and attach `citedHashCheck`. An answer that cites nothing is
/// left alone.
pub fn attach(result: &mut Value, root: &Path) {
    let cited = cited_from_result(result);
    if cited.is_empty() {
        return;
    }
    let outcome = verify(root, &cited, BUDGET, MAX_FILES, MAX_BYTES);
    if let Value::Object(object) = result {
        object.insert("citedHashCheck".into(), to_value(&outcome));
    }
}

/// Refine the receipt-derived freshness with the answer-time check. The label never claims more
/// than the stricter of the two: a stale receipt stays stale, an unverified file keeps the label
/// off `fresh`, and `fresh` needs every cited file re-hashed equal.
pub fn refine(base: Value, check: &Value) -> Value {
    let stale: Vec<Value> = check
        .get("stale")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let unverified = check.get("unverified").and_then(Value::as_u64).unwrap_or(0);
    let cited = check.get("cited").and_then(Value::as_u64).unwrap_or(0);
    let fresh = check
        .get("verifiedFresh")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let base_state = base
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    if !stale.is_empty() {
        let mut paths: Vec<Value> = base
            .get("stalePaths")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for path in stale {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        // The receipt's list may have been cut to fit a page; its count was not.
        let counted = base.get("stalePathCount").and_then(Value::as_u64);
        let count = counted.unwrap_or(0).max(paths.len() as u64);
        return json!({
            "state": "stale", "stalePathCount": count, "stalePaths": paths,
            "unverified": unverified, "verifiedBy": "answer_time_hash",
        });
    }
    if base_state == "stale" {
        let mut kept = base;
        if let Some(object) = kept.as_object_mut() {
            object.insert("unverified".into(), json!(unverified));
        }
        return kept;
    }
    if unverified > 0 {
        return json!({
            "state": "unverified", "unverified": unverified, "verifiedFresh": fresh,
            "reason": "answer_time_budget", "verifiedBy": "answer_time_hash",
        });
    }
    if cited > 0 && fresh == cited && base_state != "unverified" {
        return json!({"state": "fresh", "unverified": 0, "verifiedBy": "answer_time_hash"});
    }
    base
}

/// Hash `bytes` the way the index does, for fixtures and callers outside this module.
pub fn index_hash(bytes: &[u8]) -> String {
    content_digest(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_cited_paths_once() {
        let result = json!({"nodes": [
            {"evidence": [{"path": "src/a.rs", "contentHash": "xxh128:aa"}]},
            {"evidence": [{"path": "src/a.rs", "contentHash": "xxh128:aa"}]},
            {"path": "src/b.rs", "contentHash": "bb"}
        ]});
        let cited = cited_from_result(&result);
        assert_eq!(cited.len(), 2);
        assert_eq!(cited[1].hash, "xxh128:bb");
    }

    #[test]
    fn same_size_edit_is_stale_and_budget_overrun_is_unverified() {
        let dir = std::env::temp_dir().join(format!("rk-verify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("a.txt"), b"aaaa").expect("write a");
        std::fs::write(dir.join("b.txt"), b"bbbb").expect("write b");
        let cited = vec![
            Cited {
                path: "a.txt".into(),
                hash: index_hash(b"aaaa"),
            },
            Cited {
                path: "b.txt".into(),
                hash: index_hash(b"bbbX"),
            },
        ];
        let outcome = verify(&dir, &cited, BUDGET, MAX_FILES, MAX_BYTES);
        assert_eq!(outcome.fresh, 1);
        assert_eq!(outcome.stale, vec!["b.txt".to_owned()]);
        let forced = verify(&dir, &cited, BUDGET, 1, MAX_BYTES);
        assert_eq!(forced.unverified, 1);
        let label = refine(json!({"state": "fresh"}), &to_value(&forced));
        assert_eq!(label["state"], "unverified");
        assert_eq!(label["unverified"], 1);
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
