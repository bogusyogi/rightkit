//! Native transactional container over the existing sealed vault records.
//!
//! SQLite never receives unlocked keys or item bodies. Collection and root envelopes remain
//! in the sealed header, and opaque item ids address their sealed revision rows.
//! This layer does not add cryptographic guarantees or replace the portable vault format.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

use rightkit_db::rusqlite::{
    params, Connection, OptionalExtension, Transaction, TransactionBehavior,
};
use rightkit_db::{DbOptions, DurabilityProfile, JournalSelect};
use rightkit_fs::AtomicWriter;
use serde::Serialize;

use super::{
    validate, validate_item, StoredItem, StoredRevision, VaultFile, FORMAT, MAX_VAULT_BYTES,
};
use crate::{Error, Result};

const MAGIC: &[u8; 16] = b"SQLite format 3\0";
const APP_ID: i64 = 0x52504b52;
const SCHEMA: i64 = 2;
// Deliberately stricter than the aggregate portable cap: large single records or
// headers refuse explicitly rather than exceeding a native provider's read budget.
// They remain restorable by the portable path; do not activate this backend for a
// vault until its exact staged export has passed.
const MAX_HEADER_BYTES: usize = 32 * 1024 * 1024;
const MAX_REVISION_BYTES: usize = 16 * 1024 * 1024;

const TABLES: &str = "
CREATE TABLE vault_header (
  slot INTEGER PRIMARY KEY CHECK (slot = 1),
  store_id TEXT NOT NULL,
  generation INTEGER NOT NULL CHECK (generation > 0),
  header BLOB NOT NULL
) STRICT;
CREATE TABLE vault_items (
  id TEXT PRIMARY KEY NOT NULL,
  position INTEGER NOT NULL CHECK (position >= 0),
  collection TEXT NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX vault_items_order ON vault_items (position);
CREATE TABLE vault_revisions (
  item_id TEXT NOT NULL REFERENCES vault_items(id) ON DELETE CASCADE,
  id TEXT NOT NULL,
  position INTEGER NOT NULL CHECK (position >= 0),
  envelope BLOB NOT NULL,
  PRIMARY KEY (item_id, id)
) STRICT, WITHOUT ROWID;
CREATE INDEX vault_revisions_order ON vault_revisions (item_id, position);
";

#[derive(Serialize)]
struct SealedHeader<'a> {
    format: &'a str,
    suite: u16,
    account: &'a str,
    kdf: super::KdfParams,
    salt: &'a str,
    root_key: &'a super::Envelope,
    collections: &'a [super::StoredCollection],
    items: &'a [StoredItem],
    manifest: &'a std::collections::BTreeMap<String, String>,
    integrity: &'a Option<super::Envelope>,
    #[serde(flatten)]
    extra: &'a std::collections::BTreeMap<String, serde_json::Value>,
}

impl<'a> From<&'a VaultFile> for SealedHeader<'a> {
    fn from(file: &'a VaultFile) -> Self {
        SealedHeader {
            format: &file.format,
            suite: file.suite,
            account: &file.account,
            kdf: file.kdf,
            salt: &file.salt,
            root_key: &file.root_key,
            collections: &file.collections,
            items: &[],
            manifest: &file.manifest,
            integrity: &file.integrity,
            extra: &file.extra,
        }
    }
}

fn disk_error<T>(_: T) -> Error {
    Error::Io("record store SQLite operation failed".into())
}

// SQLite extended result codes (sqlite3.h) for read-only hot-journal refusal.
const SQLITE_READONLY_RECOVERY: i32 = 264;
const SQLITE_READONLY_ROLLBACK: i32 = 776;

pub(super) fn rollback_journal_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push("-journal");
    PathBuf::from(os)
}

fn is_readonly_recovery_sqlite(err: &rightkit_db::rusqlite::Error) -> bool {
    matches!(
        err,
        rightkit_db::rusqlite::Error::SqliteFailure(ffi_err, _)
            if ffi_err.extended_code == SQLITE_READONLY_RECOVERY
                || ffi_err.extended_code == SQLITE_READONLY_ROLLBACK
    )
}

fn has_rollback_journal(path: &Path) -> bool {
    std::fs::symlink_metadata(rollback_journal_path(path)).is_ok()
}

