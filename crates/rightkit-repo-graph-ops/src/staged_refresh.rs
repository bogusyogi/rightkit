//! The `pending` label for a staged repair (Blueprint work order 02.3).
//!
//! There is no full-build fallback for a valid graph. A change too large for one pass is applied
//! in bounded batches, and the dependents the batches have not reached yet are recorded in the
//! store's `watch_state` key `dependent_repairs_pending` (the side table the engine already keeps;
//! the choice the work order asks to record). While any remain, a reader's answer is labelled
//! `pending` with the paths still to come, and reverse answers say `lower_bound`.
//!
//! The batches of one large delta are staged in a single transaction and published once: the
//! `watch_state` key `staged_refresh_pending` is committed first, so readers of the unchanged
//! generation are labelled `pending` while the batches stage, and the publishing commit clears it.

use std::path::Path;

use serde_json::{json, Value};

use crate::store;
use crate::store_delta::{read_dependent_repairs, read_staged_refresh};

/// Paths listed on the label.
const MAX_LISTED: usize = 50;

/// The `pending` description for the store at `db_path`, or `None` when no repair is pending (or
/// the store cannot be read). Read-only. A repair is pending while dependents await their repair
/// batches, and while a staged refresh holds its batches in one open transaction: readers then see
/// the previous complete generation, labelled `pending` until the single commit publishes the new
/// one.
pub fn pending_label(db_path: &Path) -> Option<Value> {
    let connection = store::open_store_read_only(db_path).ok()?;
    let pending = read_dependent_repairs(&connection).ok()?;
    let staged = read_staged_refresh(&connection).ok()?;
    if pending.is_empty() && staged.is_empty() {
        return None;
    }
    let mut paths: Vec<&String> = staged.iter().chain(pending.paths.iter()).collect();
    paths.sort();
    paths.dedup();
    Some(json!({
        "state": "pending",
        "pendingPathCount": paths.len(),
        "pendingPaths": paths.iter().take(MAX_LISTED).collect::<Vec<_>>(),
        "completeness": "lower_bound",
    }))
}

/// Attach `stagedRepair` to an answer while a staged repair is pending.
pub fn attach(result: &mut Value, db_path: &Path) {
    if let (Some(label), Value::Object(object)) = (pending_label(db_path), result) {
        object.insert("stagedRepair".into(), label);
    }
}
