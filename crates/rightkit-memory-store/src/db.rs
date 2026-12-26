//! MBR-501: durable recording of normalized cross-agent observable events.
//!
//! Every client emits the same [`rightkit_context_protocol::ObservableEventV1`]
//! envelope; this module is the single writer that persists one row per
//! event into the `observable_events` table inside the existing
//! membrane-events SQLite database. The table is created on first use so
//! a clean install does not need an explicit migration; no existing table
//! schema is changed.
//!
//! The connection target mirrors the existing `RIGHTKIT_CONTEXT_EVENT_DB` env-var
//! convention (`memdb::resolve_event_db_path`). When that var is unset the
//! function defaults to `<memory_db_basename>.membrane-events.sqlite3` next
//! to the memory DB, matching what `MemDb::open` derives at runtime. The
//! function is intentionally fire-and-log: a missing DB is not fatal, so a
//! client that emits an event before its durable store is initialized
//! cannot deadlock the runtime.

use rightkit_context_protocol::ObservableEventV1;
use rightkit_db::rusqlite::{self, params, Connection, ErrorCode};
use rightkit_db::{DbOptions, DurabilityProfile};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
#[cfg(unix)]
use std::{collections::BTreeMap, sync::Mutex};

pub const MAIN_KEY_LABEL: &str = "memory-main";

pub trait StoreKeyProvider: Send + Sync {
    fn key_for(&self, label: &str) -> Option<[u8; 32]>;
}

static KEY_PROVIDER: OnceLock<Box<dyn StoreKeyProvider>> = OnceLock::new();

pub fn install_key_provider(provider: Box<dyn StoreKeyProvider>) -> bool {
    KEY_PROVIDER.set(provider).is_ok()
}

fn provided_key(label: &str) -> Option<[u8; 32]> {
    KEY_PROVIDER
        .get()
        .and_then(|provider| provider.key_for(label))
}

fn with_optional_key(options: DbOptions, key: Option<[u8; 32]>) -> DbOptions {
    let path = options.path.clone();
    match key {
        Some(key) if store_is_sealed(&path) || !path.exists() => options.with_raw_key(key),
        _ => options,
    }
}

fn discard<T, E>(_result: Result<T, E>) {}

pub fn key_provider_installed() -> bool {
    KEY_PROVIDER.get().is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealReport {
    pub tables: usize,
    pub rows: u64,
}

fn sealing_path(store: &Path) -> PathBuf {
    let mut name = store.file_name().unwrap_or_default().to_os_string();
    name.push(".sealing");
    store.with_file_name(name)
}

fn plaintext_backup_path(store: &Path) -> PathBuf {
    let mut name = store.file_name().unwrap_or_default().to_os_string();
    name.push(".plaintext-backup");
    store.with_file_name(name)
}

/// The unfinished plaintext backups of killed seals, with their sidecars: a backup is written under
/// a temporary name and gets its own when it is complete.
fn staged_backups(store: &Path) -> std::io::Result<Vec<PathBuf>> {
    let backup = plaintext_backup_path(store);
    let name = backup.file_name().unwrap_or_default().to_string_lossy();
    let prefix = format!(".{name}{}", rightkit_fs::atomic::TEMP_MARKER);
    let folder = match store.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    let entries = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut staged = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            staged.push(entry.path());
        }
    }
    Ok(staged)
}

/// The backups the schema upgrades left beside the store (`<store>.pre-*.bak`) that are still
/// readable without the key.
fn plaintext_upgrade_backups(store: &Path) -> std::io::Result<Vec<PathBuf>> {
    let name = store.file_name().unwrap_or_default().to_string_lossy();
    let prefix = format!("{name}.pre-");
    let folder = match store.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    let entries = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut backups = Vec::new();
    for entry in entries {
        let entry = entry?;
        let file = entry.file_name();
        let file = file.to_string_lossy();
        if file.starts_with(&prefix) && file.ends_with(".bak") && !store_is_sealed(&entry.path()) {
            backups.push(entry.path());
        }
    }
    Ok(backups)
}

