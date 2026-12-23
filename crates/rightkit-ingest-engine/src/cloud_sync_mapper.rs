//! `cloud_sync_mapper` — the app's side of the `rightkit-sync` adapter
//! traits for the `Transcript` record: the [`RecordMapper`] (wire codec lives
//! in `cloud_sync_schema.rs`) and the [`LocalStore`] over the desktop engine's history.
//!
//! Identity. The CloudKit item id and the local history row id are different
//! namespaces, and the sync engine keys everything by item id:
//!
//! * a row this Mac produced (a pasted URL or a phone-queued job `qr-<id>`) has
//!   local id `R` and publishes as item `mac-R` (`cloud_sync_bridge::transcript_item_id`);
//! * a row imported from iCloud keeps the item id as its local id
//!   (`history::import_transcript` writes the row under `item_id`), so its item
//!   id is the row id itself.
//!
//! "Imported" is remembered in `icloud-sync-items.json` ([`ImportedIds`]),
//! written *before* the import so a crash can never turn a phone transcript
//! into a duplicate `mac-<id>` publication. The sync engine's remote-version set
//! ([`PublishedView`]) is a second, independent witness.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use rightkit_ingest_protocol::HistoryRow;
use rightkit_sync::{
    ApplyOutcome, AuthProvider, ItemHeader, LocalStore, RawRecord, RecordMapper, SyncError,
    SyncResult,
};
use serde::{Deserialize, Serialize};

use crate::cloud_sync_bridge::{import_for, transcript_item_id, EngineBridge};
use crate::cloud_sync_schema::{record_type, TranscriptPayload};

/// Fields a Transcript tombstone keeps besides `id`/`updatedAt`/`deletedAt`.
/// The iOS tombstone (`SyncTombstone.fields`) nulls only the content keys, so
/// `createdAt` and `originDeviceID` survive on the record there too.
pub const TOMBSTONE_KEEP_FIELDS: &[&str] = &["createdAt", "originDeviceID"];

pub const ITEMS_FILE_NAME: &str = "icloud-sync-items.json";

/// One syncable Transcript. `payload.text` is empty when the body is
/// `deferred`: the row is already published, and its body is read from the
/// engine only if an upload really needs it (see [`TranscriptMapper::encode`]).
#[derive(Clone)]
pub struct TranscriptItem {
    pub payload: TranscriptPayload,
    deferred: Option<DeferredBody>,
}

#[derive(Clone)]
struct DeferredBody {
    local_id: String,
    engine: Arc<dyn EngineBridge>,
}

impl TranscriptItem {
    pub fn from_payload(payload: TranscriptPayload) -> Self {
        Self {
            payload,
            deferred: None,
        }
    }
}

pub struct TranscriptMapper;

impl RecordMapper for TranscriptMapper {
    type Item = TranscriptItem;

    fn record_type(&self) -> &str {
        record_type::TRANSCRIPT
    }

    fn header(&self, item: &TranscriptItem) -> ItemHeader {
        ItemHeader {
            id: item.payload.id.clone(),
            created_at_ms: item.payload.created_at_ms,
            updated_at_ms: item.payload.updated_at_ms,
            origin_device: Some(item.payload.origin_device_id.clone()),
        }
    }

    // Record name == item id (`TranscriptPayload::record_name`): the trait
    // default.

    fn encode(&self, item: &TranscriptItem, record: &mut RawRecord) {
        let Some(deferred) = &item.deferred else {
            item.payload.apply_to(record);
            return;
        };
        item.payload.apply_meta(record);
        // The save is based on the zone's own record, which already carries
        // the body. Only when it does not (a zone that lost its records) is the
        // body read from the engine.
        if record.get("text").is_some() || record.get("textAsset").is_some() {
            return;
        }
        match deferred.engine.transcript(&deferred.local_id) {
            Ok(detail) => {
                let mut full = item.payload.clone();
                full.text = detail.text;
                full.markdown = detail.md_text;
                full.apply_body(record);
            }
            Err(e) => {
                tracing::warn!(
                    target: "rightkit_ingest_engine::cloud_sync",
                    id = %item.payload.id, error = %e,
                    "transcript body unreadable while re-publishing"
                );
            }
        }
    }

    fn decode(&self, record: &RawRecord) -> Result<TranscriptItem, String> {
        TranscriptPayload::from_record(record)
            .map(TranscriptItem::from_payload)
            .ok_or_else(|| format!("malformed Transcript record {}", record.record_name))
    }

