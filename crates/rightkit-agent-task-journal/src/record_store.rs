//! A `rightkit_mesh::RecordStore` over the journal: the agent's shared records, served to and taken
//! from paired computers.
//!
//! * Who may sync. Every call that names a peer first asks `rightkit_mesh::PeerTrust` whether that
//!   device is still an active paired device and not a guest. A peer that is unknown, revoked or a
//!   guest reads nothing (empty changes, head 0, no body) and writes nothing. When the paired devices
//!   cannot be read the same holds for a peer, and the carrier gets the error (`changes`, `body`).
//! * Failures. `body` and `put` answer `MeshError::Store` when the journal's database fails, so the
//!   carrier tries again; a record the journal refuses by rule is `MeshError::Malformed`.
//! * What may sync. Only the collections in [`SYNC_COLLECTIONS`]: thread, message, task, claim,
//!   human request, approval, mandate, effect, schedule, instruction, device and grant. Credentials,
//!   tokens and vault contents are not a collection, so no name reaches them.
//! * Sealing. A body leaves and enters this store as the circle's [`RecordSeal`] makes it, bound to
//!   its collection, id and version; the store never sees the key. A body that does not open is
//!   refused and nothing is written.
//! * Merge. Versions only rise, a deletion is a tombstone that wins, and equal versions settle the
//!   same way on both sides (`schema::apply_remote`). A claim copy goes through the claim rules
//!   (generation, then the always-on computer, then the lower device id). Applying a record only
//!   stores it: it never starts a run.

use std::fmt;
use std::sync::Arc;

use rightkit_mesh::{Change, MeshError, PeerInfo, PeerTrust, RecordStore};
use serde_json::{json, Value};

use crate::journal::Journal;
use crate::schema::{now_ms, StoredRecord, SYNC_COLLECTIONS};

/// Seals a record body for the wire and opens one that arrived, with the circle key the host holds.
/// `collection`, `id` and `version` are bound into the seal, so a body cannot be moved to another
/// record or replayed at another version.
pub trait RecordSeal: Send + Sync + 'static {
    fn seal(
        &self,
        collection: &str,
        id: &str,
        version: u64,
        plain: &[u8],
    ) -> Result<Vec<u8>, MeshError>;

    fn open(
        &self,
        collection: &str,
        id: &str,
        version: u64,
        sealed: &[u8],
    ) -> Result<Vec<u8>, MeshError>;
}

/// The journal's records as a mesh `RecordStore`.
pub struct JournalRecordStore {
    journal: Arc<Journal>,
    trust: Arc<dyn PeerTrust>,
    seal: Arc<dyn RecordSeal>,
}

impl fmt::Debug for JournalRecordStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JournalRecordStore").finish_non_exhaustive()
    }
}

impl JournalRecordStore {
    pub fn new(
        journal: Arc<Journal>,
        trust: Arc<dyn PeerTrust>,
        seal: Arc<dyn RecordSeal>,
    ) -> Self {
        Self {
            journal,
            trust,
            seal,
        }
    }

    /// `NotPaired` when `peer` may not sync `collection`; another error when that cannot be told.
    fn admit(&self, peer: &PeerInfo, collection: &str) -> Result<(), MeshError> {
        let active = self.trust.peer_by_device(&peer.device_id)?;
        let admitted = !peer.guest
            && SYNC_COLLECTIONS.contains(&collection)
            && active.is_some_and(|active| !active.guest && active.endpoint == peer.endpoint);
        admitted.then_some(()).ok_or(MeshError::NotPaired)
    }