/// Encrypt one upgrade backup where it is. It is replaced only by a copy that reads the same.
fn seal_upgrade_backup(backup: &Path, key: &[u8; 32]) -> Result<(), String> {
    let fail = |error: &dyn std::fmt::Display| format!("encrypt {}: {error}", backup.display());
    let sealing = sealing_path(backup);
    if sealing.exists() {
        std::fs::remove_file(&sealing).map_err(|error| fail(&error))?;
    }
    export_encrypted_copy(backup, &sealing, key).map_err(|error| fail(&error))?;
    {
        let plain = DbOptions::new(backup)
            .open_read_only()
            .map_err(|error| fail(&error))?;
        let copy = DbOptions::new(&sealing)
            .with_raw_key(*key)
            .open_read_only()
            .map_err(|error| fail(&error))?;
        let before = table_digest(&plain).map_err(|error| fail(&error))?;
        let after = table_digest(&copy).map_err(|error| fail(&error))?;
        if before != after {
            return Err(fail(&"the encrypted copy does not match"));
        }
    }
    rightkit_fs::publish_file(&sealing, backup).map_err(|error| fail(&error))?;
    Ok(())
}

fn table_digest(conn: &Connection) -> rusqlite::Result<(usize, u64, String)> {
    let mut names: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    names.retain(|name| !name.contains('"'));
    let mut rows = 0u64;
    let mut text = String::new();
    for name in &names {
        let count: i64 =
            conn.query_row(&format!("SELECT count(*) FROM \"{name}\""), [], |row| {
                row.get(0)
            })?;
        rows += u64::try_from(count).unwrap_or(0);
        text.push_str(&format!("{name}={count};"));
    }
    if names.iter().any(|name| name == "memories") {
        let mut statement = conn.prepare("SELECT id, content FROM memories ORDER BY id")?;
        let pairs = statement.query_map([], |row| {
            Ok(format!(
                "{}\u{1f}{}",
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?
            ))
        })?;
        for pair in pairs {
            text.push_str(&pair?);
            text.push('\u{1e}');
        }
    }
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    text.push_str(&format!("user_version={version};"));
    Ok((
        names.len(),
        rows,
        rightkit_fs::digest::sha256_bytes(text.as_bytes()),
    ))
}

/// Whether a seal was started and not finished, by a process that was killed or is still at it.
pub fn seal_unfinished(store: &Path) -> bool {
    sealing_path(store).exists()
        || plaintext_backup_path(store).exists()
        || staged_backups(store).map_or(true, |staged| !staged.is_empty())
        || (store_is_sealed(store)
            && plaintext_upgrade_backups(store).map_or(true, |backups| !backups.is_empty()))
}

/// Settle what an interrupted seal left. The key is needed only when the store is sealed. The caller
/// is the only process that may write the store: another one's seal would lose its files.
pub fn settle_interrupted_seal(store: &Path, key: Option<&[u8; 32]>) -> Result<(), String> {
    let sealing = sealing_path(store);
    if sealing.exists() {
        std::fs::remove_file(&sealing)
            .map_err(|error| format!("remove {}: {error}", sealing.display()))?;
    }
    let backup = plaintext_backup_path(store);
    if backup.exists() {
        if store_is_sealed(store) {
            let key = key.ok_or("the store is sealed and its key is not known")?;
            let opened = DbOptions::new(store)
                .with_raw_key(*key)
                .open_read_only()
                .map_err(|error| format!("open the sealed store: {error}"))?;
            table_digest(&opened).map_err(|error| format!("read the sealed store: {error}"))?;
            std::fs::remove_file(&backup)
                .map_err(|error| format!("remove {}: {error}", backup.display()))?;
        } else if !store.exists() {
            rightkit_fs::publish_file(&backup, store)
                .map_err(|error| format!("restore {}: {error}", backup.display()))?;
        } else {
            std::fs::remove_file(&backup)
                .map_err(|error| format!("remove {}: {error}", backup.display()))?;
        }
    }
    // These were never complete, and the store was still there when they were written.
    let staged = staged_backups(store)
        .map_err(|error| format!("look for backups beside {}: {error}", store.display()))?;
    for path in staged {
        std::fs::remove_file(&path)
            .map_err(|error| format!("remove {}: {error}", path.display()))?;
    }
    if store_is_sealed(store) {
        let backups = plaintext_upgrade_backups(store)
            .map_err(|error| format!("look for backups beside {}: {error}", store.display()))?;
        for backup in backups {
            let key = key.ok_or("the store is sealed and its key is not known")?;
            seal_upgrade_backup(&backup, key)?;
        }
    }
    Ok(())
}

