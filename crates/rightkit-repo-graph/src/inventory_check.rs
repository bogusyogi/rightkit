//! The read-only inventory check for reverse questions when no resident runs (Blueprint work
//! order 02.12).
//!
//! Callers, impact and changes depend on the whole inventory, because a new caller can appear in
//! any file. With a resident, healthy intake is the evidence that no file changed unseen. With
//! none, the one-shot call compares the size and modification time of every indexed file with
//! `file_state`, asks Git for the dirty and untracked lists, and re-hashes any file that differs,
//! inside a budget of 300 ms. If nothing differs, the cause `inventory_unverified` is dropped. If
//! something differs, the stale paths are named. If the budget runs out, the answer stays
//! `lower_bound` and says why.
//!
//! The check reads and never writes. A size and time match is strong evidence and not proof, so
//! the label says `inventory: stat`, and such an answer can never be `exact`.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::freshness::{stable_read_with_limit, StableReadError, MAX_SOURCE_FILE_BYTES};
use crate::store;

/// Proposed budget for the whole check.
pub const BUDGET: Duration = Duration::from_millis(300);
/// Modification times are stored as fractional milliseconds; equal within this tolerance.
const MTIME_TOLERANCE_MS: f64 = 1.0;
/// Stale paths listed on the answer.
const MAX_LISTED: usize = 50;

/// Where the check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Nothing differs from the index.
    Unchanged,
    /// At least one indexed file changed or vanished, or a new file appeared.
    Changed,
    /// The budget ran out, or a file could not be read stably, before the check finished.
    BudgetExhausted,
    /// The store or Git could not be read; nothing was verified.
    Unavailable,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Changed => "changed",
            Self::BudgetExhausted => "budget_exhausted",
            Self::Unavailable => "unavailable",
        }
    }
}

/// The outcome of one check.
#[derive(Debug, Clone, PartialEq)]
pub struct InventoryCheck {
    pub state: State,
    pub stale_paths: Vec<String>,
    pub indexed: usize,
    pub matched_by_stat: usize,
    pub rehashed: usize,
}

impl InventoryCheck {
    fn unavailable() -> Self {
        Self {
            state: State::Unavailable,
            stale_paths: Vec::new(),
            indexed: 0,
            matched_by_stat: 0,
            rehashed: 0,
        }
    }

    /// `stat` when any file was accepted on size and time alone, else `hashed`. Never `exact`.
    pub fn basis(&self) -> &'static str {
        if self.matched_by_stat > 0 {
            "stat"
        } else {
            "hashed"
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "state": self.state.as_str(),
            "inventory": self.basis(),
            "stalePaths": self.stale_paths.iter().take(MAX_LISTED).collect::<Vec<_>>(),
            "stalePathCount": self.stale_paths.len(),
            "indexed": self.indexed,
            "matchedByStat": self.matched_by_stat,
            "rehashed": self.rehashed,
            "budgetMs": BUDGET.as_millis() as u64,
        })
    }
}

/// Modification time of `path` in fractional milliseconds since the Unix epoch, as `file_state`
/// stores it.
pub fn mtime_ms(path: &Path) -> Option<f64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let elapsed = modified.duration_since(UNIX_EPOCH).ok()?;
    Some(elapsed.as_secs_f64() * 1000.0)
}

fn normalize(hash: &str) -> String {
    if hash.starts_with("xxh128:") {
        hash.to_owned()
    } else {
        format!("xxh128:{hash}")
    }
}

struct Indexed {
    path: String,
    digest: String,
    size: Option<i64>,
    mtime_ms: Option<f64>,
}

