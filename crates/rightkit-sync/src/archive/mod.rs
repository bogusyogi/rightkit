//! Sealed transcript archive (feature `archive`): read-only inventory, a byte budget that is off
//! until the host turns it on, and sealed multipart upload and restore over an [`ArchiveStore`].
//!
//! Object layout: `a/<id>/p<index>` sealed parts, `a/<id>/m` the sealed manifest (the commit
//! point), `t/<id>` the deletion marker. `<id>` is a keyed digest of scope and content, so no
//! path, title or prompt reaches a name. Bodies are sealed by [`RecordCipher`], bound to their
//! own object name, so a part cannot be moved, reordered or swapped unnoticed.
//!
//! One [`Archive`] owns one ledger; do not open a ledger twice.

mod inventory;
mod select;
#[cfg(feature = "http")]
mod server;
mod store;
#[cfg(test)]
mod tests;

pub use inventory::{inventory, Eligibility, InventoryItem, InventoryReport, ProviderInventory};
pub use select::{session_roots, settled_sessions};
#[cfg(feature = "http")]
pub use server::ServerArchiveStore;
pub use store::{ArchiveStore, DirectoryStore, ListEntry, ListPage};

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

use ring::{digest, hmac};
use serde::{Deserialize, Serialize};

use crate::cipher::{RecordCipher, VersionedKeyProvider, ENC_FIELD};
use crate::error::{SyncError, SyncResult};
use crate::record::{FieldValue, RawRecord};
use crate::storage::LedgerStorage;
use crate::vault::PutResult;

/// The most the pilot may hold, whatever the account headroom is.
pub const PILOT_CAP_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const PART_BYTES: usize = 8 * 1024 * 1024;
const PART_OVERHEAD: u64 = 256;
const MANIFEST_OVERHEAD: u64 = 1024;
const PAGE: usize = 500;
const DATA: &str = "data";

/// Off by default. `account_headroom` is the most bytes the verified account budget lets this
/// archive hold after other workloads are reserved; `None` (unknown) pauses new uploads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Budget {
    pub enabled: bool,
    pub account_headroom: Option<u64>,
}

impl Budget {
    fn limit(&self) -> u64 {
        self.account_headroom.unwrap_or(0).min(PILOT_CAP_BYTES)
    }
}

/// Why an upload did not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pause {
    Disabled,
    HeadroomUnknown,
    BudgetExhausted,
}

/// What the ledger holds an object's bytes as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Held {
    Reserved,
    Committed,
    PendingCleanup,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    bytes: u64,
    held: Held,
    /// Set for a reservation this ledger made; only those are ever reclaimed as abandoned.
    reserved_at_ms: Option<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Ledger {
    budget: Budget,
    objects: BTreeMap<String, Entry>,
    backlog: BTreeMap<String, (u64, Pause)>,
}

/// Byte totals for the host to show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    pub reserved: u64,
    pub committed: u64,
    pub pending_cleanup: u64,
    pub limit: u64,
    pub backlog_items: usize,
    pub backlog_bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Upload {
    /// Sealed and accepted by the store, the manifest last. Nothing is read back here;
    /// [`Archive::restore`] verifies. `id` names it in the catalog.
    Committed {
        id: String,
    },
    /// Nothing was sent; the source stays and is listed in the backlog.
    Paused(Pause),
    Deleted {
        id: String,
    },
}

/// Where a transcript's original can be had from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveState {
    Available,
    LocalOnly,
    Cold,
    Deleted,
    Unavailable,
}

/// The authenticated, ordered description of one archived transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub scope: String,
    /// Host provenance (sealed, so the store never sees it).
    pub source: String,
    pub len: u64,
    pub sha256: String,
    pub parts: Vec<PartRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartRef {
    pub len: u64,
    pub sha256: String,
}

pub struct Archive {
    store: Arc<dyn ArchiveStore>,
    cipher: RecordCipher,
    name_key: hmac::Key,
    ledger_storage: Box<dyn LedgerStorage>,
    ledger: Ledger,
    part_bytes: usize,
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn sha_hex(bytes: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, bytes).as_ref())
}

pub(crate) fn io_error(error: std::io::Error) -> SyncError {
    SyncError::Persistence(format!("archive file: {}", error.kind()))
}

