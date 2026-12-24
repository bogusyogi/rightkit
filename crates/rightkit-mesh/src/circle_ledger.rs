//! The revocations a device holds, with the state of each wipe it ordered, the file they are
//! kept in and the record store that serves them to the circle. The host names the file, owns its
//! lock and the retry timing, and supplies the seal and the self-wipe.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::circle::{
    MembershipRevision, RevokeRecord, RevokeRecordOutcome, WIPE_TARGETS, WipeAck, WipeLedgerEntry,
    WipeNotice, WipeOrder, WipeStatus, WipeTarget, apply_revoke_record, plan_revoke,
};
use crate::sync::{collections, supersedes};
use crate::{Change, MeshError, PeerInfo, PeerTrust, RecordStore, Stamp};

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

/// Why [`LedgerFile::plan`] kept nothing.
#[derive(Debug)]
pub enum PlanFailure {
    Refused(MeshError),
    NotKept(std::io::Error),
}

/// The ledger on disk. Every change reads, edits and replaces the whole file under `lock`, which
/// every `LedgerFile` for the same path must share. A missing file is an empty ledger; so is an
/// unreadable one, which is reported to `unreadable` first.
pub struct LedgerFile {
    path: PathBuf,
    lock: &'static Mutex<()>,
    unreadable: fn(&Path),
}

impl LedgerFile {
    pub fn new(path: PathBuf, lock: &'static Mutex<()>, unreadable: fn(&Path)) -> Self {
        LedgerFile {
            path,
            lock,
            unreadable,
        }
    }

    pub fn load(&self) -> WipeLedger {
        match std::fs::read(&self.path) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|_| {
                (self.unreadable)(&self.path);
                WipeLedger::default()
            }),
            Err(_) => WipeLedger::default(),
        }
    }

    fn save(&self, ledger: &WipeLedger) -> std::io::Result<()> {
        let raw = serde_json::to_vec(ledger).map_err(std::io::Error::other)?;
        rightkit_fs::atomic_write(&self.path, &raw)?;
        Ok(())
    }

    fn guard(&self) -> MutexGuard<'static, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Plan the revoke of `target`, keep it as issued here and return the notice to send it.
    pub fn plan(
        &self,
        local_device_id: &str,
        target: &PeerInfo,
        others: &[PeerInfo],
        current_key_epoch: impl FnOnce() -> u64,
        now_ms: impl Fn() -> u64,
    ) -> Result<WipeNotice, PlanFailure> {
        let _io = self.guard();
        let mut ledger = self.load();
        let plan = plan_revoke(
            local_device_id,
            target,
            others,
            MembershipRevision(ledger.revision),
            ledger.key_epoch.max(current_key_epoch()),
            now_ms(),
        )
        .map_err(PlanFailure::Refused)?;
        ledger.upsert(WipeRow {
            record: plan.record.clone(),
            notice: plan.notice.clone(),
            issued_here: true,
            ack: None,
            tries: 0,
            last_try_ms: now_ms(),
        });
        self.save(&ledger).map_err(PlanFailure::NotKept)?;
        Ok(plan.notice)
    }

    /// Keep an acknowledgement that answers the notice held for `device_id`.
    pub fn keep_ack(&self, device_id: &str, ack: WipeAck) -> std::io::Result<()> {
        let _io = self.guard();
        let mut ledger = self.load();
        let Some(mut row) = ledger.row(device_id).cloned() else {
            return Ok(());
        };
        if row.take_ack(ack) {
            ledger.upsert(row);
            self.save(&ledger)?;
        }
        Ok(())
    }

    /// The wipes ordered here, still pending, whose next try is due ([`WipeRow::due`]).
    pub fn due(&self, now: u64, first_wait_ms: u64, cap_ms: u64) -> Vec<WipeRow> {
        let _io = self.guard();
        self.load()
            .rows
            .into_iter()
            .filter(|row| {
                row.issued_here
                    && row.status() == WipeStatus::Pending
                    && row.due(now, first_wait_ms, cap_ms)
            })
            .collect()
    }

    /// Keep `notice` as the latest try for its target. `false` when the wipe is no longer pending;
    /// send nothing then, nor on an error.
    pub fn mark_tried(
        &self,
        device_id: &str,
        notice: &WipeNotice,
        now: u64,
    ) -> std::io::Result<bool> {
        let _io = self.guard();
        let mut ledger = self.load();
        let Some(mut held) = ledger.row(device_id).cloned() else {
            return Ok(false);
        };
        if held.status() != WipeStatus::Pending {
            return Ok(false);
        }
        held.notice = notice.clone();
        held.tries = held.tries.saturating_add(1);
        held.last_try_ms = now;
        ledger.upsert(held);
        self.save(&ledger)?;
        Ok(true)
    }

    /// One retry pass: every due wipe whose target `peer` still knows is signed afresh, marked
    /// tried and given to `send`; an answer is kept. `failed` is told of a ledger not saved.
    pub fn retry<R>(
        &self,
        now: u64,
        first_wait_ms: u64,
        cap_ms: u64,
        mut peer: impl FnMut(&str) -> Option<R>,
        mut send: impl FnMut(&R, &WipeNotice) -> Option<WipeAck>,
        mut failed: impl FnMut(std::io::Error),
    ) {
        for row in self.due(now, first_wait_ms, cap_ms) {
            let Some(found) = peer(&row.record.target_device_id) else {
                continue;
            };
            let mut notice = WipeNotice::for_record(&row.record);
            notice.issued_ms = now;
            match self.mark_tried(&row.record.target_device_id, &notice, now) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    failed(error);
                    continue;
                }
            }
            if let Some(ack) = send(&found, &notice)
                && let Err(error) = self.keep_ack(&row.record.target_device_id, ack)
            {
                failed(error);
            }
        }
    }
}