pub(super) fn readonly_db_error(path: &Path, err: rightkit_db::DbError) -> Error {
    if matches!(&err, rightkit_db::DbError::Sqlite(inner) if is_readonly_recovery_sqlite(inner))
        || has_rollback_journal(path)
    {
        return Error::Io(crate::RECOVERY_REQUIRED_REASON.into());
    }
    disk_error(err)
}

pub(super) fn readonly_sql_error(path: &Path, err: rightkit_db::rusqlite::Error) -> Error {
    if is_readonly_recovery_sqlite(&err) || has_rollback_journal(path) {
        return Error::Io(crate::RECOVERY_REQUIRED_REASON.into());
    }
    disk_error(err)
}

fn connect(path: &Path, stage: bool) -> Result<Connection> {
    let mut opts = DbOptions::new(path);
    opts.journal = JournalSelect::Delete;
    opts.durability = DurabilityProfile::Full;
    opts.optimize_on_open = false;
    opts.foreign_keys = true;
    let connection = if stage {
        opts.open_writer()
    } else {
        opts.open_existing_writer()
    }
    .map_err(disk_error)?;
    if rightkit_db::journal_mode(&connection).map_err(disk_error)? != "delete" {
        return Err(Error::Format("record store rollback journal required"));
    }
    connection
        .pragma_update(None, "synchronous", "FULL")
        .map_err(disk_error)?;
    Ok(connection)
}

/// Select the database path before consuming it. A file that is not SQLite goes through
/// the existing portable snapshot parser. A file that is SQLite never falls back to it.
pub(super) fn is_record_store(path: &Path) -> Result<bool> {
    let mut f = File::open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::NotFound
        } else {
            disk_error(e)
        }
    })?;
    let mut made = [0u8; 16];
    match f.read_exact(&mut made) {
        Ok(()) => Ok(&made == MAGIC),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(disk_error(e)),
    }
}

fn map_sql_error(readonly_path: Option<&Path>, err: rightkit_db::rusqlite::Error) -> Error {
    match readonly_path {
        Some(path) => readonly_sql_error(path, err),
        None => disk_error(err),
    }
}

fn verify_schema(conn: &Connection, readonly_path: Option<&Path>) -> Result<()> {
    let app: i64 = conn
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .map_err(|err| map_sql_error(readonly_path, err))?;
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|err| map_sql_error(readonly_path, err))?;
    if app != APP_ID || version != SCHEMA {
        return Err(Error::Format("record store schema"));
    }
    Ok(())
}

fn encode_header(file: &VaultFile) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(&SealedHeader::from(file))
        .map_err(|_| Error::Format("record store header"))?;
    if bytes.len() > MAX_HEADER_BYTES {
        return Err(Error::Format("record store header too large"));
    }
    Ok(bytes)
}

pub(super) struct Stamp {
    id: String,
    generation: AtomicI64,
    invalidated: AtomicBool,
    size: AtomicUsize,
}

fn header(conn: &Connection, readonly_path: Option<&Path>) -> Result<(VaultFile, Stamp)> {
    verify_schema(conn, readonly_path)?;
    let (id, generation, bytes): (String, i64, Option<Vec<u8>>) = conn
        .query_row(
            "SELECT store_id, generation, CASE WHEN length(header) <= ?1 THEN header END
             FROM vault_header WHERE slot = 1",
            [MAX_HEADER_BYTES as i64],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|err| map_sql_error(readonly_path, err))?;
    let bytes = bytes.ok_or(Error::Format("record store header too large"))?;
    let file: super::RawVaultFile =
        serde_json::from_slice(&bytes).map_err(|_| Error::Format("record store header"))?;
    if file.format != FORMAT || !file.items.is_empty() || generation < 1 || id.is_empty() {
        return Err(Error::Format("record store header"));
    }
    let file = super::check_file(file)?;
    file.kdf.validate()?;
    Ok((
        file,
        Stamp {
            id,
            generation: AtomicI64::new(generation),
            invalidated: AtomicBool::new(false),
            size: AtomicUsize::new(0),
        },
    ))
}