const IN_USE: &str = "the store is in use by another program";

/// Open `store` as its only user and stay it: every other connection is refused until this one is
/// closed, and all data is in the one file. SQLite leaves WAL mode only when nobody else has the
/// store open, and in exclusive mode it keeps the lock it takes with the first write.
fn open_alone(store: &Path) -> Result<Connection, String> {
    let options = DbOptions::new(store);
    let alone = options.open_writer().and_then(|conn| {
        conn.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()))?;
        conn.execute_batch("PRAGMA main.locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")?;
        let mode = rightkit_db::journal_mode(&conn)?;
        Ok((conn, mode))
    });
    match alone {
        Ok((conn, mode)) if mode.eq_ignore_ascii_case("delete") => Ok(conn),
        Ok(_) => Err(IN_USE.to_owned()),
        Err(error) => {
            let error = sqlite_error(error);
            match error.sqlite_error_code() {
                Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Err(IN_USE.to_owned()),
                _ => Err(format!("take the store: {error}")),
            }
        }
    }
}

/// Replace a plaintext store by its encrypted copy. A program that keeps the store open would go on
/// writing the replaced file, so the caller holds the lock of the store's owner; a store that is
/// open all the same is refused and stays as it is.
pub fn seal_plaintext_store(store: &Path, key: &[u8; 32]) -> Result<SealReport, String> {
    settle_interrupted_seal(store, Some(key))?;
    if !store.exists() || store_is_sealed(store) {
        return Ok(SealReport { tables: 0, rows: 0 });
    }
    let plain = open_alone(store).map_err(|error| format!("{error}; nothing was changed"))?;
    let sealing = sealing_path(store);
    let (tables, rows, _) = match write_checked_copy(&plain, store, &sealing, key) {
        Ok(digest) => digest,
        Err(error) => {
            discard(std::fs::remove_file(&sealing));
            discard(std::fs::remove_file(plaintext_backup_path(store)));
            return Err(format!("{error}; nothing was changed"));
        }
    };
    // Windows cannot replace an open file, and refuses when another program has just opened it.
    // Elsewhere a program that opened the old file and waits for its lock would go on with it and,
    // finding the log of the new store by its name, damage that one. The lock is kept until every
    // such wait has run out.
    #[cfg(windows)]
    {
        // Written out first, so that only the rename is left when the store is let go.
        std::fs::File::options()
            .write(true)
            .open(&sealing)
            .and_then(|file| file.sync_all())
            .map_err(|error| format!("write out {}: {error}", sealing.display()))?;
        drop(plain);
    }
    let swapped = rightkit_fs::publish_file(&sealing, store);
    #[cfg(not(windows))]
    {
        std::thread::sleep(DbOptions::new(store).busy_timeout + Duration::from_secs(5));
        drop(plain);
    }
    // Looked at only now: a swap that reports an error may have replaced the file all the same.
    swapped.map_err(|error| format!("swap in the encrypted store: {error}"))?;
    settle_interrupted_seal(store, Some(key))?;
    Ok(SealReport { tables, rows })
}