/// Carry out a wipe of this device: leave `marker` saying it started, then erase the circle key
/// with `erase_key`. Returns what was erased.
pub fn wipe_self(
    marker: &Path,
    order: &WipeOrder,
    now_ms: u64,
    erase_key: impl FnOnce() -> bool,
    marker_failed: impl FnOnce(std::io::Error),
) -> Vec<WipeTarget> {
    let started = serde_json::json!({
        "targetDeviceId": order.target_device_id,
        "issuedMs": order.issued_ms,
        "startedMs": now_ms,
    });
    let written = serde_json::to_vec(&started)
        .map_err(std::io::Error::other)
        .and_then(|raw| Ok(rightkit_fs::atomic_write(marker, &raw)?));
    if let Err(error) = written {
        marker_failed(error);
    }
    let mut erased = Vec::new();
    if erase_key() {
        erased.push(WipeTarget::CircleKey);
    }
    erased
}

/// What the host supplies to a [`RevocationStore`].
pub trait RevocationHost: Send + Sync + 'static {
    /// Seal a record body for the wire, bound to `collection`, `id` and `version`.
    fn seal(
        &self,
        collection: &str,
        id: &str,
        version: u64,
        plain: &[u8],
    ) -> Result<Vec<u8>, MeshError>;

    /// Open a body sealed by [`RevocationHost::seal`].
    fn open(
        &self,
        collection: &str,
        id: &str,
        version: u64,
        sealed: &[u8],
    ) -> Result<Vec<u8>, MeshError>;

    /// `None` until this computer has an identity; no revocation is applied then.
    fn local_device_id(&self) -> Option<String>;

    fn now_ms(&self) -> u64;

    /// This computer was revoked: erase what the order names.
    fn wipe_self(&self, order: &WipeOrder);
}

/// A [`RecordStore`] that serves and applies the revocation collection from the ledger and leaves
/// every other collection to `inner`. Only an active, non-guest paired device reads or writes a
/// revocation.
pub struct RevocationStore<S, H> {
    inner: S,
    trust: Arc<dyn PeerTrust>,
    host: H,
    ledger: LedgerFile,
}

impl<S, H> fmt::Debug for RevocationStore<S, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RevocationStore").finish_non_exhaustive()
    }
}

impl<S: RecordStore, H: RevocationHost> RevocationStore<S, H> {
    pub fn new(inner: S, trust: Arc<dyn PeerTrust>, host: H, ledger: LedgerFile) -> Self {
        RevocationStore {
            inner,
            trust,
            host,
            ledger,
        }
    }

    fn admit(&self, peer: &PeerInfo) -> Result<(), MeshError> {
        let active = self.trust.peer_by_device(&peer.device_id)?;
        let admitted = !peer.guest
            && active.is_some_and(|active| !active.guest && active.endpoint == peer.endpoint);
        admitted.then_some(()).ok_or(MeshError::NotPaired)
    }