    pub(crate) fn changes(
        &self,
        peer: &PeerInfo,
        collection: &str,
        since: u64,
        limit: usize,
    ) -> Result<Vec<Change>, MeshError> {
        self.admit(peer, collection)?;
        Ok(self
            .journal
            .record_changes_since(collection, since, limit)
            .map(|records| {
                records
                    .into_iter()
                    .map(|record| Change {
                        seq: record.change_seq,
                        id: record.record_id,
                        version: record.version,
                        deleted: record.tombstone,
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// `None` when there is no such live record.
    pub(crate) fn body(
        &self,
        peer: &PeerInfo,
        collection: &str,
        id: &str,
    ) -> Result<Option<Vec<u8>>, MeshError> {
        self.admit(peer, collection)?;
        let record = self
            .journal
            .record(collection, id)
            .map_err(|error| MeshError::Store(error.to_string()))?;
        let Some(record) = record else {
            return Ok(None);
        };
        Ok(envelope(&record)
            .and_then(|plain| self.seal.seal(collection, id, record.version, &plain).ok()))
    }
}

fn envelope(record: &StoredRecord) -> Option<Vec<u8>> {
    let body = record.body.as_ref()?;
    serde_json::to_vec(&json!({
        "record_schema": record.record_schema,
        "body": body,
        "parent_id": record.parent_id,
        "ordinal": record.ordinal,
        "origin_device": record.origin_device,
        "created_at_ms": record.created_at_ms,
        "updated_at_ms": record.updated_at_ms,
    }))
    .ok()
}

fn live_record(
    collection: &str,
    id: &str,
    version: u64,
    plain: &[u8],
    peer: &PeerInfo,
) -> Result<StoredRecord, MeshError> {
    let value: Value =
        serde_json::from_slice(plain).map_err(|_| MeshError::Malformed("record envelope"))?;
    let body = value
        .get("body")
        .cloned()
        .filter(|body| !body.is_null())
        .ok_or(MeshError::Malformed("record body"))?;
    let record_schema = value
        .get("record_schema")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(MeshError::Malformed("record schema"))?;
    let text = |name: &str| value.get(name).and_then(Value::as_str).map(str::to_string);
    let time = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_i64)
            .ok_or(MeshError::Malformed("record time"))
    };
    Ok(StoredRecord {
        collection: collection.to_string(),
        record_id: id.to_string(),
        version,
        change_seq: 0,
        tombstone: false,
        record_schema,
        body: Some(body),
        parent_id: text("parent_id"),
        ordinal: value.get("ordinal").and_then(Value::as_i64),
        origin_device: text("origin_device").or_else(|| Some(peer.device_id.clone())),
        created_at_ms: time("created_at_ms")?,
        updated_at_ms: time("updated_at_ms")?,
        deleted_at_ms: None,
    })
}

impl RecordStore for JournalRecordStore {
    fn changes_since(
        &self,
        peer: &PeerInfo,
        collection: &str,
        since: u64,
        limit: usize,
    ) -> Vec<Change> {
        self.changes(peer, collection, since, limit)
            .unwrap_or_default()
    }

    fn head(&self, peer: &PeerInfo, collection: &str) -> u64 {
        if self.admit(peer, collection).is_err() {
            return 0;
        }
        self.journal.record_head(collection).unwrap_or(0)
    }

    fn version_of(&self, collection: &str, id: &str) -> Option<u64> {
        if !SYNC_COLLECTIONS.contains(&collection) {
            return None;
        }
        self.journal
            .record(collection, id)
            .ok()
            .flatten()
            .map(|record| record.version)
    }

    fn get(&self, peer: &PeerInfo, collection: &str, id: &str) -> Option<Vec<u8>> {
        self.body(peer, collection, id).ok().flatten()
    }

    fn put(
        &self,
        peer: &PeerInfo,
        collection: &str,
        id: &str,
        version: u64,
        body: Option<Vec<u8>>,
    ) -> Result<(), MeshError> {
        self.admit(peer, collection)?;
        if version == 0 {
            return Err(MeshError::Malformed("record version"));
        }
        let incoming = match body {
            Some(sealed) => {
                let plain = self.seal.open(collection, id, version, &sealed)?;
                live_record(collection, id, version, &plain, peer)?
            }
            None => {
                let now = now_ms();
                StoredRecord {
                    collection: collection.to_string(),
                    record_id: id.to_string(),
                    version,
                    change_seq: 0,
                    tombstone: true,
                    record_schema: 0,
                    body: None,
                    parent_id: None,
                    ordinal: None,
                    origin_device: Some(peer.device_id.clone()),
                    created_at_ms: now,
                    updated_at_ms: now,
                    deleted_at_ms: Some(now),
                }
            }
        };
        self.journal
            .apply_remote_record(&incoming)
            .map_err(|error| match error.open_failure() {
                Some(_) => MeshError::Store(error.to_string()),
                None => MeshError::Malformed("record refused"),
            })
    }
}