fn read_indexed(db_path: &Path) -> Option<Vec<Indexed>> {
    let connection = store::open_store_read_only(db_path).ok()?;
    let mut statement = connection
        .prepare(
            "SELECT f.path, COALESCE(s.content_digest, f.content_hash), s.size, s.mtime_ms \
             FROM files f LEFT JOIN file_state s ON s.path = f.path \
             WHERE f.content_hash IS NOT NULL",
        )
        .ok()?;
    let mut rows = statement.query([]).ok()?;
    let mut indexed = Vec::new();
    while let Some(row) = rows.next().ok()? {
        indexed.push(Indexed {
            path: row.get(0).ok()?,
            digest: row.get::<_, String>(1).ok().map(|d| normalize(&d))?,
            size: row.get(2).ok()?,
            mtime_ms: row.get(3).ok()?,
        });
    }
    Some(indexed)
}

/// Run the check against the store at `db_path` for the repository at `root`. Read-only.
pub fn run(root: &Path, db_path: &Path, budget: Duration) -> InventoryCheck {
    let started = Instant::now();
    let Some(indexed) = read_indexed(db_path) else {
        return InventoryCheck::unavailable();
    };
    let Some(dirty) = crate::dirty_files::status_entries(root) else {
        return InventoryCheck::unavailable();
    };
    let mut check = InventoryCheck {
        state: State::Unchanged,
        stale_paths: Vec::new(),
        indexed: indexed.len(),
        matched_by_stat: 0,
        rehashed: 0,
    };
    let mut stale: BTreeSet<String> = BTreeSet::new();
    let mut exhausted = false;
    let known: BTreeSet<&str> = indexed.iter().map(|item| item.path.as_str()).collect();
    for item in &indexed {
        if started.elapsed() >= budget {
            exhausted = true;
            break;
        }
        let absolute = root.join(&item.path);
        let Ok(metadata) = std::fs::metadata(&absolute) else {
            stale.insert(item.path.clone());
            continue;
        };
        let stat_matches = item.size == Some(metadata.len() as i64)
            && match (item.mtime_ms, mtime_ms(&absolute)) {
                (Some(stored), Some(actual)) => (stored - actual).abs() <= MTIME_TOLERANCE_MS,
                _ => false,
            };
        if stat_matches {
            check.matched_by_stat += 1;
            continue;
        }
        match stable_read_with_limit(&absolute, MAX_SOURCE_FILE_BYTES) {
            Ok(read) if !read.unstable => {
                check.rehashed += 1;
                if read.content_digest != item.digest {
                    stale.insert(item.path.clone());
                }
            }
            Err(StableReadError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                stale.insert(item.path.clone());
            }
            _ => exhausted = true,
        }
    }
    // Git's dirty and untracked lists: a path the index does not hold is a possible new caller.
    let ignore = crate::graph::RepoIgnore::for_root(root);
    for entry in dirty {
        let leaf = entry.path.rsplit('/').next().unwrap_or(&entry.path);
        if known.contains(entry.path.as_str()) {
            continue;
        }
        if entry.status == "deleted" || ignore.file_ignored(&entry.path, leaf) {
            continue;
        }
        stale.insert(entry.path);
    }
    check.stale_paths = stale.into_iter().collect();
    check.state = if !check.stale_paths.is_empty() {
        State::Changed
    } else if exhausted {
        State::BudgetExhausted
    } else {
        State::Unchanged
    };
    check
}

/// The causes this check adds to or removes from a reverse answer's completeness: `inventory
/// unverified` is dropped only when nothing differs, a changed inventory is named, and a budget
/// overrun says why. Returns `(keeps_inventory_unverified, extra_cause)`.
pub fn causes(check: Option<&Value>) -> (bool, Option<&'static str>) {
    match check
        .and_then(|value| value.get("state"))
        .and_then(Value::as_str)
    {
        Some("unchanged") => (false, None),
        Some("changed") => (true, Some("inventory_changed")),
        Some("budget_exhausted") => (true, Some("inventory_check_budget_exhausted")),
        _ => (true, None),
    }
}

/// Attach `inventoryCheck` to a reverse answer. Skipped when the caller sets
/// `input.inventoryCheck` to `false`.
pub fn attach(result: &mut Value, root: &Path, db_path: &Path) {
    let check = run(root, db_path, BUDGET);
    if let Value::Object(object) = result {
        object.insert("inventoryCheck".into(), check.to_value());
    }
}
