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