fn read_item(
    conn: &Connection,
    id: String,
    collection: String,
    size: &mut usize,
) -> Result<StoredItem> {
    let mut revisions = Vec::new();
    let mut statement = conn
        .prepare(
            "SELECT id, position, CASE WHEN length(envelope) <= ?2 THEN envelope END
         FROM vault_revisions WHERE item_id = ?1 ORDER BY position",
        )
        .map_err(disk_error)?;
    let mut rows = statement
        .query(params![&id, MAX_REVISION_BYTES as i64])
        .map_err(disk_error)?;
    *size = size
        .saturating_add(
            serde_json::to_vec(&StoredItem {
                id: id.clone(),
                collection: collection.clone(),
                revisions: Vec::new(),
            })
            .map_err(disk_error)?
            .len(),
        )
        .saturating_add(1);
    while let Some(row) = rows.next().map_err(disk_error)? {
        let revision_id: String = row.get(0).map_err(disk_error)?;
        let position: i64 = row.get(1).map_err(disk_error)?;
        let bytes: Option<Vec<u8>> = row.get(2).map_err(disk_error)?;
        let bytes = bytes.ok_or(Error::Format("record store revision too large"))?;
        *size = size.saturating_add(bytes.len()).saturating_add(1);
        if *size > MAX_VAULT_BYTES
            || position != revisions.len() as i64
            || revisions.len() >= 4 * super::MAX_REVISIONS_PER_ITEM
        {
            return Err(Error::Format("record store revision order or size"));
        }
        let revision: StoredRevision =
            serde_json::from_slice(&bytes).map_err(|_| Error::Format("record store revision"))?;
        if revision_id != revision.id {
            return Err(Error::Format("record store revision id"));
        }
        revisions.push(revision);
    }
    let item = StoredItem {
        id,
        collection,
        revisions,
    };
    validate_item(&item)?;
    Ok(item)
}

pub(super) fn read(path: &Path, id: Option<&str>) -> Result<(VaultFile, Stamp)> {
    let conn = DbOptions::new(path)
        .open_read_only()
        .map_err(|err| readonly_db_error(path, err))?;
    read_connected(conn, id, Some(path))
}

#[cfg(feature = "root-key")]
pub(super) fn identity(stamp: &Stamp) -> Result<(&str, i64)> {
    if stamp.invalidated.load(Ordering::Acquire) {
        return Err(Error::Format("chooser snapshot no longer current"));
    }
    Ok((&stamp.id, stamp.generation.load(Ordering::Acquire)))
}

/// One consistent snapshot and one indexed point lookup per supplied id. Never enumerate rows.
#[cfg(feature = "root-key")]
pub(super) fn read_candidates(
    path: &Path,
    ids: &[&str],
    expected: Option<(&str, i64)>,
) -> Result<VaultFile> {
    const MAX_SEALED_BYTES: usize = 2 * 1024 * 1024;
    let mut conn = DbOptions::new(path)
        .open_read_only()
        .map_err(|err| readonly_db_error(path, err))?;
    if rightkit_db::journal_mode(&conn).map_err(|err| readonly_db_error(path, err))? != "delete" {
        return Err(Error::Format("record store rollback journal required"));
    }
    let snapshot = conn
        .transaction()
        .map_err(|err| readonly_sql_error(path, err))?;
    let (mut file, stamp) = header(&snapshot, Some(path))?;
    if expected.is_some_and(|value| value != (&*stamp.id, stamp.generation.load(Ordering::Acquire)))
    {
        return Err(Error::Format("chooser index stale generation"));
    }
    let mut size = 0;
    {
        let mut find = snapshot
            .prepare(
                "SELECT collection, (SELECT coalesce(sum(length(envelope) + 1), 0)
                                 FROM vault_revisions WHERE item_id = vault_items.id)
             FROM vault_items WHERE id = ?1",
            )
            .map_err(disk_error)?;
        for &id in ids {
            let entry: Option<(String, i64)> = find
                .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
                .map_err(disk_error)?;
            if let Some((collection, sealed_size)) = entry {
                let sealed_size = usize::try_from(sealed_size)
                    .map_err(|_| Error::Format("record chooser read budget"))?;
                if sealed_size > MAX_SEALED_BYTES.saturating_sub(size) {
                    return Err(Error::Format("record chooser read budget"));
                }
                let item = read_item(&snapshot, id.into(), collection, &mut size)?;
                if size > MAX_SEALED_BYTES {
                    return Err(Error::Format("record chooser read budget"));
                }
                file.items.push(item);
            } else if file.manifest.contains_key(id) {
                // The sealed manifest names it: its row was removed.
                return Err(Error::Authentication);
            }
        }
    }
    validate(&file)?;
    snapshot.commit().map_err(disk_error)?;
    Ok(file)
}