    fn tombstone_keep_fields(&self) -> &[&str] {
        TOMBSTONE_KEEP_FIELDS
    }
}

/// Item ids the engine's ledger currently believes exist in the zone
/// (`Ledger::remote_versions`). Refreshed after every pass; cleared by the
/// observer when the engine drops that knowledge mid-pass (zone loss, account
/// switch). A published row needs no body read on every pass.
#[derive(Default)]
pub struct PublishedView {
    ids: Mutex<HashSet<String>>,
}

impl PublishedView {
    pub fn contains(&self, id: &str) -> bool {
        self.ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(id)
    }

    pub fn replace(&self, ids: impl IntoIterator<Item = String>) {
        *self.ids.lock().unwrap_or_else(PoisonError::into_inner) = ids.into_iter().collect();
    }

    pub fn clear(&self) {
        self.ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

/// On-disk shape of `icloud-sync-items.json`:
///
/// ```json
/// { "imported_scopes": { "<item id>": "<account scope>" | null } }
/// ```
///
/// The value is the opaque account scope the engine's auth exposes
/// (`AuthProvider::account_scope()`; for the CloudKit helper a SHA-256 hex of
/// container|zone|user record) under which the row was imported; `null` when
/// the auth exposes no scope. No Apple ID or other personal identifier is ever
/// stored.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct ImportedFile {
    imported_scopes: BTreeMap<String, Option<String>>,
}

/// Local row ids that are themselves CloudKit item ids (rows imported from
/// iCloud), each with the account scope it was imported under. Durable before
/// each import. Entries are never dropped on an account switch: they are what
/// keeps account A's rows from being offered to account B, and what makes them
/// "already published" again when the user returns to A.
pub struct ImportedIds {
    path: PathBuf,
    scopes: Mutex<BTreeMap<String, Option<String>>>,
}

impl ImportedIds {
    pub fn open(dir: &Path) -> Self {
        let path = dir.join(ITEMS_FILE_NAME);
        let scopes = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<ImportedFile>(&bytes) {
                Ok(file) => file.imported_scopes,
                Err(e) => {
                    tracing::warn!(
                        target: "rightkit_ingest_engine::cloud_sync",
                        file = %path.display(), error = %e,
                        "imported-id list unreadable; relying on the ledger's remote versions"
                    );
                    BTreeMap::new()
                }
            },
            Err(_) => BTreeMap::new(),
        };
        Self {
            path,
            scopes: Mutex::new(scopes),
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.scopes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(id)
    }

    /// `Some(scope)` when `id` was imported (the scope it was imported under,
    /// itself `None` for an auth without scopes); `None` for a local row.
    pub fn scope_of(&self, id: &str) -> Option<Option<String>> {
        self.scopes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    /// Record `id` as imported under `scope` and persist before returning. Err
    /// leaves the in-memory map unchanged.
    pub fn insert_durable(&self, id: &str, scope: Option<String>) -> Result<(), String> {
        let mut scopes = self.scopes.lock().unwrap_or_else(PoisonError::into_inner);
        if scopes.get(id) == Some(&scope) {
            return Ok(());
        }
        let mut next = scopes.clone();
        next.insert(id.to_string(), scope);
        let bytes = serde_json::to_vec_pretty(&ImportedFile {
            imported_scopes: next.clone(),
        })
        .map_err(|e| e.to_string())?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        rightkit_fs::atomic_write_private(&self.path, &bytes).map_err(|e| e.to_string())?;
        *scopes = next;
        Ok(())
    }
}

/// The desktop history as the sync engine's [`LocalStore`].
pub struct EngineLocalStore {
    engine: Arc<dyn EngineBridge>,
    imported: Arc<ImportedIds>,
    published: Arc<PublishedView>,
    auth: Arc<dyn AuthProvider>,
    device_id: String,
}

impl EngineLocalStore {
    pub fn new(
        engine: Arc<dyn EngineBridge>,
        imported: Arc<ImportedIds>,
        published: Arc<PublishedView>,
        auth: Arc<dyn AuthProvider>,
        device_id: String,
    ) -> Self {
        Self {
            engine,
            imported,
            published,
            auth,
            device_id,
        }
    }

