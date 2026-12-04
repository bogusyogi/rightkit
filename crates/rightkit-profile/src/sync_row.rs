//! Profile rows as sync carries them (ME-4): one row per entry or proposal, with a JSON body the other computer can apply.

use crate::entry::Entry;
use crate::profile::{ProfileState, Rejected};
use serde_json::{json, Value};

/// The schema number of a synced profile row's body.
pub const SYNC_SCHEMA: u32 = 1;

/// One profile row: `kind` is `entry` or `proposal`, `key` the entry id or the proposal id, `body` the JSON
/// `{"kind", "key", "entry"}`. Times are Unix milliseconds.
#[derive(Debug, Clone)]
pub struct SyncRow {
    pub kind: &'static str,
    pub key: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub body: Vec<u8>,
}

/// An entry as JSON (`null` if it cannot be encoded).
pub fn entry_json(entry: &Entry) -> Value {
    serde_json::to_value(entry).unwrap_or(Value::Null)
}

/// The body of one row.
pub fn sync_body(kind: &str, key: &str, entry: &Entry) -> Vec<u8> {
    json!({ "kind": kind, "key": key, "entry": entry_json(entry) })
        .to_string()
        .into_bytes()
}

/// The body of a rejection row: `{"kind": "rejection", "key", "rejection"}`, `key` the proposal id.
pub fn rejection_body(key: &str, rejected: &Rejected) -> Vec<u8> {
    let rejection = serde_json::to_value(rejected).unwrap_or(Value::Null);
    json!({ "kind": "rejection", "key": key, "rejection": rejection })
        .to_string()
        .into_bytes()
}

/// Every entry, then every proposal, then every rejected proposal, as rows.
pub fn rows(state: &ProfileState) -> Vec<SyncRow> {
    let mut rows = Vec::new();
    for (key, entry) in &state.entries {
        rows.push(SyncRow {
            kind: "entry",
            key: key.clone(),
            created_ms: entry.created_at,
            updated_ms: entry.updated_at,
            body: sync_body("entry", key, entry),
        });
    }
    for (key, entry) in &state.proposals {
        rows.push(SyncRow {
            kind: "proposal",
            key: key.clone(),
            created_ms: entry.created_at,
            updated_ms: entry.updated_at,
            body: sync_body("proposal", key, entry),
        });
    }
    for (key, rejected) in &state.rejected {
        rows.push(SyncRow {
            kind: "rejection",
            key: key.clone(),
            created_ms: rejected.rejected_at,
            updated_ms: rejected.rejected_at,
            body: rejection_body(key, rejected),
        });
    }
    rows
}

/// The body of an edit row that records the revision it was made on.
pub fn edit_body(kind: &str, key: &str, entry: &Entry, base_updated_ms: i64) -> Vec<u8> {
    json!({ "kind": kind, "key": key, "entry": entry_json(entry), "base": base_updated_ms })
        .to_string()
        .into_bytes()
}

/// The revision a row's edit was made on, if the row names one.
pub fn base_of(body: &[u8]) -> Option<i64> {
    serde_json::from_slice::<Value>(body)
        .ok()?
        .get("base")?
        .as_i64()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Admitted,
    Stale { current_ms: i64 },
}

/// Admits an edit of an entry only against the revision it was made on: the base must equal the held
/// entry's `updated_at`, or be 0 when no entry is held.
pub fn admit_edit(state: &ProfileState, key: &str, base_updated_ms: i64) -> Admission {
    match state.entries.get(key) {
        Some(held) if held.updated_at != base_updated_ms => Admission::Stale {
            current_ms: held.updated_at,
        },
        None if base_updated_ms != 0 => Admission::Stale { current_ms: 0 },
        _ => Admission::Admitted,
    }
}