/// The owner engine can let SQLite recover a hot rollback journal before loading its
/// authorized local store. Native provider and desktop read-only callers never use this path.
pub(super) fn read_owner(path: &Path) -> Result<(VaultFile, Stamp)> {
    let conn = connect(path, false)?;
    read_connected(conn, None, None)
}

fn read_connected(
    mut conn: Connection,
    id: Option<&str>,
    readonly_path: Option<&Path>,
) -> Result<(VaultFile, Stamp)> {
    let mode = rightkit_db::journal_mode(&conn).map_err(|err| match readonly_path {
        Some(path) => readonly_db_error(path, err),
        None => disk_error(err),
    })?;
    if mode != "delete" {
        return Err(Error::Format("record store rollback journal required"));
    }
    let snapshot = conn
        .transaction()
        .map_err(|err| map_sql_error(readonly_path, err))?;
    let (mut file, stamp) = header(&snapshot, readonly_path)?;
    let mut size = encode_header(&file)?.len();
    if let Some(id) = id {
        let collection: Option<String> = snapshot
            .query_row(
                "SELECT collection FROM vault_items WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(disk_error)?;
        file.items.push(read_item(
            &snapshot,
            id.into(),
            collection.ok_or(Error::Unknown("item"))?,
            &mut size,
        )?);
    } else {
        let mut statement = snapshot
            .prepare("SELECT id, position, collection FROM vault_items ORDER BY position")
            .map_err(disk_error)?;
        let mut rows = statement.query([]).map_err(disk_error)?;
        while let Some(row) = rows.next().map_err(disk_error)? {
            let id: String = row.get(0).map_err(disk_error)?;
            let position: i64 = row.get(1).map_err(disk_error)?;
            let collection: String = row.get(2).map_err(disk_error)?;
            if position != file.items.len() as i64 {
                return Err(Error::Format("record store item order"));
            }
            file.items
                .push(read_item(&snapshot, id, collection, &mut size)?);
        }
    }
    validate(&file)?;
    snapshot.commit().map_err(disk_error)?;
    // Only complete owner loads are eligible for targeted writes.
    if id.is_none() {
        stamp.size.store(size, Ordering::Relaxed);
    }
    Ok((file, stamp))
}

fn update_items(tx: &Transaction<'_>, file: &VaultFile, header_len: usize) -> Result<usize> {
    let mut size = header_len;
    let mut old_ids = {
        let mut statement = tx
            .prepare("SELECT id FROM vault_items")
            .map_err(disk_error)?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(disk_error)?;
        rows.collect::<std::result::Result<BTreeSet<_>, _>>()
            .map_err(disk_error)?
    };
    for (position, item) in file.items.iter().enumerate() {
        update_item(tx, position, item, &mut size)?;
        old_ids.remove(&item.id);
    }
    for id in old_ids {
        tx.execute("DELETE FROM vault_items WHERE id = ?1", [id])
            .map_err(disk_error)?;
    }
    Ok(size)
}

fn update_item(
    tx: &Transaction<'_>,
    position: usize,
    item: &StoredItem,
    size: &mut usize,
) -> Result<()> {
    let metadata = StoredItem {
        id: item.id.clone(),
        collection: item.collection.clone(),
        revisions: Vec::new(),
    };
    *size = size
        .saturating_add(serde_json::to_vec(&metadata).map_err(disk_error)?.len())
        .saturating_add(1);
    tx.execute(
        "INSERT INTO vault_items (id, position, collection) VALUES (?1, ?2, ?3)
         ON CONFLICT (id) DO UPDATE SET position = excluded.position, collection = excluded.collection
         WHERE position != excluded.position OR collection != excluded.collection",
        params![&item.id, position as i64, &item.collection],
    ).map_err(disk_error)?;
    let mut old_revisions = {
        let mut statement = tx
            .prepare("SELECT id FROM vault_revisions WHERE item_id = ?1")
            .map_err(disk_error)?;
        let rows = statement
            .query_map([&item.id], |row| row.get::<_, String>(0))
            .map_err(disk_error)?;
        rows.collect::<std::result::Result<BTreeSet<_>, _>>()
            .map_err(disk_error)?
    };
    for (position, revision) in item.revisions.iter().enumerate() {
        let bytes =
            serde_json::to_vec(revision).map_err(|_| Error::Format("record store revision"))?;
        *size = size.saturating_add(bytes.len()).saturating_add(1);
        if bytes.len() > MAX_REVISION_BYTES || *size > MAX_VAULT_BYTES {
            return Err(Error::Format("record store revision or vault too large"));
        }
        tx.prepare(
            "INSERT INTO vault_revisions (item_id, id, position, envelope) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (item_id, id) DO UPDATE SET position = excluded.position, envelope = excluded.envelope
             WHERE position != excluded.position OR envelope != excluded.envelope",
        ).map_err(disk_error)?.execute(params![&item.id, &revision.id, position as i64, bytes]).map_err(disk_error)?;
        old_revisions.remove(&revision.id);
    }
    for id in old_revisions {
        tx.prepare("DELETE FROM vault_revisions WHERE item_id = ?1 AND id = ?2")
            .map_err(disk_error)?
            .execute(params![&item.id, id])
            .map_err(disk_error)?;
    }
    Ok(())
}

struct StageDirectory(PathBuf);

impl StageDirectory {
    fn create(parent: &Path) -> Result<Self> {
        // The parent is already owner-only. An exclusive directory also prevents reusing an
        // interrupted staging directory or letting SQLite share the final publish handle.
        let path = parent.join(super::random_id(".record-stage-")?);
        std::fs::create_dir(&path).map_err(disk_error)?;
        let stage = Self(path);
        rightkit_fs::ensure_private_dir(&stage.0).map_err(disk_error)?;
        Ok(stage)
    }
}

impl Drop for StageDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Build privately, commit the SQL transaction, reopen and compare every sealed record,
/// then publish the verified database exclusively at the requested path. The source is never replaced.
pub(super) fn initialize(path: &Path, file: &VaultFile) -> Result<Stamp> {
    validate(file)?;
    if path.symlink_metadata().is_ok() {
        return Err(Error::AlreadyExists);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    rightkit_fs::ensure_private_dir(parent).map_err(disk_error)?;
    let work = StageDirectory::create(parent)?;
    let stage = work.0.join("records.sqlite");
    let id = super::random_id("store_")?;
    {
        let mut conn = connect(&stage, true)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(disk_error)?;
        tx.execute_batch(TABLES).map_err(disk_error)?;
        tx.pragma_update(None, "application_id", APP_ID)
            .map_err(disk_error)?;
        tx.pragma_update(None, "user_version", SCHEMA)
            .map_err(disk_error)?;
        let bytes = encode_header(file)?;
        tx.execute(
            "INSERT INTO vault_header VALUES (1, ?1, 1, ?2)",
            params![id, &bytes],
        )
        .map_err(disk_error)?;
        update_items(&tx, file, bytes.len())?;
        tx.commit().map_err(disk_error)?;
    }
    let (copied, stamp) = read(&stage, None)?;
    if stamp.id != id
        || stamp.generation.load(Ordering::Relaxed) != 1
        || encode_header(&copied)? != encode_header(file)?
        || copied.items.len() != file.items.len()
        || copied
            .items
            .iter()
            .zip(&file.items)
            .any(|(actual, expected)| {
                match (serde_json::to_vec(actual), serde_json::to_vec(expected)) {
                    (Ok(actual), Ok(expected)) => actual != expected,
                    _ => true,
                }
            })
    {
        return Err(Error::Format("record store staging verification failed"));
    }
    let digest = rightkit_fs::digest::sha256_file_with_len(&stage).map_err(disk_error)?;
    let mut staged = File::open(&stage).map_err(disk_error)?;
    let mut writer = AtomicWriter::create_new_private(path).map_err(disk_error)?;
    std::io::copy(&mut staged, &mut writer.writer()).map_err(disk_error)?;
    writer
        .commit_checked(|published| {
            if rightkit_fs::digest::sha256_file_with_len(published)? == digest {
                Ok(())
            } else {
                Err(std::io::Error::other("record store copy did not verify"))
            }
        })
        .map_err(|err| {
            if err.target_replaced() {
                Error::Io(
                    "record store publication needs recovery verification before retry".into(),
                )
            } else {
                disk_error(err)
            }
        })?;
    Ok(stamp)
}

/// Compare the caller's generation after obtaining the SQLite write lock.
/// A stale writer must reopen and reconcile; it cannot overwrite another writer's changes.
impl Stamp {
    pub(super) fn is_invalidated(&self) -> bool {
        self.invalidated.load(Ordering::Acquire)
    }

    pub(super) fn ensure_current(&self) -> Result<()> {
        if self.is_invalidated() {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

pub(super) fn persist(path: &Path, file: &VaultFile, stamp: &Stamp) -> Result<()> {
    stamp.ensure_current()?;
    let written = persist_current(path, file, stamp);
    if written.is_err() {
        // Some older mutators may have changed their in-memory copy before persist. After
        // an uncertain or stale write refuse this handle, so no subsequent read/export uses it.
        stamp.invalidated.store(true, Ordering::Release);
    }
    written
}

fn persist_current(path: &Path, file: &VaultFile, stamp: &Stamp) -> Result<()> {
    validate(file)?;
    let previous = stamp.generation.load(Ordering::Relaxed);
    let generation = previous.checked_add(1).ok_or(Error::Conflict)?;
    let mut conn = connect(path, false)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(disk_error)?;
    verify_schema(&tx, None)?;
    let bytes = encode_header(file)?;
    let rows = tx.execute(
        "UPDATE vault_header SET generation = ?1, header = ?2 WHERE slot = 1 AND generation = ?3 AND store_id = ?4",
        params![generation, &bytes, previous, &stamp.id],
    ).map_err(disk_error)?;
    if rows != 1 {
        return Err(Error::Conflict);
    }
    let size = update_items(&tx, file, bytes.len())?;
    tx.commit().map_err(disk_error)?;
    stamp.size.store(size, Ordering::Relaxed);
    stamp.generation.store(generation, Ordering::Relaxed);
    Ok(())
}

/// Commit the only changed item; caller's sealed header and unrelated items stay untouched.
/// Returns `(previous_generation, new_generation)` on success.
pub(super) fn persist_item(
    path: &Path,
    file: &VaultFile,
    position: usize,
    item: &StoredItem,
    stamp: &Stamp,
) -> Result<(i64, i64)> {
    stamp.ensure_current()?;
    let written = persist_item_current(path, file, position, item, stamp);
    if written.is_err() {
        stamp.invalidated.store(true, Ordering::Release);
    }
    written
}

fn persist_item_current(
    path: &Path,
    file: &VaultFile,
    position: usize,
    item: &StoredItem,
    stamp: &Stamp,
) -> Result<(i64, i64)> {
    validate_item(item)?;
    let previous = stamp.generation.load(Ordering::Relaxed);
    let generation = previous.checked_add(1).ok_or(Error::Conflict)?;
    let mut size = stamp.size.load(Ordering::Relaxed);
    if size == 0 {
        return Err(Error::Conflict);
    }
    let mut conn = connect(path, false)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(disk_error)?;
    verify_schema(&tx, None)?;
    // The header carries the manifest and the integrity value, which cover this item.
    let bytes = encode_header(file)?;
    let old_header: i64 = tx
        .query_row(
            "SELECT length(header) FROM vault_header WHERE slot = 1",
            [],
            |row| row.get(0),
        )
        .map_err(disk_error)?;
    size = size
        .checked_sub(usize::try_from(old_header).map_err(|_| Error::Conflict)?)
        .ok_or(Error::Conflict)?
        .saturating_add(bytes.len());
    let rows = tx.execute(
        "UPDATE vault_header SET generation = ?1, header = ?4 WHERE slot = 1 AND generation = ?2 AND store_id = ?3",
        params![generation, previous, &stamp.id, &bytes],
    ).map_err(disk_error)?;
    if rows != 1 {
        return Err(Error::Conflict);
    }
    let existing: Option<(i64, String)> = tx
        .query_row(
            "SELECT position, collection FROM vault_items WHERE id = ?1",
            [&item.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(disk_error)?;
    if let Some((old_position, collection)) = existing {
        if old_position != position as i64 {
            return Err(Error::Conflict);
        }
        let mut previous_size = 0;
        read_item(&tx, item.id.clone(), collection, &mut previous_size)?;
        size = size.checked_sub(previous_size).ok_or(Error::Conflict)?;
    }
    update_item(&tx, position, item, &mut size)?;
    tx.commit().map_err(disk_error)?;
    stamp.size.store(size, Ordering::Relaxed);
    stamp.generation.store(generation, Ordering::Relaxed);
    Ok((previous, generation))
}

#[cfg(test)]
#[path = "../../tests/private/record_store.rs"]
mod tests;