    /// CloudKit item id of a local history row.
    fn item_id_for(&self, local_id: &str) -> String {
        if self.imported.contains(local_id) || self.published.contains(local_id) {
            local_id.to_string()
        } else {
            transcript_item_id(local_id)
        }
    }

    fn history(&self) -> SyncResult<Vec<HistoryRow>> {
        self.engine.history().map_err(SyncError::Transient)
    }

    /// `None` when the row cannot be published yet (its body is unreadable):
    /// it is retried every pass. Such a row is never one the ledger already
    /// published, because published rows read no body.
    ///
    /// Account isolation: a row imported under another account scope is never
    /// offered for upload to the current account (unless the current ledger
    /// itself already lists it as published). Rows without an import record
    /// are this Mac's own and are always candidates.
    fn item_for_row(&self, row: &HistoryRow, scope: &Option<String>) -> Option<TranscriptItem> {
        if let Some(imported_under) = self.imported.scope_of(&row.id) {
            if imported_under != *scope && !self.published.contains(&row.id) {
                return None;
            }
        }
        let item_id = self.item_id_for(&row.id);
        let own = item_id != row.id;
        // Epoch seconds, as written by the engine and by `import_transcript`.
        // An unparsable value (not produced by the engine) sorts first.
        let created_at_ms = row
            .created_at
            .trim()
            .parse::<i64>()
            .map(|secs| secs.saturating_mul(1000))
            .unwrap_or(0);
        let request_id = if own {
            row.id.strip_prefix("qr-").map(str::to_string)
        } else {
            None
        };
        let mut payload = TranscriptPayload {
            id: item_id.clone(),
            title: row.title.clone(),
            text: String::new(),
            markdown: None,
            timed_json: None, // engine timed_text is not the iOS segments JSON
            source: row.url.clone(),
            kind: Some(row.kind.as_str().to_string()),
            duration_s: row.duration_s,
            created_at_ms,
            // A row has no edit time: version == origin time, so a local row
            // never outranks its own published copy (strictly-newer rule).
            updated_at_ms: created_at_ms,
            origin_device_id: if own {
                self.device_id.clone()
            } else {
                "unknown".to_string()
            },
            request_id,
        };
        if self.published.contains(&item_id) {
            return Some(TranscriptItem {
                payload,
                deferred: Some(DeferredBody {
                    local_id: row.id.clone(),
                    engine: self.engine.clone(),
                }),
            });
        }
        match self.engine.transcript(&row.id) {
            Ok(detail) => {
                payload.title = detail.title.or_else(|| row.title.clone());
                payload.text = detail.text;
                payload.markdown = detail.md_text;
                Some(TranscriptItem::from_payload(payload))
            }
            Err(e) => {
                tracing::warn!(
                    target: "rightkit_ingest_engine::cloud_sync",
                    id = %row.id, error = %e,
                    "transcript unreadable; skipping publish this pass"
                );
                None
            }
        }
    }
}

impl LocalStore<TranscriptItem> for EngineLocalStore {
    /// A failed history read fails the pass: returning a short list would let
    /// the engine infer deletions for every row that was merely not listed.
    fn all(&self) -> SyncResult<Vec<TranscriptItem>> {
        let rows = self.history()?;
        // Valid here: the engine checks availability before reading local state.
        let scope = self.auth.account_scope();
        // Account changes are fenced by the sync engine itself
        // (`require_consent_on_scope_change`): a pass on a new account does not
        // reach this method until the user has answered, and a "start fresh"
        // answer withholds every local id from the new account.
        Ok(rows
            .iter()
            .filter_map(|row| self.item_for_row(row, &scope))
            .collect())
    }

    fn remove(&self, id: &str) -> SyncResult<()> {
        let rows = self.history()?;
        let Some(row) = rows.iter().find(|row| self.item_id_for(&row.id) == id) else {
            return Ok(()); // already gone locally
        };
        if let Err(e) = self.engine.delete_transcript(&row.id) {
            // As before the port: the tombstone still lands in the ledger and
            // blocks re-upload; the row survives locally and the failure is
            // logged.
            tracing::warn!(
                target: "rightkit_ingest_engine::cloud_sync",
                item = %id, error = %e,
                "local delete for cloud tombstone failed"
            );
        }
        Ok(())
    }

