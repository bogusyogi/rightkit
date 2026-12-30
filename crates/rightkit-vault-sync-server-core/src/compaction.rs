//! Which log operations no device will need the ciphertext of again (S12).
//!
//! An operation is superseded when a later operation that every client accepts names its revision as
//! a parent. The rules below mirror `rightkit_vault_sync`'s derivation: if a client would refuse the
//! newer operation, the older one is still a head and must keep its body.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use rightkit_vault_sync::{DeviceId, OpKind, SignedOp};

use crate::auth::Scope;
use crate::error::Result;

/// One stored log row without its ciphertext.
#[derive(Clone, Debug)]
pub struct LogMeta {
    pub seq: u64,
    pub op: SignedOp,
    /// The row still holds a ciphertext.
    pub has_body: bool,
}

/// Log storage used by compaction.
#[async_trait(?Send)]
pub trait CompactionStore {
    /// Remember that `device`'s client accepts compacted rows.
    async fn record_log_reader(&self, scope: &Scope, device: &DeviceId) -> Result<()>;
    async fn load_log_readers(&self, scope: &Scope) -> Result<BTreeSet<DeviceId>>;
    /// Rows with `after < seq <= through`, in order, without ciphertext.
    async fn load_log_meta(
        &self,
        scope: &Scope,
        after: u64,
        through: u64,
        limit: usize,
    ) -> Result<Vec<LogMeta>>;
    /// Drop the ciphertext of these rows.
    async fn compact_log_rows(&self, scope: &Scope, seqs: &[u64]) -> Result<()>;
    /// Total `size_bytes` of rows whose ciphertext has been dropped.
    async fn load_freed_bytes(&self, scope: &Scope) -> Result<u64>;
}

/// The sequence numbers whose ciphertext may be dropped. `rows` is the log from its first entry, in
/// order, up to the position every active device has confirmed. `refused_author` answers for the
/// roster: clients refuse an operation outside its author's enrolment window even where the server
/// stored it (a revocation names a log position that can be behind the revoked device's last write).
pub fn superseded(rows: &[LogMeta], refused_author: impl Fn(&DeviceId, u64) -> bool) -> Vec<u64> {
    let mut last_counter: BTreeMap<&DeviceId, u64> = BTreeMap::new();
    // revision -> (row, accepted item)
    let mut nodes: BTreeMap<&str, &LogMeta> = BTreeMap::new();
    let mut replaced: BTreeSet<u64> = BTreeSet::new();
    for row in rows {
        let op = &row.op;
        if refused_author(&op.device, row.seq) {
            continue;
        }
        let last = last_counter.get(&op.device).copied().unwrap_or(0);
        if op.counter <= last {
            continue;
        }
        last_counter.insert(&op.device, op.counter);

        let mut parents = Vec::with_capacity(op.parents.len());
        for revision in &op.parents {
            match nodes.get(revision.as_str()) {
                Some(parent)
                    if parent.op.collection == op.collection && parent.op.item == op.item =>
                {
                    parents.push(*parent);
                }
                // A parent that is missing here, or of another item: clients do not apply this one.
                _ => break,
            }
        }
        let all_tombstones =
            !parents.is_empty() && parents.iter().all(|p| p.op.kind == OpKind::Delete);
        if parents.len() != op.parents.len()
            || nodes.contains_key(op.revision.as_str())
            || (op.kind == OpKind::Put && all_tombstones)
        {
            continue;
        }
        for parent in parents {
            if parent.has_body {
                replaced.insert(parent.seq);
            }
        }
        nodes.insert(op.revision.as_str(), row);
    }
    replaced.into_iter().collect()
}

/// SQL shared by the SQLite and D1 backends.
pub mod sql {
    pub const SCHEMA: &str = include_str!("sql/log_compaction.sql");