pub(crate) fn hash_reader(mut reader: impl Read) -> SyncResult<(u64, String)> {
    let mut context = digest::Context::new(&digest::SHA256);
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(io_error)?;
        if n == 0 {
            return Ok((len, hex(context.finish().as_ref())));
        }
        context.update(&buf[..n]);
        len += n as u64;
    }
}

fn damaged(what: &str) -> SyncError {
    SyncError::Persistence(format!("archive {what}"))
}

fn source_changed() -> SyncError {
    damaged("source changed during upload")
}

impl Archive {
    /// `keys` seal the bodies and `name_key` names the objects; both must be the same on every
    /// device that restores.
    pub fn open(
        store: Arc<dyn ArchiveStore>,
        keys: Arc<dyn VersionedKeyProvider>,
        name_key: &[u8; 32],
        ledger_storage: Box<dyn LedgerStorage>,
    ) -> SyncResult<Self> {
        let ledger = match ledger_storage.load().map_err(SyncError::Persistence)? {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| damaged("ledger damaged"))?,
            None => Ledger::default(),
        };
        Ok(Self {
            store,
            cipher: RecordCipher::new_versioned("transcript-archive", keys),
            name_key: hmac::Key::new(hmac::HMAC_SHA256, name_key),
            ledger_storage,
            ledger,
            part_bytes: PART_BYTES,
        })
    }

    pub fn set_budget(&mut self, budget: Budget) -> SyncResult<()> {
        self.ledger.budget = budget;
        self.save()
    }

    pub fn usage(&self) -> Usage {
        let mut usage = Usage {
            limit: self.ledger.budget.limit(),
            backlog_items: self.ledger.backlog.len(),
            backlog_bytes: self.ledger.backlog.values().map(|(b, _)| *b).sum(),
            ..Usage::default()
        };
        for entry in self.ledger.objects.values() {
            match entry.held {
                Held::Reserved => usage.reserved += entry.bytes,
                Held::Committed => usage.committed += entry.bytes,
                Held::PendingCleanup => usage.pending_cleanup += entry.bytes,
            }
        }
        usage
    }

    fn save(&self) -> SyncResult<()> {
        let bytes = serde_json::to_vec(&self.ledger).map_err(|_| damaged("ledger encoding"))?;
        self.ledger_storage
            .save(&bytes)
            .map_err(SyncError::Persistence)
    }

    fn object_id(&self, scope: &str, sha256: &str) -> String {
        let mut input = (scope.len() as u64).to_be_bytes().to_vec();
        input.extend_from_slice(scope.as_bytes());
        input.extend_from_slice(sha256.as_bytes());
        hex(&hmac::sign(&self.name_key, &input).as_ref()[..12])
    }

    fn seal(&self, key: &str, data: Vec<u8>) -> SyncResult<Vec<u8>> {
        let mut record = RawRecord::new("ArchiveObject", key);
        record.set(DATA, FieldValue::Bytes(data));
        match self.cipher.seal(&record)?.fields.remove(ENC_FIELD) {
            Some(FieldValue::Bytes(sealed)) => Ok(sealed),
            _ => Err(damaged("sealing failed")),
        }
    }

    fn unseal(&self, key: &str, body: Vec<u8>) -> SyncResult<Vec<u8>> {
        let mut record = RawRecord::new("ArchiveObject", key);
        record.set(ENC_FIELD, FieldValue::Bytes(body));
        let mut opened = self
            .cipher
            .open(&record)
            .map_err(|e| damaged(&format!("object refused: {e}")))?;
        match opened.fields.remove(DATA) {
            Some(FieldValue::Bytes(data)) => Ok(data),
            _ => Err(damaged("object has no data")),
        }
    }

    /// The plaintext at `key`, or `None` when the store has no such object.
    fn read(&self, key: &str) -> SyncResult<Option<Vec<u8>>> {
        match self.store.get(key)? {
            Some(object) => self.unseal(key, object.body).map(Some),
            None => Ok(None),
        }
    }

    /// Store `data` sealed at `key` and return the sealed size. A retry accepts what an earlier
    /// attempt (or one whose answer was lost) already stored, and repairs a damaged object.
    fn write(&self, key: &str, data: &[u8]) -> SyncResult<u64> {
        if let Some(object) = self.store.get(key)? {
            let size = object.body.len() as u64;
            if self.unseal(key, object.body).is_ok_and(|old| old == data) {
                return Ok(size);
            }
            let sealed = self.seal(key, data.to_vec())?;
            return match self.store.put_if_match(key, &sealed, &object.etag)? {
                PutResult::Stored { .. } => Ok(sealed.len() as u64),
                PutResult::PreconditionFailed => Err(SyncError::Conflict),
            };
        }
        let sealed = self.seal(key, data.to_vec())?;
        match self.store.put_if_absent(key, &sealed) {
            Ok(PutResult::Stored { .. }) => Ok(sealed.len() as u64),
            Ok(PutResult::PreconditionFailed) => Err(SyncError::Conflict),
            Err(error) => match self.store.get(key) {
                Ok(Some(object)) if object.body == sealed => Ok(sealed.len() as u64),
                _ => Err(error),
            },
        }
    }

    fn tombstoned(&self, id: &str) -> SyncResult<bool> {
        Ok(self.store.get(&format!("t/{id}"))?.is_some())
    }

    /// The opened manifest of `id`, or `None` when it was never committed.
    pub fn manifest(&self, id: &str) -> SyncResult<Option<Manifest>> {
        self.read(&format!("a/{id}/m"))?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| damaged("manifest damaged")))
            .transpose()
    }

    /// Every committed transcript the store holds, from any device, that is not deleted.
    pub fn catalog(&self) -> SyncResult<Vec<(String, Manifest)>> {
        let mut out = Vec::new();
        for entry in self.keys_under("a/")? {
            let Some(id) = entry.key[2..].strip_suffix("/m") else {
                continue;
            };
            if self.tombstoned(id)? {
                continue;
            }
            if let Some(manifest) = self.manifest(id)? {
                out.push((id.to_string(), manifest));
            }
        }
        Ok(out)
    }

    /// Seal and store one transcript. Bytes are reserved before anything is sent; an interrupted
    /// call keeps its reservation and calling again resumes it.
    ///
    /// Fails when the file is rewritten during the call: no manifest is written for bytes that
    /// do not match the content `id` names.
    pub fn upload(
        &mut self,
        scope: &str,
        source: &str,
        path: &Path,
        now_ms: i64,
    ) -> SyncResult<Upload> {
        let mut file = File::open(path).map_err(io_error)?;
        let (len, sha256) = hash_reader(&mut file)?;
        let id = self.object_id(scope, &sha256);
        if self.tombstoned(&id)? {
            self.ledger.backlog.remove(&id);
            self.save()?;
            return Ok(Upload::Deleted { id });
        }
        let published = self.manifest(&id)?;
        if published.is_some() && self.ledger.objects.contains_key(&id) {
            self.commit(&id, None)?;
            return Ok(Upload::Committed { id });
        }
        let parts = len.div_ceil(self.part_bytes as u64);
        let need = len + parts * PART_OVERHEAD + source.len() as u64 + MANIFEST_OVERHEAD;
        if !self.ledger.objects.contains_key(&id) {
            let used: u64 = self.ledger.objects.values().map(|e| e.bytes).sum();
            let budget = &self.ledger.budget;
            let pause = if !budget.enabled {
                Some(Pause::Disabled)
            } else if budget.account_headroom.is_none() {
                Some(Pause::HeadroomUnknown)
            } else if used.saturating_add(need) > budget.limit() {
                Some(Pause::BudgetExhausted)
            } else {
                None
            };
            if let Some(pause) = pause {
                self.ledger.backlog.insert(id, (len, pause));
                self.save()?;
                return Ok(Upload::Paused(pause));
            }
            self.ledger.objects.insert(
                id.clone(),
                Entry {
                    bytes: need,
                    held: Held::Reserved,
                    reserved_at_ms: Some(now_ms),
                },
            );
            self.save()?;
        }
        file.seek(SeekFrom::Start(0)).map_err(io_error)?;
        let mut manifest = Manifest {
            scope: scope.to_string(),
            source: source.to_string(),
            len,
            sha256,
            parts: Vec::new(),
        };
        let mut stored = 0;
        let mut left = len;
        let mut sent = digest::Context::new(&digest::SHA256);
        while left > 0 {
            let mut part = vec![0u8; left.min(self.part_bytes as u64) as usize];
            file.read_exact(&mut part).map_err(io_error)?;
            left -= part.len() as u64;
            let digest = sha_hex(&part);
            // Never write other bytes over a part another device has already committed.
            if published.as_ref().is_some_and(|m| {
                m.parts
                    .get(manifest.parts.len())
                    .is_none_or(|p| p.sha256 != digest)
            }) {
                return Err(source_changed());
            }
            sent.update(&part);
            stored += self.write(&format!("a/{id}/p{:06}", manifest.parts.len()), &part)?;
            manifest.parts.push(PartRef {
                len: part.len() as u64,
                sha256: digest,
            });
        }
        if hex(sent.finish().as_ref()) != manifest.sha256 {
            return Err(source_changed());
        }
        let body = serde_json::to_vec(&manifest).map_err(|_| damaged("manifest encoding"))?;
        let key = format!("a/{id}/m");
        // Another device may have committed the same content with another `source`.
        stored += match self.store.get(&key)? {
            Some(object) if self.unseal(&key, object.body.clone()).is_ok() => {
                object.body.len() as u64
            }
            _ => self.write(&key, &body)?,
        };
        if self.tombstoned(&id)? {
            self.hold(&id, Held::PendingCleanup)?;
            return Ok(Upload::Deleted { id });
        }
        self.commit(&id, Some(stored))?;
        Ok(Upload::Committed { id })
    }

    fn commit(&mut self, id: &str, bytes: Option<u64>) -> SyncResult<()> {
        self.ledger.backlog.remove(id);
        if let Some(entry) = self.ledger.objects.get_mut(id) {
            entry.bytes = bytes.unwrap_or(entry.bytes);
            entry.held = Held::Committed;
            entry.reserved_at_ms = None;
        }
        self.save()
    }

    fn hold(&mut self, id: &str, held: Held) -> SyncResult<()> {
        self.ledger.backlog.remove(id);
        if let Some(entry) = self.ledger.objects.get_mut(id) {
            entry.held = held;
        }
        self.save()
    }

    /// Restore the exact bytes of `id` to `destination`. Nothing is left there unless every part
    /// and the whole file verify.
    pub fn restore(&self, id: &str, destination: &Path) -> SyncResult<Manifest> {
        if self.tombstoned(id)? {
            return Err(damaged("object was deleted"));
        }
        let manifest = self
            .manifest(id)?
            .ok_or_else(|| damaged("object unavailable"))?;
        let mut partial = destination.as_os_str().to_owned();
        partial.push(".partial");
        let partial = std::path::PathBuf::from(partial);
        let written = self
            .write_parts(id, &manifest, &partial)
            .and_then(|()| std::fs::rename(&partial, destination).map_err(io_error));
        if written.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        written.map(|()| manifest)
    }

    fn write_parts(&self, id: &str, manifest: &Manifest, path: &Path) -> SyncResult<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut out = options.open(path).map_err(io_error)?;
        let mut whole = digest::Context::new(&digest::SHA256);
        for (index, expected) in manifest.parts.iter().enumerate() {
            let part = self
                .read(&format!("a/{id}/p{index:06}"))?
                .ok_or_else(|| damaged("part missing"))?;
            if part.len() as u64 != expected.len || sha_hex(&part) != expected.sha256 {
                return Err(damaged("part does not match the manifest"));
            }
            whole.update(&part);
            out.write_all(&part).map_err(io_error)?;
        }
        if hex(whole.finish().as_ref()) != manifest.sha256 {
            return Err(damaged("restored bytes do not match"));
        }
        out.sync_all().map_err(io_error)
    }

    /// `local` and `cold` say whether the host still has the original or an approved cold copy.
    /// A deletion marker beats every copy; a store that cannot answer reads as unavailable.
    pub fn state(&self, id: &str, local: bool, cold: bool) -> ArchiveState {
        match self.tombstoned(id) {
            Ok(true) => return ArchiveState::Deleted,
            Ok(false) if matches!(self.manifest(id), Ok(Some(_))) => {
                return ArchiveState::Available
            }
            _ => {}
        }
        if local {
            ArchiveState::LocalOnly
        } else if cold {
            ArchiveState::Cold
        } else {
            ArchiveState::Unavailable
        }
    }

    /// Write the deletion marker. Stored bytes stay counted until [`Archive::cleanup`].
    pub fn delete(&mut self, id: &str) -> SyncResult<()> {
        self.write(&format!("t/{id}"), b"deleted")
            .map(|_| ())
            .or_else(|error| match self.tombstoned(id) {
                Ok(true) => Ok(()),
                _ => Err(error),
            })?;
        self.hold(id, Held::PendingCleanup)
    }

    fn keys_under(&self, prefix: &str) -> SyncResult<Vec<ListEntry>> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page = self.store.list_page(prefix, cursor.as_deref(), PAGE)?;
            all.extend(page.entries);
            match page.next {
                Some(next) => cursor = Some(next),
                None => return Ok(all),
            }
        }
    }

    fn remove_objects(&self, id: &str) -> SyncResult<()> {
        let mut entries = self.keys_under(&format!("a/{id}/"))?;
        // The manifest goes first, so a half-removed object never reads as available.
        entries.sort_by_key(|e| !e.key.ends_with("/m"));
        entries.iter().try_for_each(|e| self.store.delete(&e.key))
    }

    /// Remove the stored bytes of deleted transcripts and release them. The markers stay. The
    /// host calls this only when the owner approved the cleanup.
    pub fn cleanup(&mut self) -> SyncResult<usize> {
        let mut removed = 0;
        for marker in self.keys_under("t/")? {
            let Some(id) = marker.key.strip_prefix("t/") else {
                continue;
            };
            self.remove_objects(id)?;
            if self.ledger.objects.remove(id).is_some() {
                removed += 1;
                self.save()?;
            }
        }
        Ok(removed)
    }

    /// Bring the ledger in line with the paged store listing: count every stored object once,
    /// commit reservations whose manifest landed, and drop this ledger's own unfinished uploads
    /// that are at least `abandoned_after_ms` old.
    pub fn reconcile(&mut self, now_ms: i64, abandoned_after_ms: i64) -> SyncResult<()> {
        let mut listed: BTreeMap<String, (u64, bool)> = BTreeMap::new();
        for entry in self.keys_under("a/")? {
            if let Some((id, name)) = entry.key[2..].split_once('/') {
                let slot = listed.entry(id.to_string()).or_default();
                slot.0 += entry.size;
                slot.1 |= name == "m";
            }
        }
        let ids: Vec<String> = listed
            .keys()
            .chain(self.ledger.objects.keys())
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        for id in ids {
            let stored = listed.get(&id).copied();
            let deleted = self.tombstoned(&id)?;
            let manifest = stored.is_some_and(|s| s.1);
            let entry = self.ledger.objects.get(&id);
            let mine = entry.and_then(|e| e.reserved_at_ms);
            let abandoned =
                !manifest && mine.is_some_and(|at| now_ms.saturating_sub(at) >= abandoned_after_ms);
            if abandoned && !deleted {
                self.remove_objects(&id)?;
                self.ledger.objects.remove(&id);
                continue;
            }
            let held = if deleted {
                Held::PendingCleanup
            } else if manifest {
                Held::Committed
            } else {
                Held::Reserved
            };
            // An unfinished upload keeps at least what it reserved.
            let bytes = match (stored, held) {
                (Some(s), Held::Reserved) => s.0.max(entry.map_or(0, |e| e.bytes)),
                (Some(s), _) => s.0,
                (None, Held::Reserved) if mine.is_some() => entry.map_or(0, |e| e.bytes),
                (None, _) => {
                    self.ledger.objects.remove(&id);
                    continue;
                }
            };
            if held == Held::Committed {
                self.ledger.backlog.remove(&id);
            }
            self.ledger.objects.insert(
                id,
                Entry {
                    bytes,
                    held,
                    reserved_at_ms: mine.filter(|_| held == Held::Reserved),
                },
            );
        }
        self.save()
    }
}