/// Back `store` up and write its encrypted copy to `sealing`, all through `plain`: opening and
/// closing the file any other way would drop the lock this process has on it.
fn write_checked_copy(
    plain: &Connection,
    store: &Path,
    sealing: &Path,
    key: &[u8; 32],
) -> Result<(usize, u64, String), String> {
    let before =
        table_digest(plain).map_err(|error| format!("read the plaintext store: {error}"))?;
    let backup = plaintext_backup_path(store);
    let options = DbOptions {
        // The time the whole backup may take.
        busy_timeout: Duration::from_secs(600),
        ..DbOptions::new(store)
    };
    rightkit_db::online_backup_to(&options, plain, &backup, None)
        .map_err(|error| format!("back up {}: {error}", store.display()))?;
    export_encrypted_from(plain, sealing, key)
        .map_err(|error| format!("export the encrypted copy: {error}"))?;
    let copy = DbOptions::new(sealing)
        .with_raw_key(*key)
        .open_read_only()
        .map_err(|error| format!("open the encrypted copy: {error}"))?;
    let after = table_digest(&copy).map_err(|error| format!("read the encrypted copy: {error}"))?;
    if after != before {
        return Err("the encrypted copy does not match the plaintext store".to_owned());
    }
    Ok(before)
}

pub(crate) fn store_options(path: &Path) -> DbOptions {
    with_optional_key(
        DbOptions {
            durability: DurabilityProfile::Full,
            ..DbOptions::new(path)
        },
        provided_key(MAIN_KEY_LABEL),
    )
}

/// Open a durable store for read-write use through rightkit-db. Bootstrap (WAL with verified
/// fallback, busy wait, temp storage, owner-only permissions) is owned by rightkit-db. The
/// profile is `Full` because every store opened here holds non-reconstructable records.
pub(crate) fn open_store(path: &Path) -> rusqlite::Result<Connection> {
    store_options(path).open_writer().map_err(sqlite_error)
}

/// Open an existing store read-only through rightkit-db with the caller's busy wait. Never
/// creates the file. Callers that need query-only enforcement set it themselves.
pub fn open_store_read_only(path: &Path, busy_timeout: Duration) -> rusqlite::Result<Connection> {
    with_optional_key(
        DbOptions {
            busy_timeout,
            ..DbOptions::new(path)
        },
        provided_key(MAIN_KEY_LABEL),
    )
    .open_read_only()
    .map_err(sqlite_error)
}

/// Map a rightkit-db error onto the rusqlite error type used by these crates' public signatures.
pub(crate) fn sqlite_error(error: rightkit_db::DbError) -> rusqlite::Error {
    match error {
        rightkit_db::DbError::Sqlite(error) => error,
        other => rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
            Some(other.to_string()),
        ),
    }
}

/// Errors `record_observable_event` can surface to callers. SQLite I/O
/// errors are wrapped verbatim; the typed variants stay narrow on purpose
/// so the runtime can map them to retry decisions.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The on-disk database could not be opened, the schema could not be
    /// applied, or the row insert failed.
    #[error("observable_events insert: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The caller asked us to persist an envelope whose self-integrity
    /// check failed. This is the gate that prevents a tampered payload
    /// from sneaking into the durable ledger.
    #[error("observable_events integrity check failed: {0}")]
    Integrity(String),
}

/// Persist one observable event into the `observable_events` table. The
/// table is created on first write so no migration is required.
///
/// `now_unix_ms` is the durable-store wall clock (separate from the
/// envelope's `occurredAtUnixMs`, which is the producing client's clock).
/// `event` must verify its own digest; tampering is refused before any
/// row is written.
pub fn record_observable_event(
    event: &ObservableEventV1,
    now_unix_ms: u64,
) -> Result<(), StoreError> {
    let path = resolve_default_path();
    record_observable_event_at_path(event, now_unix_ms, &path)
}