    fn apply_remote(&self, items: &[TranscriptItem]) -> SyncResult<Vec<ApplyOutcome>> {
        let rows = self.history()?;
        let scope = self.auth.account_scope();
        let mut outcomes = Vec::with_capacity(items.len());
        for item in items {
            let id = &item.payload.id;
            // A row this Mac produced (`mac-R` <-> R) is never re-imported:
            // that would add a second row `mac-R` next to R.
            let own_row_exists = rows
                .iter()
                .any(|row| row.id != *id && self.item_id_for(&row.id) == *id);
            if own_row_exists {
                outcomes.push(ApplyOutcome::Applied);
                continue;
            }
            if let Err(e) = self.imported.insert_durable(id, scope.clone()) {
                outcomes.push(ApplyOutcome::Deferred(format!(
                    "could not record import of {id}: {e}"
                )));
                continue;
            }
            let import = import_for(&item.payload);
            outcomes.push(match self.engine.import_transcript(&import) {
                Ok(_) => ApplyOutcome::Applied,
                Err(e) => ApplyOutcome::Deferred(e),
            });
        }
        Ok(outcomes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_bridge::FakeBridge;
    use rightkit_sync::FieldValue;

    /// An auth that reports a fixed account scope.
    struct Scoped(Option<String>);

    impl AuthProvider for Scoped {
        fn availability(&self) -> SyncResult<()> {
            Ok(())
        }

        fn account_scope(&self) -> Option<String> {
            self.0.clone()
        }
    }

    struct Fixture {
        bridge: Arc<FakeBridge>,
        imported: Arc<ImportedIds>,
        published: Arc<PublishedView>,
        store: EngineLocalStore,
        dir: tempfile::TempDir,
    }

    fn fixture_in(dir: tempfile::TempDir, bridge: Arc<FakeBridge>, scope: Option<&str>) -> Fixture {
        let imported = Arc::new(ImportedIds::open(dir.path()));
        let published = Arc::new(PublishedView::default());
        let store = EngineLocalStore::new(
            bridge.clone(),
            imported.clone(),
            published.clone(),
            Arc::new(Scoped(scope.map(str::to_string))),
            "mac-device".to_string(),
        );
        Fixture {
            bridge,
            imported,
            published,
            store,
            dir,
        }
    }

    fn fixture(scope: Option<&str>) -> Fixture {
        fixture_in(
            tempfile::tempdir().unwrap(),
            Arc::new(FakeBridge::default()),
            scope,
        )
    }

    fn payload(id: &str) -> TranscriptPayload {
        TranscriptPayload {
            id: id.to_string(),
            title: Some("Title".into()),
            text: "body".into(),
            markdown: None,
            timed_json: None,
            source: "https://example.com".into(),
            kind: Some("article".into()),
            duration_s: None,
            created_at_ms: 5,
            updated_at_ms: 6,
            origin_device_id: "phone".into(),
            request_id: None,
        }
    }

    #[test]
    fn a_mac_row_publishes_as_a_mac_item_with_its_body_and_this_devices_origin() {
        let f = fixture(None);
        f.bridge.add_row("r1", "hello");
        let items = f.store.all().unwrap();
        assert_eq!(items.len(), 1);
        let p = &items[0].payload;
        assert_eq!(p.id, "mac-r1");
        assert_eq!(p.text, "hello");
        assert_eq!(p.origin_device_id, "mac-device");
        assert_eq!(p.created_at_ms, 1_000_000, "history stores epoch seconds");
        assert_eq!(p.updated_at_ms, p.created_at_ms, "a row has no edit time");
        assert_eq!(p.request_id, None);
    }

    #[test]
    fn a_phone_queued_job_row_links_back_to_its_request() {
        let f = fixture(None);
        f.bridge.add_row("qr-abc", "done");
        let items = f.store.all().unwrap();
        assert_eq!(items[0].payload.id, "mac-qr-abc");
        assert_eq!(items[0].payload.request_id.as_deref(), Some("abc"));
    }

    #[test]
    fn an_imported_row_keeps_its_item_id_and_an_unknown_origin() {
        let f = fixture(Some("A"));
        f.imported.insert_durable("p1", Some("A".into())).unwrap();
        f.bridge.add_row("p1", "from the phone");
        let items = f.store.all().unwrap();
        assert_eq!(items[0].payload.id, "p1");
        assert_eq!(items[0].payload.origin_device_id, "unknown");
        assert_eq!(items[0].payload.request_id, None);
    }

    #[test]
    fn a_row_imported_under_another_account_is_not_offered_unless_that_account_holds_it() {
        let f = fixture(Some("B"));
        f.imported.insert_durable("p1", Some("A".into())).unwrap();
        f.bridge.add_row("p1", "account A's row");
        assert!(
            f.store.all().unwrap().is_empty(),
            "never offered to account B"
        );

        f.published.replace(["p1".to_string()]);
        let items = f.store.all().unwrap();
        assert_eq!(
            items.len(),
            1,
            "but B's ledger already lists it as published"
        );
        assert_eq!(items[0].payload.id, "p1");
    }

    #[test]
    fn a_row_imported_without_scopes_stays_a_candidate_without_scopes() {
        let f = fixture(None);
        f.imported.insert_durable("p1", None).unwrap();
        f.bridge.add_row("p1", "imported without scopes");
        assert_eq!(f.store.all().unwrap().len(), 1);
    }

    #[test]
    fn an_unreadable_body_skips_the_row_for_this_pass_only() {
        let f = fixture(None);
        f.bridge.add_row("r1", "hello");
        f.bridge.add_row("r2", "world");
        f.bridge.make_unreadable("r1");
        let items = f.store.all().unwrap();
        assert_eq!(
            items
                .iter()
                .map(|i| i.payload.id.as_str())
                .collect::<Vec<_>>(),
            ["mac-r2"]
        );
    }

    #[test]
    fn a_failed_history_read_fails_the_pass_instead_of_inferring_deletions() {
        let f = fixture(None);
        f.bridge.fail_history_with("db busy");
        assert_eq!(
            f.store.all().err(),
            Some(SyncError::Transient("db busy".into()))
        );
    }

    #[test]
    fn a_published_row_defers_its_body_and_the_save_reads_it_only_when_the_zone_lost_it() {
        let f = fixture(None);
        f.bridge.add_row("r1", "from history");
        f.published.replace(["mac-r1".to_string()]);
        let items = f.store.all().unwrap();
        assert_eq!(
            items[0].payload.text, "",
            "a published row reads no body in `all`"
        );
        // The zone's own record already carries the body: nothing is read.
        let mut zone_record = RawRecord::new(record_type::TRANSCRIPT, "mac-r1");
        zone_record.set("text", FieldValue::Text("zone body".into()));
        TranscriptMapper.encode(&items[0], &mut zone_record);
        assert_eq!(zone_record.text("text").as_deref(), Some("zone body"));
        // A zone that lost the record: the body comes from the engine.
        let mut fresh = RawRecord::new(record_type::TRANSCRIPT, "mac-r1");
        TranscriptMapper.encode(&items[0], &mut fresh);
        assert_eq!(fresh.text("text").as_deref(), Some("from history"));
    }

    #[test]
    fn a_new_item_encodes_with_its_full_payload() {
        let mut record = RawRecord::new(record_type::TRANSCRIPT, "p1");
        TranscriptMapper.encode(&TranscriptItem::from_payload(payload("p1")), &mut record);
        assert_eq!(record.text("text").as_deref(), Some("body"));
        assert_eq!(record.text("title").as_deref(), Some("Title"));
    }

    #[test]
    fn decode_round_trips_and_quarantines_a_malformed_record() {
        let mut record = RawRecord::new(record_type::TRANSCRIPT, "p1");
        payload("p1").apply_to(&mut record);
        let item = TranscriptMapper.decode(&record).unwrap();
        assert_eq!(item.payload.id, "p1");
        assert_eq!(
            TranscriptMapper.header(&item).origin_device.as_deref(),
            Some("phone")
        );
        assert_eq!(TranscriptMapper.header(&item).updated_at_ms, 6);
        let bad = RawRecord::new(record_type::TRANSCRIPT, "broken");
        assert!(TranscriptMapper
            .decode(&bad)
            .err()
            .unwrap()
            .contains("broken"));
        assert_eq!(TranscriptMapper.record_type(), "Transcript");
        assert_eq!(
            TranscriptMapper.tombstone_keep_fields(),
            TOMBSTONE_KEEP_FIELDS
        );
    }

    #[test]
    fn a_remote_item_is_imported_after_its_id_is_recorded_durably() {
        let f = fixture(Some("A"));
        let outcomes = f
            .store
            .apply_remote(&[TranscriptItem::from_payload(payload("p1"))])
            .unwrap();
        assert_eq!(outcomes, vec![ApplyOutcome::Applied]);
        let imported = f.bridge.imported();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].item_id, "p1");
        assert_eq!(imported[0].origin_device_id.as_deref(), Some("phone"));
        assert_eq!(f.imported.scope_of("p1"), Some(Some("A".to_string())));
        assert!(
            ImportedIds::open(f.dir.path()).contains("p1"),
            "durable across a relaunch"
        );
    }

