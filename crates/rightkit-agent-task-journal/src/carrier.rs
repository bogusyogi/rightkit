//! Carries the journal's replicated records through a sync backend's change feed: pulls a page,
//! applies what is newer and from a paired device, pushes this device's own changes, and keeps the
//! cursors in a file. The zone, the record type and the backend are the host's. When the paired devices
//! cannot be read the round ends with an error and no cursor moves past what was not carried.
//! A record under a key this computer does not hold and cannot be behind (a replaced, lost key)
//! is skipped and never written over.

use crate::host_link::{Change, MeshError, PeerInfo, PeerTrust, RecordStore};
use crate::{Journal, JournalRecordStore, RecordSeal, SYNC_COLLECTIONS};
use rightkit_sync::{Backend, FieldValue, RawRecord, SavePolicy, SyncError, UnreadableKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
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
    /// Names of records the pull could not read. The push leaves them as they are.
    #[serde(default)]
    unreadable: BTreeSet<String>,
}

#[derive(Default, Clone, Copy)]
pub struct CarrierReport {
    pub pushed: u32,
    pub applied: u32,
    pub skipped: u32,
    pub reached: bool,
}

/// Record bodies reach the backend as they are, so the host passes a zone that seals them
/// (`rightkit_sync::cipher::EncryptingBackend`, as `rightkit-sync-keys` does for every zone).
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

