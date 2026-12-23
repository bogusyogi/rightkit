//! Carries the journal's replicated records through a sync backend's change feed: pulls a page,
//! applies what is newer and from a paired device, pushes this device's own changes, and keeps the
//! cursors in a file. The zone, the record type and the backend are the host's.

use crate::{Journal, JournalRecordStore, RecordSeal, SYNC_COLLECTIONS};
use rightkit_mesh::{MeshError, PeerInfo, PeerTrust, RecordStore};
use rightkit_sync::{Backend, FieldValue, RawRecord, SavePolicy, SyncError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

const PAGE: usize = 100;
const PAGES_PER_ROUND: usize = 20;
const STRIKES: u8 = 3;

const F_COLLECTION: &str = "collection";
const F_ID: &str = "id";
const F_VERSION: &str = "version";
const F_ORIGIN: &str = "origin";
const F_BODY: &str = "body";
const F_UPDATED: &str = "updatedAt";
const F_DELETED: &str = "deletedAt";

#[derive(Debug)]
struct DriveSeal;

impl RecordSeal for DriveSeal {
    fn seal(
        &self,
        _collection: &str,
        _id: &str,
        _version: u64,
        plain: &[u8],
    ) -> Result<Vec<u8>, MeshError> {
        Ok(plain.to_vec())
    }

    fn open(
        &self,
        _collection: &str,
        _id: &str,
        _version: u64,
        sealed: &[u8],
    ) -> Result<Vec<u8>, MeshError> {
        Ok(sealed.to_vec())
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Cursors {
    #[serde(default)]
    push: BTreeMap<String, u64>,
    #[serde(default)]
    token: Option<String>,
}

#[derive(Default, Clone, Copy)]
pub struct CarrierReport {
    pub pushed: u32,
    pub applied: u32,
    pub skipped: u32,
    pub reached: bool,
}

pub struct Carrier {
    record_type: String,
    on_cursor_error: fn(&str),
    store: JournalRecordStore,
    trust: Arc<dyn PeerTrust>,
    backend: Arc<dyn Backend>,
    device: String,
    path: PathBuf,
    cursors: Cursors,
    seen: HashMap<String, u64>,
    strikes: HashMap<String, u8>,
    prepared: bool,
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| {
            text.get(i..i + 2)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        })
        .collect()
}

fn record_name(collection: &str, id: &str) -> String {
    format!("{collection}.{}", hex(id))
}

fn permanent(error: &SyncError) -> bool {
    matches!(error, SyncError::Persistence(_))
}

impl Carrier {
    pub fn new(
        journal: Arc<Journal>,
        trust: Arc<dyn PeerTrust>,
        backend: Arc<dyn Backend>,
        device: String,
        path: PathBuf,
        record_type: &str,
        on_cursor_error: fn(&str),
    ) -> Carrier {
        let cursors = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Carrier {
            record_type: record_type.to_string(),
            on_cursor_error,
            store: JournalRecordStore::new(journal, trust.clone(), Arc::new(DriveSeal)),
            trust,
            backend,
            device,
            path,
            cursors,
            seen: HashMap::new(),
            strikes: HashMap::new(),
            prepared: false,
        }
    }

    fn save_cursors(&self) {
        if let Ok(bytes) = serde_json::to_vec(&self.cursors) {
            if let Err(error) = rightkit_fs::atomic_write(&self.path, &bytes) {
                (self.on_cursor_error)(&error.to_string());
            }
        }
    }

    fn member(&self) -> Option<PeerInfo> {
        self.trust.members().into_iter().find(|peer| !peer.guest)
    }

    pub fn round(&mut self) -> Result<CarrierReport, SyncError> {
        let mut report = CarrierReport::default();
        if self.member().is_none() {
            return Ok(report);
        }
        if !self.prepared {
            self.backend.prepare()?;
            self.prepared = true;
        }
        self.pull(&mut report)?;
        self.push(&mut report)?;
        report.reached = true;
        Ok(report)
    }

    fn pull(&mut self, report: &mut CarrierReport) -> Result<(), SyncError> {
        for _ in 0..PAGES_PER_ROUND {
            let token = self.cursors.token.as_deref().and_then(unhex);
            let page = match self.backend.fetch_changes(token.as_deref()) {
                Ok(page) => page,
                Err(SyncError::TokenExpired) => {
                    self.cursors.token = None;
                    self.save_cursors();
                    return Ok(());
                }
                Err(SyncError::ZoneMissing) => {
                    self.backend.prepare()?;
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            let mut clean = true;
            for record in &page.records {
                if !self.apply(record, report) {
                    clean = false;
                }
            }
            if clean {
                if let Some(next) = page.new_token.as_deref() {
                    self.cursors.token = Some(hex(next));
                    self.save_cursors();
                }
            } else {
                return Ok(());
            }
            if !page.more_coming {
                return Ok(());
            }
        }
        Ok(())
    }

    fn apply(&mut self, record: &RawRecord, report: &mut CarrierReport) -> bool {
        if record.record_type != self.record_type {
            report.skipped += 1;
            return true;
        }
        let Some(collection) = record.text(F_COLLECTION) else {
            report.skipped += 1;
            return true;
        };
        let Some(id) = record.text(F_ID) else {
            report.skipped += 1;
            return true;
        };
        let Some(version) = record.get(F_VERSION).and_then(|value| match value {
            FieldValue::I64(n) => u64::try_from(*n).ok(),
            _ => None,
        }) else {
            report.skipped += 1;
            return true;
        };
        let origin = record.text(F_ORIGIN).unwrap_or_default();
        if origin == self.device || !SYNC_COLLECTIONS.contains(&collection.as_str()) {
            return true;
        }
        let name = record_name(&collection, &id);
        self.seen.insert(name.clone(), version);
        if self
            .store
            .version_of(&collection, &id)
            .is_some_and(|have| have >= version)
        {
            return true;
        }
        let Some(peer) = self.trust.peer_by_device(&origin).filter(|p| !p.guest) else {
            report.skipped += 1;
            return true;
        };
        let body = if record.date_ms(F_DELETED).is_some() {
            None
        } else {
            match record.get(F_BODY) {
                Some(FieldValue::Bytes(bytes)) => Some(bytes.clone()),
                _ => {
                    report.skipped += 1;
                    return true;
                }
            }
        };
        match self.store.put(&peer, &collection, &id, version, body) {
            Ok(()) => {
                self.strikes.remove(&name);
                report.applied += 1;
                true
            }
            Err(_) => {
                let strikes = self.strikes.entry(name).or_insert(0);
                *strikes += 1;
                if *strikes >= STRIKES {
                    report.skipped += 1;
                    true
                } else {
                    false
                }
            }
        }
    }

    fn push(&mut self, report: &mut CarrierReport) -> Result<(), SyncError> {
        let Some(peer) = self.member() else {
            return Ok(());
        };
        for collection in SYNC_COLLECTIONS {
            for _ in 0..PAGES_PER_ROUND {
                let since = self.cursors.push.get(collection).copied().unwrap_or(0);
                let changes = self.store.changes_since(&peer, collection, since, PAGE);
                if changes.is_empty() {
                    break;
                }
                let mut batch = Vec::new();
                let mut last = since;
                for change in &changes {
                    last = last.max(change.seq);
                    let name = record_name(collection, &change.id);
                    if self
                        .seen
                        .get(&name)
                        .is_some_and(|version| *version >= change.version)
                    {
                        continue;
                    }
                    if let Some(record) = self.outgoing(&peer, collection, change) {
                        batch.push(record);
                    }
                }
                let mut advance = true;
                for chunk in batch.chunks(self.backend.max_batch().max(1)) {
                    let outcomes = self.backend.save_records(chunk, SavePolicy::Overwrite)?;
                    for outcome in outcomes {
                        match outcome.result {
                            Ok(()) => report.pushed += 1,
                            Err(error) if permanent(&error) => report.skipped += 1,
                            Err(_) => advance = false,
                        }
                    }
                }
                if !advance {
                    return Ok(());
                }
                self.cursors.push.insert(collection.to_string(), last);
                self.save_cursors();
                if changes.len() < PAGE {
                    break;
                }
            }
        }
        Ok(())
    }

    fn outgoing(
        &self,
        peer: &PeerInfo,
        collection: &str,
        change: &rightkit_mesh::Change,
    ) -> Option<RawRecord> {
        let mut record = RawRecord::new(&self.record_type, &record_name(collection, &change.id));
        record.set(F_COLLECTION, FieldValue::Text(collection.to_string()));
        record.set(F_ID, FieldValue::Text(change.id.clone()));
        record.set(
            F_VERSION,
            FieldValue::I64(i64::try_from(change.version).ok()?),
        );
        record.set(F_ORIGIN, FieldValue::Text(self.device.clone()));
        let now = rightkit_time::unix_millis_now();
        if change.deleted {
            record.set(F_UPDATED, FieldValue::Date(now));
            record.set(F_DELETED, FieldValue::Date(now));
            return Some(record);
        }
        let plain = self.store.get(peer, collection, &change.id)?;
        let envelope: Value = serde_json::from_slice(&plain).ok()?;
        let from = envelope.get("origin_device").and_then(Value::as_str);
        if from.is_some_and(|device| device != self.device) {
            return None;
        }
        let updated = envelope
            .get("updated_at_ms")
            .and_then(Value::as_i64)
            .unwrap_or(now);
        record.set(F_UPDATED, FieldValue::Date(updated));
        record.set(F_BODY, FieldValue::Bytes(plain));
        Some(record)
    }
}