/// Record an observable event in the caller-selected SQLite database.
pub fn record_observable_event_at_path(
    event: &ObservableEventV1,
    now_unix_ms: u64,
    path: &Path,
) -> Result<(), StoreError> {
    if let Err(message) = event.verify_self_integrity() {
        return Err(StoreError::Integrity(message));
    }

    let payload_json = serde_json::to_string(event)
        .map_err(|error| StoreError::Integrity(format!("serialize event: {error}")))?;

    let mut conn = open_store(path)?;
    ensure_observable_events_schema(&mut conn)?;

    let now_iso = crate::time::now_iso();
    conn.execute(
        "INSERT OR IGNORE INTO observable_events (
            event_id, schema_version, kind, client_id, installation_id,
            occurred_at_unix_ms, observed_at_unix_ms, observed_at_iso,
            scope_grant, mechanism, payload_json, digest
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            event.event_id,
            event.schema_version as i64,
            event.kind.as_str(),
            event.client_id,
            event.installation_id,
            event.occurred_at_unix_ms as i64,
            now_unix_ms as i64,
            now_iso,
            event.scope_grant,
            event.mechanism,
            payload_json,
            event.digest,
        ],
    )?;
    Ok(())
}

/// Create the `observable_events` table if it does not exist. The schema
/// mirrors the canonical envelope 1:1 so a round-trip read is a single
/// `SELECT`; the `payload_json` column keeps the original envelope verbatim
/// for forensic replay.
fn ensure_observable_events_schema(conn: &mut Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS observable_events (
            event_id            TEXT PRIMARY KEY,
            schema_version      INTEGER NOT NULL,
            kind                TEXT NOT NULL
                CHECK (kind IN (
                    'context_delivered',
                    'scope_grant_issued',
                    'mechanism_receipt',
                    'adapter_heartbeat',
                    'provider_error',
                    'client_conflation'
                )),
            client_id           TEXT NOT NULL,
            installation_id     TEXT NOT NULL,
            occurred_at_unix_ms INTEGER NOT NULL,
            observed_at_unix_ms INTEGER NOT NULL,
            observed_at_iso     TEXT NOT NULL,
            scope_grant         TEXT,
            mechanism           TEXT,
            payload_json        TEXT NOT NULL,
            digest              TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_observable_events_installation_ts
            ON observable_events(installation_id, occurred_at_unix_ms);
        CREATE INDEX IF NOT EXISTS idx_observable_events_client_kind_ts
            ON observable_events(client_id, kind, occurred_at_unix_ms);",
    )
}

/// Default SQLite path the function opens when `RIGHTKIT_CONTEXT_EVENT_DB` is
/// unset. Mirrors the convention `memdb::resolve_event_db_path` uses so
/// the runtime does not need to plumb a connection into this module.
fn resolve_default_path() -> PathBuf {
    if let Some(path) = crate::qa_env::event_db() {
        return PathBuf::from(path);
    }
    if let Some(path) = crate::qa_env::memory_db() {
        let memory_path = PathBuf::from(path);
        return event_db_path_for_memory(&memory_path);
    }
    // Final fallback: an in-memory database is unusable across processes,
    // but it keeps the function total when no env var is configured (the
    // caller can still observe the result through `StoreError::Sqlite`).
    PathBuf::from(":memory:")
}

/// Derive the companion event database filename for a memory database.
pub(crate) fn event_db_path_for_memory(memory_path: &Path) -> PathBuf {
    companion_db_path(memory_path, "cortex", ".membrane-events.sqlite3")
}

/// Derive a sibling filename using host-selected naming constants.
pub fn companion_db_path(memory_path: &Path, fallback_stem: &str, suffix: &str) -> PathBuf {
    let stem = memory_path
        .file_stem()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback_stem);
    memory_path.with_file_name(format!("{stem}{suffix}"))
}

