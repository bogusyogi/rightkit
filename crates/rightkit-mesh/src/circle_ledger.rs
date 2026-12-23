//! The revocations a device holds, with the state of each wipe it ordered. The host owns where
//! the ledger is stored, the lock around it and the retry timing.

use serde::{Deserialize, Serialize};

use crate::circle::{RevokeRecord, WipeAck, WipeLedgerEntry, WipeNotice, WipeStatus};

#[derive(Clone, Serialize, Deserialize)]
pub struct WipeRow {
    pub record: RevokeRecord,
    pub notice: WipeNotice,
    pub issued_here: bool,
    pub ack: Option<WipeAck>,
    pub tries: u32,
    pub last_try_ms: u64,
}

fn endpoint_key(text: &str) -> Option<[u8; 32]> {
    rightkit_fs::digest::unhex(text)?.try_into().ok()
}

impl WipeRow {
    pub fn status(&self) -> WipeStatus {
        let mut entry = WipeLedgerEntry::issued(self.notice.clone());
        if let (Some(ack), Some(key)) = (&self.ack, endpoint_key(&self.notice.target_endpoint)) {
            return match entry.record_ack(&key, ack) {
                Ok(status) => status,
                Err(_) => WipeStatus::Pending,
            };
        }
        entry.status()
    }

    /// Keep an acknowledgement that answers this row's notice. `false` when it does not.
    pub fn take_ack(&mut self, ack: WipeAck) -> bool {
        let Some(key) = endpoint_key(&self.notice.target_endpoint) else {
            return false;
        };
        let mut entry = WipeLedgerEntry::issued(self.notice.clone());
        if entry.record_ack(&key, &ack).is_err() {
            return false;
        }
        if self.status() == WipeStatus::Pending {
            self.ack = Some(ack);
        }
        true
    }

    /// Whether another try is due: the wait starts at `first_wait_ms` and doubles per try up to
    /// `cap_ms`.
    pub fn due(&self, now: u64, first_wait_ms: u64, cap_ms: u64) -> bool {
        let wait = first_wait_ms
            .saturating_mul(1u64 << self.tries.min(12))
            .min(cap_ms);
        now >= self.last_try_ms.saturating_add(wait)
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct WipeLedger {
    pub revision: u64,
    pub key_epoch: u64,
    pub rows: Vec<WipeRow>,
}

impl WipeLedger {
    pub fn row(&self, device_id: &str) -> Option<&WipeRow> {
        self.rows
            .iter()
            .find(|row| row.record.target_device_id == device_id)
    }

    /// Replace the target's row. `revision` and `key_epoch` never go back.
    pub fn upsert(&mut self, row: WipeRow) {
        self.revision = self.revision.max(row.record.membership_revision.0);
        self.key_epoch = self.key_epoch.max(row.record.key_epoch);
        self.rows
            .retain(|held| held.record.target_device_id != row.record.target_device_id);
        self.rows.push(row);
        self.rows
            .sort_by_key(|held| held.record.membership_revision.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::circle::MembershipRevision;

    fn row(device: &str, revision: u64, key_epoch: u64) -> WipeRow {
        let record = RevokeRecord {
            target_device_id: device.into(),
            target_endpoint: "ab".repeat(32),
            revoked_by: "owner".into(),
            issued_ms: 10,
            membership_revision: MembershipRevision(revision),
            key_epoch,
        };
        WipeRow {
            notice: WipeNotice::for_record(&record),
            record,
            issued_here: true,
            ack: None,
            tries: 0,
            last_try_ms: 1_000,
        }
    }

    #[test]
    fn upsert_replaces_the_target_and_never_lowers_the_counters() {
        let mut ledger = WipeLedger::default();
        ledger.upsert(row("b", 5, 3));
        ledger.upsert(row("a", 2, 1));
        ledger.upsert(row("b", 1, 1));
        assert_eq!(
            (ledger.revision, ledger.key_epoch, ledger.rows.len()),
            (5, 3, 2)
        );
        assert_eq!(ledger.rows[0].record.target_device_id, "b");
    }

    #[test]
    fn the_wait_doubles_up_to_the_cap() {
        let mut held = row("a", 1, 1);
        assert!(!held.due(1_099, 100, 400));
        assert!(held.due(1_100, 100, 400));
        held.tries = 9;
        assert!(!held.due(1_399, 100, 400));
        assert!(held.due(1_400, 100, 400));
    }

    #[test]
    fn an_acknowledgement_for_another_notice_is_not_taken() {
        let mut held = row("a", 1, 1);
        let ack = WipeAck {
            target_device_id: "a".into(),
            target_endpoint: held.notice.target_endpoint.clone(),
            notice_issued_ms: held.notice.issued_ms + 1,
            completed_ms: 20,
            erased: held.notice.targets.clone(),
        };
        assert!(!held.take_ack(ack));
        assert_eq!(held.status(), WipeStatus::Pending);
    }
}