    fn put_revocation(
        &self,
        peer: &PeerInfo,
        id: &str,
        version: u64,
        body: Option<Vec<u8>>,
    ) -> Result<(), MeshError> {
        self.admit(peer)?;
        let sealed = body.ok_or(MeshError::Malformed("a revocation is never deleted"))?;
        let plain = self
            .host
            .open(collections::REVOCATION, id, version, &sealed)?;
        let record: RevokeRecord =
            serde_json::from_slice(&plain).map_err(|_| MeshError::Malformed("revoke record"))?;
        if record.target_device_id != id || record.membership_revision.0 != version {
            return Err(MeshError::Malformed(
                "revoke record names another device or revision",
            ));
        }
        let _io = self.ledger.guard();
        let mut ledger = self.ledger.load();
        let held = ledger.row(id).map(|row| Stamp {
            version: row.record.membership_revision.0,
            deleted: false,
        });
        if !supersedes(
            held,
            Stamp {
                version,
                deleted: false,
            },
        ) {
            return Ok(());
        }
        let local = self
            .host
            .local_device_id()
            .ok_or(MeshError::Malformed("this computer has no identity yet"))?;
        let outcome = apply_revoke_record(
            self.trust.as_ref(),
            &local,
            &peer.endpoint,
            &record,
            self.host.now_ms(),
        )?;
        ledger.upsert(WipeRow {
            notice: WipeNotice::for_record(&record),
            record: record.clone(),
            issued_here: false,
            ack: None,
            tries: 0,
            last_try_ms: 0,
        });
        self.ledger
            .save(&ledger)
            .map_err(|_| MeshError::Malformed("revoke record not kept"))?;
        if outcome == RevokeRecordOutcome::WipeSelf {
            let order = WipeOrder {
                target_device_id: record.target_device_id.clone(),
                target_endpoint: record.target_endpoint.clone(),
                issued_ms: record.issued_ms,
                targets: WIPE_TARGETS.to_vec(),
            };
            self.host.wipe_self(&order);
        }
        Ok(())
    }
}

impl<S: RecordStore, H: RevocationHost> RecordStore for RevocationStore<S, H> {
    fn changes_since(
        &self,
        peer: &PeerInfo,
        collection: &str,
        since: u64,
        limit: usize,
    ) -> Vec<Change> {
        if collection != collections::REVOCATION {
            return self.inner.changes_since(peer, collection, since, limit);
        }
        if self.admit(peer).is_err() {
            return Vec::new();
        }
        self.ledger
            .load()
            .rows
            .iter()
            .filter(|row| row.record.membership_revision.0 > since)
            .take(limit)
            .map(|row| Change {
                seq: row.record.membership_revision.0,
                id: row.record.target_device_id.clone(),
                version: row.record.membership_revision.0,
                deleted: false,
            })
            .collect()
    }

    fn head(&self, peer: &PeerInfo, collection: &str) -> u64 {
        if collection != collections::REVOCATION {
            return self.inner.head(peer, collection);
        }
        if self.admit(peer).is_err() {
            return 0;
        }
        self.ledger.load().revision
    }

    fn version_of(&self, collection: &str, id: &str) -> Option<u64> {
        if collection != collections::REVOCATION {
            return self.inner.version_of(collection, id);
        }
        self.ledger
            .load()
            .row(id)
            .map(|row| row.record.membership_revision.0)
    }

    fn get(&self, peer: &PeerInfo, collection: &str, id: &str) -> Option<Vec<u8>> {
        if collection != collections::REVOCATION {
            return self.inner.get(peer, collection, id);
        }
        if self.admit(peer).is_err() {
            return None;
        }
        let ledger = self.ledger.load();
        let row = ledger.row(id)?;
        let plain = serde_json::to_vec(&row.record).ok()?;
        self.host
            .seal(collection, id, row.record.membership_revision.0, &plain)
            .ok()
    }

    fn put(
        &self,
        peer: &PeerInfo,
        collection: &str,
        id: &str,
        version: u64,
        body: Option<Vec<u8>>,
    ) -> Result<(), MeshError> {
        if collection != collections::REVOCATION {
            return self.inner.put(peer, collection, id, version, body);
        }
        self.put_revocation(peer, id, version, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_planned_wipe_is_kept_tried_and_due_again_until_acknowledged() {
        static LOCK: Mutex<()> = Mutex::new(());
        let path = std::env::temp_dir().join(format!("rk-wipe-ledger-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let file = LedgerFile::new(path.clone(), &LOCK, |_| {});
        let target = PeerInfo {
            endpoint: [0xab; 32],
            device_id: "b".into(),
            platform: "linux".into(),
            display_name: None,
            guest: false,
        };
        let notice = file.plan("a", &target, &[], || 0, || 1_000).unwrap();
        assert_eq!(file.load().key_epoch, 1);
        assert_eq!(file.due(1_100, 100, 400).len(), 1);
        assert!(file.mark_tried("b", &notice, 1_100).unwrap());
        assert!(file.due(1_200, 100, 400).is_empty());
        let ack = WipeAck {
            target_device_id: "b".into(),
            target_endpoint: notice.target_endpoint.clone(),
            notice_issued_ms: notice.issued_ms,
            completed_ms: 1_200,
            erased: notice.targets.clone(),
        };
        file.keep_ack("b", ack).unwrap();
        assert!(!file.mark_tried("b", &notice, 9_000).unwrap());
        std::fs::remove_file(&path).unwrap();
    }
}