    pub const INSERT_READER: &str =
        "INSERT OR IGNORE INTO v2_log_readers (app, account_id, device) VALUES (?1, ?2, ?3)";
    pub const LOAD_READERS: &str =
        "SELECT device FROM v2_log_readers WHERE app = ?1 AND account_id = ?2";
    pub const LOAD_META: &str = "SELECT seq, op, ciphertext IS NOT NULL AS has_body FROM v2_log
         WHERE app = ?1 AND account_id = ?2 AND seq > ?3 AND seq <= ?4 ORDER BY seq ASC LIMIT ?5";
    /// `?3` is a JSON array of sequence numbers: one statement for many rows, because D1 limits the
    /// statements one request may run (50 on the free plan).
    pub const COMPACT_ROWS: &str = "UPDATE v2_log SET ciphertext = NULL
         WHERE app = ?1 AND account_id = ?2 AND seq IN (SELECT value FROM json_each(?3))";
    pub const FREED_BYTES: &str = "SELECT COALESCE(SUM(size_bytes), 0) AS n FROM v2_log
         WHERE app = ?1 AND account_id = ?2 AND ciphertext IS NULL AND size_bytes > 0";
    pub const ERASE_READERS: &str = "DELETE FROM v2_log_readers WHERE app = ?1 AND account_id = ?2";
}

#[cfg(test)]
mod tests {
    use rightkit_vault_sync::{DeviceKeys, OpDraft};

    use super::*;

    type Outcome = core::result::Result<(), rightkit_vault_sync::Error>;

    fn row(
        keys: &DeviceKeys,
        seq: u64,
        counter: u64,
        item: &str,
        kind: OpKind,
        parents: &[&LogMeta],
    ) -> core::result::Result<LogMeta, rightkit_vault_sync::Error> {
        let op = SignedOp::create(
            keys,
            OpDraft {
                account: "a",
                counter,
                collection: "c",
                item,
                parents: parents.iter().map(|p| p.op.revision.clone()).collect(),
                kind,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: match kind {
                    OpKind::Put => vec![1],
                    OpKind::Delete => Vec::new(),
                },
            },
        )?;
        Ok(LogMeta {
            seq,
            op,
            has_body: kind == OpKind::Put,
        })
    }

    #[test]
    fn a_replaced_or_deleted_revision_loses_its_body_and_a_head_keeps_it() -> Outcome {
        let keys = DeviceKeys::generate()?;
        let a = row(&keys, 1, 1, "x", OpKind::Put, &[])?;
        let b = row(&keys, 2, 2, "x", OpKind::Put, &[&a])?;
        let c = row(&keys, 3, 3, "y", OpKind::Put, &[])?;
        let d = row(&keys, 4, 4, "y", OpKind::Delete, &[&c])?;
        assert_eq!(superseded(&[a, b, c, d], |_, _| false), vec![1, 3]);
        Ok(())
    }

    #[test]
    fn a_change_clients_refuse_replaces_nothing() -> Outcome {
        let keys = DeviceKeys::generate()?;
        let a = row(&keys, 1, 5, "x", OpKind::Put, &[])?;
        // Counter not above the device's last.
        let stale = row(&keys, 2, 4, "x", OpKind::Put, &[&a])?;
        // Parent belongs to another item.
        let other = row(&keys, 3, 6, "y", OpKind::Put, &[&a])?;
        // One parent is not in the log.
        let absent = row(&keys, 99, 1, "x", OpKind::Put, &[])?;
        let orphan = row(&keys, 4, 7, "x", OpKind::Put, &[&a, &absent])?;
        assert!(superseded(&[a.clone(), stale, other, orphan], |_, _| false).is_empty());
        // A put over a tombstone does not apply, so the tombstone stays the head.
        let gone = row(&keys, 2, 6, "x", OpKind::Delete, &[&a])?;
        let back = row(&keys, 3, 7, "x", OpKind::Put, &[&gone])?;
        assert_eq!(superseded(&[a, gone, back], |_, _| false), vec![1]);
        Ok(())
    }

    /// Device B is revoked at log position 1 but its write at position 2 reached the server first.
    #[test]
    fn a_write_clients_refuse_for_revocation_replaces_nothing() -> Outcome {
        let a_keys = DeviceKeys::generate()?;
        let b_keys = DeviceKeys::generate()?;
        let first = row(&a_keys, 1, 1, "x", OpKind::Put, &[])?;
        let late = row(&b_keys, 2, 1, "x", OpKind::Put, &[&first])?;
        let revoked_at_1 = |device: &DeviceId, seq: u64| device == b_keys.id() && seq > 1;
        assert!(superseded(&[first.clone(), late.clone()], revoked_at_1).is_empty());
        assert_eq!(superseded(&[first, late], |_, _| false), vec![1]);
        Ok(())
    }
}