    #[test]
    fn a_remote_copy_of_a_mac_row_is_never_imported_again() {
        let f = fixture(None);
        f.bridge.add_row("r1", "mine");
        let outcomes = f
            .store
            .apply_remote(&[TranscriptItem::from_payload(payload("mac-r1"))])
            .unwrap();
        assert_eq!(outcomes, vec![ApplyOutcome::Applied]);
        assert!(f.bridge.imported().is_empty());
        assert!(!f.imported.contains("mac-r1"));
        assert_eq!(
            f.bridge.row_ids(),
            vec!["r1".to_string()],
            "no duplicate row appears"
        );
    }

    #[test]
    fn a_failed_import_is_deferred_not_lost() {
        let f = fixture(None);
        f.bridge.fail_import_with("disk full");
        let outcomes = f
            .store
            .apply_remote(&[TranscriptItem::from_payload(payload("p1"))])
            .unwrap();
        assert_eq!(outcomes, vec![ApplyOutcome::Deferred("disk full".into())]);
    }

    #[test]
    fn an_import_that_cannot_be_recorded_is_deferred_and_not_attempted() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        let bridge = Arc::new(FakeBridge::default());
        let imported = Arc::new(ImportedIds::open(&blocker));
        let store = EngineLocalStore::new(
            bridge.clone(),
            imported.clone(),
            Arc::new(PublishedView::default()),
            Arc::new(Scoped(None)),
            "mac-device".to_string(),
        );
        let outcomes = store
            .apply_remote(&[TranscriptItem::from_payload(payload("p1"))])
            .unwrap();
        assert!(matches!(&outcomes[0], ApplyOutcome::Deferred(message) if message.contains("p1")));
        assert!(
            bridge.imported().is_empty(),
            "no import without a durable record of it"
        );
        assert!(
            !imported.contains("p1"),
            "memory is unchanged when the write fails"
        );
    }