pub fn sensitive_partition_path(
    main_store: &Path,
    partition: &crate::scope::SensitivePartitionV1,
) -> PathBuf {
    main_store.with_file_name(&partition.file_name)
}

pub fn open_sensitive_partition(
    main_store: &Path,
    partition: &crate::scope::SensitivePartitionV1,
    caller: &crate::scope::CallerScopeV1,
) -> rusqlite::Result<Connection> {
    if !partition.is_open_to(caller) {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_AUTH),
            Some("caller is not cleared for this partition".to_owned()),
        ));
    }
    let Some(key) = provided_key(&partition.key_label) else {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_AUTH),
            Some("no key is held for this partition".to_owned()),
        ));
    };
    DbOptions {
        durability: DurabilityProfile::Full,
        ..DbOptions::new(sensitive_partition_path(main_store, partition))
    }
    .with_raw_key(key)
    .open_writer()
    .map_err(sqlite_error)
}

fn key_literal(key: &[u8; 32]) -> String {
    format!("\"x'{}'\"", rightkit_fs::digest::hex(key))
}

pub fn export_encrypted_copy(
    plain_store: &Path,
    destination: &Path,
    key: &[u8; 32],
) -> rusqlite::Result<()> {
    if destination.exists() {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
            Some("destination already exists".to_owned()),
        ));
    }
    let conn = DbOptions::new(plain_store)
        .open_writer()
        .map_err(sqlite_error)?;
    export_encrypted_from(&conn, destination, key)
}

/// The file name `ATTACH` is given. It opens with the flags of the connection,
/// `SQLITE_OPEN_NOFOLLOW` among them, which also counts a link in a directory on the path (macOS
/// `/var` is one), so on Unix the directory is canonicalized, as rightkit-db does for the store it
/// opens. A link at the file name itself stays refused.
fn attach_target(path: &Path) -> String {
    #[cfg(unix)]
    if let (Some(folder), Some(name)) = (path.parent(), path.file_name()) {
        if let Ok(folder) = std::fs::canonicalize(folder) {
            return folder.join(name).to_string_lossy().into_owned();
        }
    }
    path.to_string_lossy().into_owned()
}

fn export_encrypted_from(
    conn: &Connection,
    destination: &Path,
    key: &[u8; 32],
) -> rusqlite::Result<()> {
    conn.execute(
        &format!("ATTACH DATABASE ?1 AS sealed KEY {}", key_literal(key)),
        [attach_target(destination)],
    )?;
    conn.query_row("SELECT sqlcipher_export('sealed')", [], |_| Ok(()))?;
    let version: i64 = conn.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
    conn.execute_batch(&format!("PRAGMA sealed.user_version = {version}"))?;
    conn.execute_batch("DETACH DATABASE sealed")
}

pub fn export_plaintext_copy(
    sealed_store: &Path,
    destination: &Path,
    key: &[u8; 32],
) -> rusqlite::Result<()> {
    if destination.exists() {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
            Some("destination already exists".to_owned()),
        ));
    }
    let conn = DbOptions::new(sealed_store)
        .with_raw_key(*key)
        .open_writer()
        .map_err(sqlite_error)?;
    conn.execute(
        "ATTACH DATABASE ?1 AS plain KEY ''",
        [attach_target(destination)],
    )?;
    conn.query_row("SELECT sqlcipher_export('plain')", [], |_| Ok(()))?;
    let version: i64 = conn.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
    conn.execute_batch(&format!("PRAGMA plain.user_version = {version}"))?;
    conn.execute_batch("DETACH DATABASE plain")
}

pub fn store_is_sealed(path: &Path) -> bool {
    read_header(path).is_ok_and(|head| head != *b"SQLite format 3\0")
}

