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
use rightkit_db::rusqlite::{self, params, Connection};
use rightkit_db::{DbOptions, DurabilityProfile};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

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

fn sidecars(store: &Path) -> [PathBuf; 2] {
    let wal = {
        let mut name = store.file_name().unwrap_or_default().to_os_string();
        name.push("-wal");
        store.with_file_name(name)
    };
    let shm = {
        let mut name = store.file_name().unwrap_or_default().to_os_string();
        name.push("-shm");
        store.with_file_name(name)
    };
    [wal, shm]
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
    sealing_path(store).exists() || plaintext_backup_path(store).exists()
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
    Ok(())
}

/// Open `store` as its only user, with everything in the one file. SQLite leaves WAL mode, and
/// removes its two sidecar files, only when no other connection has the store open.
fn open_alone(store: &Path) -> Result<Connection, String> {
    let conn = DbOptions::new(store)
        .open_writer()
        .map_err(|error| format!("open the plaintext store: {error}"))?;
    let mode = conn.query_row("PRAGMA journal_mode=DELETE", [], |row| {
        row.get::<_, String>(0)
    });
    match mode {
        Ok(mode) if mode.eq_ignore_ascii_case("delete") => Ok(conn),
        _ => Err("the store is in use by another program".to_owned()),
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
    let before =
        table_digest(&plain).map_err(|error| format!("read the plaintext store: {error}"))?;
    drop(plain);
    let sealing = sealing_path(store);
    if let Err(error) = write_checked_copy(store, &sealing, key, &before) {
        discard(std::fs::remove_file(&sealing));
        discard(std::fs::remove_file(plaintext_backup_path(store)));
        return Err(format!("{error}; nothing was changed"));
    }
    rightkit_fs::publish_file(&sealing, store)
        .map_err(|error| format!("swap in the encrypted store: {error}"))?;
    settle_interrupted_seal(store, Some(key))?;
    Ok(SealReport {
        tables: before.0,
        rows: before.1,
    })
}

/// Back `store` up and write its encrypted copy to `sealing`. `Ok` means that both hold `before` and
/// that nobody wrote or opened the store meanwhile.
fn write_checked_copy(
    store: &Path,
    sealing: &Path,
    key: &[u8; 32],
    before: &(usize, u64, String),
) -> Result<(), String> {
    let backup = plaintext_backup_path(store);
    rightkit_fs::copy_tree(store, &backup, rightkit_fs::CopyOptions::new(false, false))
        .map_err(|error| format!("back up {}: {error}", store.display()))?;
    export_encrypted_copy(store, sealing, key)
        .map_err(|error| format!("export the encrypted copy: {error}"))?;
    let copy = DbOptions::new(sealing)
        .with_raw_key(*key)
        .open_read_only()
        .map_err(|error| format!("open the encrypted copy: {error}"))?;
    let after = table_digest(&copy).map_err(|error| format!("read the encrypted copy: {error}"))?;
    if after != *before {
        return Err("the encrypted copy does not match the plaintext store".to_owned());
    }
    let last = open_alone(store)?;
    let now = table_digest(&last).map_err(|error| format!("read the plaintext store: {error}"))?;
    if now != *before {
        return Err("the store was written to while it was copied".to_owned());
    }
    drop(last);
    // One that is there belongs to a program that has just opened the store.
    if sidecars(store).iter().any(|sidecar| sidecar.exists()) {
        return Err("the store is in use by another program".to_owned());
    }
    Ok(())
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
    conn.execute(
        &format!("ATTACH DATABASE ?1 AS sealed KEY {}", key_literal(key)),
        [destination.to_string_lossy().as_ref()],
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
        [destination.to_string_lossy().as_ref()],
    )?;
    conn.query_row("SELECT sqlcipher_export('plain')", [], |_| Ok(()))?;
    let version: i64 = conn.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
    conn.execute_batch(&format!("PRAGMA plain.user_version = {version}"))?;
    conn.execute_batch("DETACH DATABASE plain")
}

pub fn store_is_sealed(path: &Path) -> bool {
    match std::fs::File::open(path) {
        Ok(mut file) => {
            use std::io::Read;
            let mut head = [0u8; 16];
            file.read_exact(&mut head).is_ok() && head != *b"SQLite format 3\0"
        }
        Err(_) => false,
    }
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