    #[test]
    fn a_tombstone_deletes_the_local_row_behind_the_item_id() {
        let f = fixture(None);
        f.bridge.add_row("r1", "mine");
        f.bridge.add_row("p1", "phone row");
        f.imported.insert_durable("p1", None).unwrap();
        f.store.remove("mac-r1").unwrap();
        f.store.remove("p1").unwrap();
        f.store.remove("never-existed").unwrap();
        assert_eq!(f.bridge.deleted(), vec!["r1".to_string(), "p1".to_string()]);
    }

    #[test]
    fn imported_ids_persist_and_tell_no_scope_from_not_imported() {
        let dir = tempfile::tempdir().unwrap();
        let ids = ImportedIds::open(dir.path());
        assert_eq!(ids.scope_of("x"), None);
        ids.insert_durable("x", None).unwrap();
        ids.insert_durable("y", Some("A".into())).unwrap();
        assert_eq!(ids.scope_of("x"), Some(None));
        let reopened = ImportedIds::open(dir.path());
        assert_eq!(reopened.scope_of("x"), Some(None));
        assert_eq!(reopened.scope_of("y"), Some(Some("A".to_string())));
        assert!(!reopened.contains("z"));
    }

    #[test]
    fn an_unreadable_imported_list_starts_empty_and_can_be_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(ITEMS_FILE_NAME), b"{broken").unwrap();
        let ids = ImportedIds::open(dir.path());
        assert!(!ids.contains("x"));
        ids.insert_durable("x", None).unwrap();
        assert!(ImportedIds::open(dir.path()).contains("x"));
    }

    #[test]
    fn the_published_view_replaces_and_clears() {
        let view = PublishedView::default();
        assert!(!view.contains("a"));
        view.replace(["a".to_string(), "b".to_string()]);
        assert!(view.contains("a") && view.contains("b"));
        view.replace(["c".to_string()]);
        assert!(!view.contains("a") && view.contains("c"));
        view.clear();
        assert!(!view.contains("c"));
    }
}