/// The first bytes of `path`, read through one handle per file that stays open. Closing a handle on
/// a file drops every lock this process has on it, SQLite's too, and then another program that
/// closes the store removes the write-ahead log this process still writes. Only handles of files
/// that are gone are closed.
#[cfg(unix)]
fn read_header(path: &Path) -> std::io::Result<[u8; 16]> {
    use std::collections::btree_map::Entry;
    use std::os::unix::fs::{FileExt, MetadataExt};
    static OPEN: Mutex<BTreeMap<(u64, u64), std::fs::File>> = Mutex::new(BTreeMap::new());
    let mut open = OPEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    open.retain(|_, file| file.metadata().is_ok_and(|meta| meta.nlink() > 0));
    let meta = std::fs::metadata(path)?;
    let file = match open.entry((meta.dev(), meta.ino())) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => entry.insert(std::fs::File::open(path)?),
    };
    let mut head = [0; 16];
    file.read_exact_at(&mut head, 0)?;
    Ok(head)
}

#[cfg(not(unix))]
fn read_header(path: &Path) -> std::io::Result<[u8; 16]> {
    use std::io::Read;
    let mut head = [0; 16];
    std::fs::File::open(path)?.read_exact(&mut head)?;
    Ok(head)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_event_path_uses_memory_db_stem() {
        let derived = event_db_path_for_memory(Path::new("some/dir/memory.sqlite3"));
        assert_eq!(
            derived.file_name().and_then(|name| name.to_str()),
            Some("memory.membrane-events.sqlite3")
        );
        assert_eq!(
            derived.parent(),
            Path::new("some/dir/memory.sqlite3").parent()
        );
    }

    #[test]
    fn derive_event_path_falls_back_to_cortex_without_stem() {
        let derived = event_db_path_for_memory(Path::new(""));
        assert_eq!(derived, PathBuf::from("cortex.membrane-events.sqlite3"));
    }

    #[test]
    fn sqlite_error_passes_sqlite_errors_through_unchanged() {
        let mapped = sqlite_error(rightkit_db::DbError::Sqlite(
            rusqlite::Error::QueryReturnedNoRows,
        ));
        assert!(matches!(mapped, rusqlite::Error::QueryReturnedNoRows));
    }

    #[test]
    fn observable_events_schema_is_idempotent_and_enforces_kind_check() {
        let mut conn = rightkit_db::open_in_memory().unwrap();
        ensure_observable_events_schema(&mut conn).unwrap();
        ensure_observable_events_schema(&mut conn).unwrap();

        let insert = |kind: &str| {
            conn.execute(
                "INSERT INTO observable_events (event_id, schema_version, kind, client_id,
                    installation_id, occurred_at_unix_ms, observed_at_unix_ms, observed_at_iso,
                    payload_json, digest)
                 VALUES (?1, 1, ?2, 'c', 'i', 1, 2, '2026-01-01T00:00:00Z', '{}', 'd')",
                params![format!("evt-{kind}"), kind],
            )
        };
        assert_eq!(insert("adapter_heartbeat").unwrap(), 1);
        assert!(insert("not_a_kind").is_err());
    }

    /// The other program of the test below, in a process of its own. Does nothing in a normal run.
    #[cfg(unix)]
    #[test]
    fn a_program_that_opens_the_store_and_leaves() {
        if let Some(path) = std::env::var_os("MEMORY_STORE_TEST_VISIT") {
            open_store(Path::new(&path))
                .unwrap()
                .execute_batch("INSERT INTO memories VALUES ('visitor', 'text');")
                .unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn looking_whether_an_open_store_is_sealed_keeps_its_locks() {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-memory-store-db-test-{}-locks",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.sqlite3");
        let resident = open_store(&path).unwrap();
        resident
            .execute_batch("CREATE TABLE memories (id TEXT, content TEXT);")
            .unwrap();

        assert!(!store_is_sealed(&path));
        let visitor = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "db::tests::a_program_that_opens_the_store_and_leaves",
                "--exact",
            ])
            .env("MEMORY_STORE_TEST_VISIT", &path)
            .status()
            .unwrap();
        assert!(visitor.success());
        assert!(dir.join("store.sqlite3-wal").exists());
        drop(resident);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_store_taken_alone_is_closed_to_everyone_else() {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-memory-store-db-test-{}-alone",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.sqlite3");
        drop(open_store(&path).unwrap());
        let alone = open_alone(&path).unwrap();
        let read = || {
            open_store_read_only(&path, Duration::from_millis(50))?.query_row(
                "SELECT count(*) FROM sqlite_master",
                [],
                |_| Ok(()),
            )
        };
        assert!(read().is_err());
        drop(alone);
        assert!(read().is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plaintext_backup_a_killed_seal_was_still_writing_is_removed() {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-memory-store-db-test-{}-staged",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memory.db");
        std::fs::write(&path, "the store").unwrap();
        let of_another = dir.join(".other.db.plaintext-backup.rktmp-1-0");
        std::fs::write(&of_another, "not ours").unwrap();
        assert!(!seal_unfinished(&path));
        let staged = [
            ".memory.db.plaintext-backup.rktmp-1-0",
            ".memory.db.plaintext-backup.rktmp-1-0-journal",
        ]
        .map(|name| dir.join(name));
        for file in &staged {
            std::fs::write(file, "plaintext").unwrap();
        }
        assert!(seal_unfinished(&path));
        settle_interrupted_seal(&path, None).unwrap();
        assert!(!seal_unfinished(&path));
        assert!(staged.iter().all(|file| !file.exists()));
        assert!(path.exists() && of_another.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plaintext_upgrade_backup_beside_an_encrypted_store_is_unfinished_work() {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-memory-store-db-test-{}-upgrade-backup",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memory.db");
        let backup = dir.join("memory.db.pre-v2.bak");
        open_store(&backup)
            .unwrap()
            .execute_batch("CREATE TABLE memories (id TEXT, content TEXT); INSERT INTO memories VALUES ('1', 'before');")
            .unwrap();
        // A plain store leaves its backups as they are.
        drop(open_store(&path).unwrap());
        assert!(!seal_unfinished(&path));
        // Anything that does not start as a plaintext database reads as an encrypted one.
        std::fs::write(&path, [0x5a_u8; 4096]).unwrap();
        assert!(seal_unfinished(&path));
        let error = settle_interrupted_seal(&path, None).unwrap_err();
        assert!(error.contains("its key is not known"), "{error}");
        assert!(!store_is_sealed(&backup));
        settle_interrupted_seal(&path, Some(&[7; 32])).unwrap();
        assert!(store_is_sealed(&backup) && !seal_unfinished(&path));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_store_another_connection_has_open_is_not_sealed() {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-memory-store-db-test-{}-seal",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.sqlite3");
        let resident = open_store(&path).unwrap();
        resident
            .execute_batch("CREATE TABLE memories (id TEXT, content TEXT); INSERT INTO memories VALUES ('1', 'before');")
            .unwrap();

        let error = seal_plaintext_store(&path, &[7; 32]).unwrap_err();
        assert!(error.contains("in use by another program"), "{error}");
        assert!(!store_is_sealed(&path) && !seal_unfinished(&path));
        resident
            .execute_batch("INSERT INTO memories VALUES ('2', 'after');")
            .unwrap();
        drop(resident);
        let conn = open_store_read_only(&path, Duration::from_millis(100)).unwrap();
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM memories", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 2);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_store_creates_a_writable_database_in_a_temp_dir() {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-memory-store-db-test-{}-open",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("store.sqlite3");
        {
            let conn = open_store(&path).unwrap();
            conn.execute_batch("CREATE TABLE t (v INTEGER); INSERT INTO t VALUES (7);")
                .unwrap();
        }
        {
            let conn = open_store_read_only(&path, Duration::from_millis(100)).unwrap();
            let value: i64 = conn
                .query_row("SELECT v FROM t", [], |row| row.get(0))
                .unwrap();
            assert_eq!(value, 7);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