fn unread(error: MeshError) -> SyncError {
    SyncError::Persistence(error.to_string())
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

    fn member(&self) -> Result<Option<PeerInfo>, SyncError> {
        let members = self.trust.members().map_err(unread)?;
        Ok(members.into_iter().find(|peer| !peer.guest))
    }

    pub fn round(&mut self) -> Result<CarrierReport, SyncError> {
        let mut report = CarrierReport::default();
        if self.member()?.is_none() {
            return Ok(report);
        }
        if !self.prepared {
            self.backend.prepare()?;
            self.prepared = true;
        }
        // A record this computer cannot store holds back the pull, never its own changes.
        let pulled = self.pull(&mut report);
        if !matches!(pulled, Ok(()) | Err(SyncError::Persistence(_))) {
            return pulled.map(|()| report);
        }
        self.push(&mut report)?;
        pulled?;
        report.reached = true;
        Ok(report)
    }

    fn pull(&mut self, report: &mut CarrierReport) -> Result<(), SyncError> {
        for _ in 0..PAGES_PER_ROUND {
            let token = self.cursors.token.as_deref().and_then(unhex);
            let (page, unreadable) = match self.backend.fetch_readable_changes(token.as_deref()) {
                Ok(page) => page,
                Err(SyncError::TokenExpired) => {
                    self.cursors.token = None;
                    self.save_cursors();
                    return Ok(());
                }
                Err(SyncError::ZoneMissing) => {
                    // The records set aside went with the zone, so their names are free again.
                    self.cursors.unreadable.clear();
                    self.save_cursors();
                    self.backend.prepare()?;
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            // A newer key than this computer's: it has to be approved again before it goes on.
            for record in &unreadable {
                if self.backend.unreadable_key(record)? != UnreadableKey::Missing {
                    return Err(SyncError::Unavailable(format!(
                        "journal records are sealed with key version {}, which this device does not hold yet",
                        record.key_version
                    )));
                }
            }
            for record in unreadable {
                report.skipped += 1;
                self.cursors.unreadable.insert(record.record_name);
            }
            let mut clean = true;
            for record in &page.records {
                self.cursors.unreadable.remove(&record.record_name);
                if !self.apply(record, report)? {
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

    /// Whether the record is finished, so the cursor may pass it.
    fn apply(&mut self, record: &RawRecord, report: &mut CarrierReport) -> Result<bool, SyncError> {
        if record.record_type != self.record_type {
            report.skipped += 1;
            return Ok(true);
        }
        let Some(collection) = record.text(F_COLLECTION) else {
            report.skipped += 1;
            return Ok(true);
        };
        let Some(id) = record.text(F_ID) else {
            report.skipped += 1;
            return Ok(true);
        };
        let Some(version) = record.get(F_VERSION).and_then(|value| match value {
            FieldValue::I64(n) => u64::try_from(*n).ok(),
            _ => None,
        }) else {
            report.skipped += 1;
            return Ok(true);
        };
        let origin = record.text(F_ORIGIN).unwrap_or_default();
        if origin == self.device || !SYNC_COLLECTIONS.contains(&collection.as_str()) {
            return Ok(true);
        }
        let name = record_name(&collection, &id);
        self.seen.insert(name.clone(), version);
        if self
            .store
            .version_of(&collection, &id)
            .is_some_and(|have| have >= version)
        {
            return Ok(true);
        }
        let known = self.trust.peer_by_device(&origin).map_err(unread)?;
        let Some(peer) = known.filter(|p| !p.guest) else {
            report.skipped += 1;
            return Ok(true);
        };
        let body = if record.date_ms(F_DELETED).is_some() {
            None
        } else {
            match record.get(F_BODY) {
                Some(FieldValue::Bytes(bytes)) => Some(bytes.clone()),
                _ => {
                    report.skipped += 1;
                    return Ok(true);
                }
            }
        };
        match self.store.put(&peer, &collection, &id, version, body) {
            Ok(()) => {
                self.strikes.remove(&name);
                report.applied += 1;
                Ok(true)
            }
            Err(error @ MeshError::Store(_)) => Err(unread(error)),
            Err(_) => {
                let strikes = self.strikes.entry(name).or_insert(0);
                *strikes += 1;
                let given_up = *strikes >= STRIKES;
                if given_up {
                    report.skipped += 1;
                }
                Ok(given_up)
            }
        }
    }

    fn push(&mut self, report: &mut CarrierReport) -> Result<(), SyncError> {
        let Some(peer) = self.member()? else {
            return Ok(());
        };
        for collection in SYNC_COLLECTIONS {
            for _ in 0..PAGES_PER_ROUND {
                let since = self.cursors.push.get(collection).copied().unwrap_or(0);
                let changes = self
                    .store
                    .changes(&peer, collection, since, PAGE)
                    .map_err(unread)?;
                if changes.is_empty() {
                    break;
                }
                let mut batch = Vec::new();
                let mut last = since;
                for change in &changes {
                    last = last.max(change.seq);
                    let name = record_name(collection, &change.id);
                    if self.cursors.unreadable.contains(&name) {
                        report.skipped += 1;
                        continue;
                    }
                    if self
                        .seen
                        .get(&name)
                        .is_some_and(|version| *version >= change.version)
                    {
                        continue;
                    }
                    if let Some(record) = self.outgoing(&peer, collection, change)? {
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
        change: &Change,
    ) -> Result<Option<RawRecord>, SyncError> {
        let Ok(version) = i64::try_from(change.version) else {
            return Ok(None);
        };
        let mut record = RawRecord::new(&self.record_type, &record_name(collection, &change.id));
        record.set(F_COLLECTION, FieldValue::Text(collection.to_string()));
        record.set(F_ID, FieldValue::Text(change.id.clone()));
        record.set(F_VERSION, FieldValue::I64(version));
        record.set(F_ORIGIN, FieldValue::Text(self.device.clone()));
        let now = rightkit_time::unix_millis_now();
        if change.deleted {
            record.set(F_UPDATED, FieldValue::Date(now));
            record.set(F_DELETED, FieldValue::Date(now));
            return Ok(Some(record));
        }
        let body = self
            .store
            .body(peer, collection, &change.id)
            .map_err(unread)?;
        let Some(plain) = body else {
            return Ok(None);
        };
        let Ok(envelope) = serde_json::from_slice::<Value>(&plain) else {
            return Ok(None);
        };
        let from = envelope.get("origin_device").and_then(Value::as_str);
        if from.is_some_and(|device| device != self.device) {
            return Ok(None);
        }
        let updated = envelope
            .get("updated_at_ms")
            .and_then(Value::as_i64)
            .unwrap_or(now);
        record.set(F_UPDATED, FieldValue::Date(updated));
        record.set(F_BODY, FieldValue::Bytes(plain));
        Ok(Some(record))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_link::{Change, MeshError, PeerInfo, PeerTrust};
    use crate::schema::StoredRecord;
    use crate::{JournalHost, KindFacts, LogLevel, TaskError};
    use rightkit_agent_task_contract::TaskEnvelope;
    use rightkit_device_link_types::{PairedDevice, Registry};
    use rightkit_job_queue::JobResult;
    use rightkit_sync::{ChangePage, RecordOutcome, SyncResult, UnreadableRecord};

    #[derive(Debug)]
    struct TestTrust {
        path: PathBuf,
    }
    impl PeerTrust for TestTrust {
        fn members(&self) -> Result<Vec<PeerInfo>, MeshError> {
            let data = std::fs::read(&self.path).map_err(|e| MeshError::Store(e.to_string()))?;
            let registry: Registry =
                serde_json::from_slice(&data).map_err(|e| MeshError::Store(e.to_string()))?;
            Ok(registry.devices.iter().filter_map(peer_info).collect())
        }
        fn peer_by_device(&self, device_id: &str) -> Result<Option<PeerInfo>, MeshError> {
            Ok(self
                .members()?
                .into_iter()
                .find(|peer| peer.device_id == device_id))
        }
    }
    fn peer_info(record: &PairedDevice) -> Option<PeerInfo> {
        if !record.is_active() {
            return None;
        }
        let bytes = record.public_key.as_bytes();
        if bytes.len() != 64 {
            return None;
        }
        let mut endpoint = [0u8; 32];
        for (index, slot) in endpoint.iter_mut().enumerate() {
            *slot = u8::from_str_radix(
                std::str::from_utf8(&bytes[index * 2..index * 2 + 2]).ok()?,
                16,
            )
            .ok()?;
        }
        Some(PeerInfo {
            endpoint,
            device_id: record.device.device_id.clone(),
            platform: format!("{:?}", record.device.platform).to_lowercase(),
            display_name: record.device.display_name.clone(),
            guest: record.guest.is_some(),
        })
    }
    use serde_json::json;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};

    const FAULTS: [&str; 3] = ["broken", "missing", "half-written"];
    const PEER: &str = "dev_peer";
    const OWN: &str = "dev_own";

    struct Host;

    impl JournalHost for Host {
        fn log(&self, _: LogLevel, _: &str, _: Value) {}
        fn emit(&self, _: &str, _: Value) {}
        fn kind(&self, _: &str) -> Option<KindFacts> {
            None
        }
        fn kinds(&self) -> Vec<KindFacts> {
            Vec::new()
        }
        fn check_submit(
            &self,
            _: &str,
            _: &Value,
            _: &TaskEnvelope,
            _: Option<&str>,
        ) -> JobResult<()> {
            Ok(())
        }
        fn lost_run_is_clean(&self, _: &str, _: &str) -> bool {
            false
        }
    }

    /// One page with one record of `PEER`; takes every save.
    struct Zone;

    impl Backend for Zone {
        fn prepare(&self) -> SyncResult<()> {
            Ok(())
        }
        fn fetch_changes(&self, _: Option<&[u8]>) -> SyncResult<ChangePage> {
            Ok(ChangePage {
                records: vec![incoming()],
                new_token: Some(vec![1]),
                ..ChangePage::default()
            })
        }
        fn fetch_record(&self, _: &str) -> SyncResult<Option<RawRecord>> {
            Ok(None)
        }
        fn save_records(
            &self,
            records: &[RawRecord],
            _: SavePolicy,
        ) -> SyncResult<Vec<RecordOutcome>> {
            Ok(records
                .iter()
                .map(|record| RecordOutcome {
                    record_name: record.record_name.clone(),
                    result: Ok(()),
                    server_record: None,
                })
                .collect())
        }
    }

    fn incoming() -> RawRecord {
        let mut record = RawRecord::new("Journal", "from-peer");
        record.set(F_COLLECTION, FieldValue::Text("thread".to_string()));
        record.set(F_ID, FieldValue::Text("theirs".to_string()));
        record.set(F_VERSION, FieldValue::I64(1));
        record.set(F_ORIGIN, FieldValue::Text(PEER.to_string()));
        let body = json!({
            "record_schema": 1,
            "body": { "title": "theirs" },
            "origin_device": PEER,
            "created_at_ms": 1,
            "updated_at_ms": 1,
        });
        record.set(F_BODY, FieldValue::Bytes(body.to_string().into_bytes()));
        record
    }

    /// A carrier with `PEER` paired and one record of its own to push, and the registry's path.
    fn carrier() -> (Carrier, PathBuf) {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rk-carrier-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let registry = dir.join("registry.json");
        let mut devices = Registry::default();
        devices.devices.push(serde_json::from_value(json!({
            "schema_version": 1, "pairing_id": "pairing",
            "device": { "schema_version": 1, "device_id": PEER, "platform": "linux", "display_name": null },
            "public_key": "01".repeat(32), "paired_at_ms": 1, "revision": 1,
            "state": { "state": "active" }, "grants": [], "grants_expire_at_ms": null,
            "manage_peers": false,
        })).unwrap());
        std::fs::write(&registry, serde_json::to_vec(&devices).unwrap()).unwrap();
        let journal = Journal::open(
            &dir.join("journal.db"),
            Arc::new(Host),
            Arc::new(|_| Err(TaskError::new("unused", "no task runs here"))),
            Some(OWN.to_string()),
        )
        .unwrap();
        journal
            .apply_remote_record(&StoredRecord {
                collection: "thread".to_string(),
                record_id: "ours".to_string(),
                version: 1,
                change_seq: 0,
                tombstone: false,
                record_schema: 1,
                body: Some(json!({ "title": "ours" })),
                parent_id: None,
                ordinal: None,
                origin_device: Some(OWN.to_string()),
                created_at_ms: 1,
                updated_at_ms: 1,
                deleted_at_ms: None,
            })
            .unwrap();
        let carrier = Carrier::new(
            journal,
            Arc::new(TestTrust {
                path: registry.clone(),
            }),
            Arc::new(Zone),
            OWN.to_string(),
            dir.join("cursors.json"),
            "Journal",
            |error| panic!("{error}"),
        );
        (carrier, registry)
    }

    fn damage(path: &Path, fault: &str) {
        match fault {
            "broken" => std::fs::write(path, b"not a registry").unwrap(),
            "missing" => std::fs::remove_file(path).unwrap(),
            _ => {
                let whole = std::fs::read(path).unwrap();
                std::fs::write(path, &whole[..whole.len() / 2]).unwrap();
            }
        }
    }

    /// `Zone` with one more record, under this computer's own name and a key that is not held.
    struct Sealed(UnreadableKey);

    impl Backend for Sealed {
        fn prepare(&self) -> SyncResult<()> {
            Ok(())
        }
        fn fetch_changes(&self, _: Option<&[u8]>) -> SyncResult<ChangePage> {
            Err(SyncError::Unavailable("key not held".into()))
        }
        fn fetch_readable_changes(
            &self,
            since: Option<&[u8]>,
        ) -> SyncResult<(ChangePage, Vec<UnreadableRecord>)> {
            let sealed = UnreadableRecord {
                record_name: record_name("thread", "ours"),
                key_version: 2,
                key_id: None,
            };
            Ok((Zone.fetch_changes(since)?, vec![sealed]))
        }
        fn unreadable_key(&self, _: &UnreadableRecord) -> SyncResult<UnreadableKey> {
            Ok(self.0)
        }
        fn fetch_record(&self, _: &str) -> SyncResult<Option<RawRecord>> {
            Ok(None)
        }
        fn save_records(
            &self,
            records: &[RawRecord],
            policy: SavePolicy,
        ) -> SyncResult<Vec<RecordOutcome>> {
            Zone.save_records(records, policy)
        }
    }

    #[test]
    fn a_record_under_a_lost_key_is_skipped_and_never_written_over() {
        let (mut carrier, _) = carrier();
        carrier.backend = Arc::new(Sealed(UnreadableKey::Missing));
        let report = carrier.round().unwrap();
        // One for the record not read, one for the local change not sent over it.
        assert_eq!((report.applied, report.pushed, report.skipped), (1, 0, 2));
        assert!(carrier.cursors.token.is_some());
        let saved: Cursors =
            serde_json::from_slice(&std::fs::read(&carrier.path).unwrap()).unwrap();
        assert!(saved.unreadable.contains(&record_name("thread", "ours")));
    }

    /// `Zone` after it was removed from the store.
    struct Gone;

    impl Backend for Gone {
        fn prepare(&self) -> SyncResult<()> {
            Ok(())
        }
        fn fetch_changes(&self, _: Option<&[u8]>) -> SyncResult<ChangePage> {
            Err(SyncError::ZoneMissing)
        }
        fn fetch_record(&self, _: &str) -> SyncResult<Option<RawRecord>> {
            Ok(None)
        }
        fn save_records(
            &self,
            records: &[RawRecord],
            policy: SavePolicy,
        ) -> SyncResult<Vec<RecordOutcome>> {
            Zone.save_records(records, policy)
        }
    }

    #[test]
    fn a_missing_zone_frees_the_names_set_aside_in_it() {
        let (mut carrier, _) = carrier();
        carrier.backend = Arc::new(Gone);
        carrier
            .cursors
            .unreadable
            .insert(record_name("thread", "ours"));
        let report = carrier.round().unwrap();
        assert_eq!((report.pushed, report.skipped), (1, 0));
        let saved: Cursors =
            serde_json::from_slice(&std::fs::read(&carrier.path).unwrap()).unwrap();
        assert!(saved.unreadable.is_empty());
    }

    #[test]
    fn a_record_under_a_newer_key_stops_the_round() {
        let (mut carrier, _) = carrier();
        carrier.backend = Arc::new(Sealed(UnreadableKey::Newer));
        assert!(matches!(carrier.round(), Err(SyncError::Unavailable(_))));
        assert!(carrier.cursors.token.is_none());
        assert!(carrier.cursors.push.is_empty());
    }

    #[test]
    fn a_readable_registry_carries_both_ways_and_moves_the_cursors() {
        let (mut carrier, _) = carrier();
        let report = carrier.round().unwrap();
        assert_eq!((report.applied, report.pushed, report.skipped), (1, 1, 0));
        assert!(carrier.cursors.token.is_some());
        assert!(carrier.cursors.push.contains_key("thread"));
    }

    #[test]
    fn an_unreadable_registry_ends_each_step_and_moves_no_cursor() {
        for fault in FAULTS {
            let (mut carrier, registry) = carrier();
            let peer = carrier.member().unwrap().unwrap();
            damage(&registry, fault);
            let mut report = CarrierReport::default();
            assert!(carrier.round().is_err(), "{fault}");
            assert!(carrier.pull(&mut report).is_err(), "{fault}");
            assert!(carrier.push(&mut report).is_err(), "{fault}");
            let ours = Change {
                seq: 1,
                id: "ours".to_string(),
                version: 1,
                deleted: false,
            };
            assert!(carrier.outgoing(&peer, "thread", &ours).is_err(), "{fault}");
            assert_eq!((report.applied, report.pushed, report.skipped), (0, 0, 0));
            assert!(carrier.cursors.token.is_none(), "{fault}");
            assert!(carrier.cursors.push.is_empty(), "{fault}");
            assert!(carrier.strikes.is_empty(), "{fault}");
        }
    }

    #[test]
    fn a_failing_journal_loses_no_record_either_way() {
        let (mut carrier, registry) = carrier();
        let peer = carrier.member().unwrap().unwrap();
        rightkit_job_queue::rusqlite::Connection::open(registry.with_file_name("journal.db"))
            .unwrap()
            .execute_batch("DROP TABLE pulse_records")
            .unwrap();
        let mut report = CarrierReport::default();
        for _ in 0..=STRIKES {
            assert!(carrier.pull(&mut report).is_err());
        }
        assert!(carrier.strikes.is_empty());
        assert!(carrier.cursors.token.is_none());
        let ours = Change {
            seq: 1,
            id: "ours".to_string(),
            version: 1,
            deleted: false,
        };
        assert!(carrier.outgoing(&peer, "thread", &ours).is_err());
        assert_eq!((report.applied, report.skipped), (0, 0));
    }

    #[test]
    fn a_record_refused_by_rule_is_given_up_after_its_strikes() {
        let (mut carrier, _) = carrier();
        let mut record = incoming();
        record.set(F_BODY, FieldValue::Bytes(b"not a record".to_vec()));
        let mut report = CarrierReport::default();
        for _ in 1..STRIKES {
            assert!(!carrier.apply(&record, &mut report).unwrap());
        }
        assert!(carrier.apply(&record, &mut report).unwrap());
        assert_eq!((report.applied, report.skipped), (0, 1));
    }
}
