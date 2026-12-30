//! Native SQLite [`SyncStore`] implementation (`sqlite` feature) sharing the exact
//! `0003_account_log.sql` table schema (`v2_roster`, `v2_devices`, `v2_log`) with Cloudflare D1.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::ledger::{
    FileCaps, FileLedger, LedgerFile, BACKFILL_SQL, CLEAR_TOMBSTONES_SQL, COMMIT_SQL, DUE_SQL,
    FIND_SQL, IS_BACKFILLED_SQL, LEDGER_SCHEMA_SQL, LEDGER_TOMBSTONES_SCHEMA_SQL,
    MARK_BACKFILLED_SQL, PAGE_SQL, RELEASE_SQL, REMOVE_SQL, RESERVE_SQL, TOMBSTONE_SQL,
};
use rightkit_db::{
    rusqlite::{params, Connection, OpenFlags, OptionalExtension, Row, TransactionBehavior},
    DbOptions, DurabilityProfile,
};
use rightkit_vault_sync::{
    Action, DeviceId, Hash, Roster, RosterEntry, SignedCheckpoint, ZERO_HASH,
};

use crate::auth::Scope;
use crate::compaction::{sql as compaction_sql, CompactionStore, LogMeta};
use crate::error::{Result, ServerError};
use crate::service::MAX_SEQUENCE;
use crate::store::{
    decode_hash_hex, decode_stored_op, encode_hash_hex, AdmissionSnapshot, AppendRosterResult,
    AppendRowResult, CallerDeviceState, CallerGuard, CheckpointDeviceState, CheckpointPrefetch,
    ClaimOwnerResult, CompleteRecoveryEnrollInput, DeviceRecord, DeviceSessionLookup,
    EraseDbCounts, EraseState, LogHead, LogSnapshot, NewLogRow, OpenPairSlotResult, PairMessageRow,
    PairSlotRow, PendingZoneWrite, PostPairMessageInput, PostPairMessageResult, PrepareZoneResult,
    PruneReport, PutCheckpointResult, RecoveryBundleData, RecoveryChallengeConsumed, RecoveryRow,
    RecoverySessionRow, RegisterRecoveryInput, RegisterRecoveryResult, RosterAppendSnapshot,
    RosterHead, RosterPage, RosterWriteGuard, StoredCheckpointRow, StoredLogRow, StoredV1Record,
    SyncStore, ZoneCommitResult, ZoneInfo, ZoneSavePolicy, ZoneSavePrefetch, ZoneWriteOutcome,
    MAX_ROSTER_ENTRIES,
};
use crate::worker_auth::{sql as auth_sql, AuthStore, WorkerAuthRecord, PROOF_LEVEL_MEMORY_MS};

mod checkpoint_pair;
mod recovery;
mod rows;
mod sync_store;
#[cfg(test)]
mod tests;
mod zones;

use rows::{
    check_caller_guard_tx, decode_v1_record_row, load_v1_records_by_names_conn,
    load_zone_info_conn, CallerGuardRefusal,
};

/// Full schema parity with `crates/rightkit-vault-sync-worker/migrations/` (`0001`..`0005`).
const SCHEMA_V2_LOG_SQL: &str = "
CREATE TABLE IF NOT EXISTS zones (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  zone       TEXT    NOT NULL,
  last_seq   INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  floor_seq  INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (app, account_id, zone)
);
CREATE TABLE IF NOT EXISTS records (
  app          TEXT    NOT NULL,
  account_id   TEXT    NOT NULL,
  zone         TEXT    NOT NULL,
  name         TEXT    NOT NULL,
  type         TEXT    NOT NULL,
  seq          INTEGER NOT NULL,
  version      INTEGER NOT NULL DEFAULT 1,
  updated_at   INTEGER NOT NULL,
  deleted_at   INTEGER,
  enc          BLOB,
  r2_key       TEXT,
  size_bytes   INTEGER NOT NULL DEFAULT 0,
  created_at   INTEGER NOT NULL,
  compacted_at INTEGER,
  PRIMARY KEY (app, account_id, zone, name),
  CHECK (enc IS NULL OR r2_key IS NULL)
);
CREATE INDEX IF NOT EXISTS idx_records_feed ON records (app, account_id, zone, seq);
CREATE TABLE IF NOT EXISTS rate_limits (
  app          TEXT    NOT NULL,
  account_id   TEXT    NOT NULL,
  window_start INTEGER NOT NULL,
  count        INTEGER NOT NULL,
  PRIMARY KEY (app, account_id, window_start)
);
CREATE INDEX IF NOT EXISTS idx_rate_limits_window ON rate_limits (window_start);
CREATE TABLE IF NOT EXISTS erased_accounts (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  erased_at  INTEGER NOT NULL,
  PRIMARY KEY (app, account_id)
);
CREATE TABLE IF NOT EXISTS v2_deployment_owner (
  singleton   INTEGER NOT NULL PRIMARY KEY CHECK (singleton = 1),
  app         TEXT    NOT NULL,
  account_id  TEXT    NOT NULL,
  root_device TEXT    NOT NULL,
  claimed_at  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS v2_deployment_secrets (
  singleton  INTEGER NOT NULL PRIMARY KEY CHECK (singleton = 1),
  jwt_secret TEXT    NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS v2_roster (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  seq        INTEGER NOT NULL,
  hash       TEXT    NOT NULL,
  prev_hash  TEXT    NOT NULL,
  action     TEXT    NOT NULL,
  device     TEXT    NOT NULL,
  signer     TEXT    NOT NULL,
  log_seq    INTEGER NOT NULL,
  entry      TEXT    NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (app, account_id, seq)
);
CREATE TABLE IF NOT EXISTS v2_devices (
  app          TEXT    NOT NULL,
  account_id   TEXT    NOT NULL,
  device       TEXT    NOT NULL,
  sign_key     TEXT    NOT NULL,
  enrolled_seq INTEGER NOT NULL,
  revoked_seq  INTEGER,
  revoked_at   INTEGER,
  ck_counter   INTEGER NOT NULL DEFAULT 0,
  ck_seq       INTEGER NOT NULL DEFAULT 0,
  ck_body      TEXT,
  ck_at        INTEGER,
  PRIMARY KEY (app, account_id, device)
);
CREATE TABLE IF NOT EXISTS v2_log (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  seq        INTEGER NOT NULL,
  op_id      TEXT    NOT NULL,
  link       TEXT    NOT NULL,
  prev_link  TEXT    NOT NULL,
  device     TEXT    NOT NULL,
  size_bytes INTEGER NOT NULL,
  bytes_cum  INTEGER NOT NULL,
  op         TEXT    NOT NULL,
  ciphertext BLOB,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (app, account_id, seq),
  UNIQUE (app, account_id, op_id)
);
CREATE TABLE IF NOT EXISTS v2_pair_slots (
  slot        TEXT    NOT NULL PRIMARY KEY,
  app         TEXT    NOT NULL,
  account_id  TEXT    NOT NULL,
  secret_hash TEXT    NOT NULL,
  created_at  INTEGER NOT NULL,
  expires_at  INTEGER NOT NULL,
  next_n      INTEGER NOT NULL DEFAULT 1,
  has_request INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS v2_pair_slots_account ON v2_pair_slots (app, account_id);
CREATE INDEX IF NOT EXISTS v2_pair_slots_expiry ON v2_pair_slots (expires_at);
CREATE TABLE IF NOT EXISTS v2_pair_messages (
  slot       TEXT    NOT NULL,
  n          INTEGER NOT NULL,
  sender     TEXT    NOT NULL,
  kind       TEXT    NOT NULL,
  body       TEXT    NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (slot, n)
);
CREATE TABLE IF NOT EXISTS v2_recovery (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  verifier   TEXT    NOT NULL,
  generation INTEGER NOT NULL,
  state      TEXT    NOT NULL DEFAULT 'active',
  claimed_at INTEGER,
  meta       TEXT    NOT NULL,
  statements TEXT    NOT NULL DEFAULT '[]',
  webauthn   TEXT    NOT NULL DEFAULT '[]',
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (app, account_id)
);
CREATE TABLE IF NOT EXISTS v2_recovery_tokens (
  id         TEXT    NOT NULL PRIMARY KEY,
  kind       TEXT    NOT NULL,
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  lookup     TEXT    NOT NULL DEFAULT '',
  generation INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS v2_recovery_tokens_account ON v2_recovery_tokens (app, account_id);
CREATE INDEX IF NOT EXISTS v2_recovery_tokens_expiry ON v2_recovery_tokens (expires_at);
CREATE TABLE IF NOT EXISTS v2_throttle (
  scope        TEXT    NOT NULL,
  key          TEXT    NOT NULL,
  window_start INTEGER NOT NULL,
  count        INTEGER NOT NULL DEFAULT 0,
  strikes      INTEGER NOT NULL DEFAULT 0,
  until        INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (scope, key, window_start)
);
CREATE INDEX IF NOT EXISTS v2_throttle_key ON v2_throttle (key);
";

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    let mut rows = stmt
        .query([])
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    while let Some(row) = rows
        .next()
        .map_err(|e| ServerError::Storage(e.to_string()))?
    {
        let name: String = row
            .get(1)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ensure_v1_compat_columns(conn: &Connection) -> Result<()> {
    if !table_has_column(conn, "zones", "floor_seq")? {
        conn.execute(
            "ALTER TABLE zones ADD COLUMN floor_seq INTEGER NOT NULL DEFAULT 0",
            [],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    }
    if !table_has_column(conn, "records", "compacted_at")? {
        conn.execute("ALTER TABLE records ADD COLUMN compacted_at INTEGER", [])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_records_compactable ON records (deleted_at)
         WHERE deleted_at IS NOT NULL AND compacted_at IS NULL",
        [],
    )
    .map_err(|e| ServerError::Storage(e.to_string()))?;
    Ok(())
}

/// SQLite `PRAGMA user_version` for the `0001`..`0011` schema supported by this binary.
pub const SQLITE_SCHEMA_VERSION: i32 = 11;

/// SQLite-backed [`SyncStore`] for the native self-host carrier.
pub struct SqliteSyncStore {
    conn: Mutex<Connection>,
}

fn initialize_schema(conn: &Connection) -> Result<()> {
    let user_version: i32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    if user_version > SQLITE_SCHEMA_VERSION {
        return Err(ServerError::Storage(format!(
            "database schema version {user_version} is newer than supported version {SQLITE_SCHEMA_VERSION}"
        )));
    }
    conn.execute_batch(SCHEMA_V2_LOG_SQL)
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    ensure_v1_compat_columns(conn)?;
    conn.execute_batch(LEDGER_SCHEMA_SQL)
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    conn.execute_batch(auth_sql::SCHEMA)
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    conn.execute_batch(auth_sql::HEADER_SCHEMA)
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    conn.execute_batch(compaction_sql::SCHEMA)
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    conn.execute_batch(LEDGER_TOMBSTONES_SCHEMA_SQL)
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    if user_version < SQLITE_SCHEMA_VERSION {
        conn.execute_batch(&format!("PRAGMA user_version = {SQLITE_SCHEMA_VERSION};"))
            .map_err(|e| ServerError::Storage(e.to_string()))?;
    }
    Ok(())
}

impl SqliteSyncStore {
    /// Open or create a durable SQLite database compatible with `crates/rightkit-vault-sync-worker/migrations/` (`0001`..`0005`).
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        // Check `PRAGMA user_version` read-only BEFORE `open_writer()` switches journal mode to WAL
        // so opening a newer-schema database leaves the file completely untouched.
        if path.exists() {
            let ro = Connection::open_with_flags(
                &path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
            let user_version: i32 = ro
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if user_version > SQLITE_SCHEMA_VERSION {
                return Err(ServerError::Storage(format!(
                    "database schema version {user_version} is newer than supported version {SQLITE_SCHEMA_VERSION}"
                )));
            }
        }
        let mut opts = DbOptions::new(path);
        opts.durability = DurabilityProfile::Full;
        opts.foreign_keys = true;
        let conn = opts
            .open_writer()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        initialize_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Open an in-memory SQLite database with the `0001`..`0005` schema (for tests).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(|e| ServerError::Storage(e.to_string()))?;
        initialize_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Checkpoint the WAL cleanly before graceful process shutdown.
    pub fn flush(&self) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    /// Seed a roster entry and matching `v2_devices` projection row (test-only helper).
    #[cfg(test)]
    pub(crate) fn seed_roster_entry(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
        now_ms: i64,
    ) -> Result<()> {
        let conn = self.lock_conn()?;
        let hash = encode_hash_hex(&entry.hash());
        let prev = encode_hash_hex(&entry.prev_hash);
        let entry_json =
            serde_json::to_string(entry).map_err(|e| ServerError::Encoding(e.to_string()))?;
        let action = match entry.action {
            rightkit_vault_sync::Action::Enroll => "Enroll",
            rightkit_vault_sync::Action::Revoke => "Revoke",
        };
        conn.execute(
            "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                scope.app(),
                scope.account(),
                to_sql_i64(entry.seq)?,
                hash,
                prev,
                action,
                entry.device.as_str(),
                entry.signer.as_str(),
                to_sql_i64(entry.log_seq)?,
                entry_json,
                now_ms,
            ],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;

        match entry.action {
            rightkit_vault_sync::Action::Enroll => {
                conn.execute(
                    "INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (app, account_id, device) DO NOTHING",
                    params![
                        scope.app(),
                        scope.account(),
                        entry.device.as_str(),
                        data_encoding::HEXLOWER.encode(&entry.sign_key),
                        to_sql_i64(entry.seq)?,
                    ],
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            }
            rightkit_vault_sync::Action::Revoke => {
                conn.execute(
                    "UPDATE v2_devices SET revoked_seq = ?4, revoked_at = ?5
                     WHERE app = ?1 AND account_id = ?2 AND device = ?3",
                    params![
                        scope.app(),
                        scope.account(),
                        entry.device.as_str(),
                        to_sql_i64(entry.seq)?,
                        now_ms,
                    ],
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            }
        }
        Ok(())
    }

    /// Seed an `erased_accounts` marker (unix ms) for SQLite admission parity tests.
    #[cfg(test)]
    pub(crate) fn seed_erased_at(&self, scope: &Scope, erased_at_ms: i64) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO erased_accounts (app, account_id, erased_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT (app, account_id) DO UPDATE SET erased_at = excluded.erased_at",
            params![scope.app(), scope.account(), erased_at_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    /// Seed the `v2_deployment_owner` singleton row for SQLite single-owner parity tests.
    #[cfg(test)]
    pub(crate) fn seed_deployment_owner(
        &self,
        app: &str,
        account_id: &str,
        root_device: &DeviceId,
        claimed_at_ms: i64,
    ) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO v2_deployment_owner (singleton, app, account_id, root_device, claimed_at)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT (singleton) DO UPDATE SET app = excluded.app, account_id = excluded.account_id",
            params![app, account_id, root_device.as_str(), claimed_at_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    /// Update a device's checkpoint floor `ck_seq` in `v2_devices` (test-only helper).
    #[cfg(test)]
    pub(crate) fn seed_floor(&self, scope: &Scope, device: &DeviceId, ck_seq: u64) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE v2_devices SET ck_seq = ?4
             WHERE app = ?1 AND account_id = ?2 AND device = ?3",
            params![
                scope.app(),
                scope.account(),
                device.as_str(),
                to_sql_i64(ck_seq)?
            ],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    /// Mark a device revoked directly in `v2_devices` (`revoked_seq IS NOT NULL`) to verify
    /// that push, pull, and admission enforce revocation from the materialized `v2_devices` table.
    #[cfg(test)]
    pub(crate) fn revoke_device_row(
        &self,
        scope: &Scope,
        device: &DeviceId,
        revoked_seq: u64,
        revoked_at_ms: i64,
    ) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE v2_devices SET revoked_seq = ?4, revoked_at = ?5
             WHERE app = ?1 AND account_id = ?2 AND device = ?3",
            params![
                scope.app(),
                scope.account(),
                device.as_str(),
                to_sql_i64(revoked_seq)?,
                revoked_at_ms,
            ],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn pending_device_challenge_count(&self) -> Result<usize> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM v2_recovery_tokens WHERE kind = 'device'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        usize::try_from(count).map_err(|_| ServerError::Corrupt)
    }

    #[cfg(test)]
    pub(crate) fn pending_pair_slot_count(&self) -> Result<usize> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM v2_pair_slots", [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        usize::try_from(count).map_err(|_| ServerError::Corrupt)
    }

    #[cfg(test)]
    pub(crate) fn pending_recovery_token_count(&self, kind: &str) -> Result<usize> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM v2_recovery_tokens WHERE kind = ?1",
                params![kind],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        usize::try_from(count).map_err(|_| ServerError::Corrupt)
    }

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| ServerError::Storage("sqlite lock poisoned".to_owned()))
    }

    fn read_pair_slot_locked(conn: &Connection, slot: &str) -> Result<Option<PairSlotRow>> {
        let row: Option<(String, String, String, String, i64, i64, i64)> = conn
            .query_row(
                "SELECT slot, app, account_id, secret_hash, expires_at, next_n, has_request
                 FROM v2_pair_slots WHERE slot = ?1",
                params![slot],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match row {
            Some((slot, app, account_id, secret_hex, expires_at, next_n, has_request)) => {
                Ok(Some(PairSlotRow {
                    slot,
                    app,
                    account_id,
                    secret_hash: decode_hash_hex(&secret_hex)?,
                    expires_at,
                    next_n: from_sql_u64(next_n)?,
                    has_request: has_request != 0,
                }))
            }
            None => Ok(None),
        }
    }

    fn read_recovery_row_locked(conn: &Connection, scope: &Scope) -> Result<Option<RecoveryRow>> {
        let row: Option<(String, i64, String, String, String, String)> = conn
            .query_row(
                "SELECT verifier, generation, state, meta, statements, webauthn
                 FROM v2_recovery WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match row {
            Some((verifier_hex, generation, state, meta, statements, webauthn)) => {
                Ok(Some(RecoveryRow {
                    verifier: decode_hash_hex(&verifier_hex)?,
                    generation: from_sql_u64(generation)?,
                    state,
                    meta,
                    statements,
                    webauthn,
                }))
            }
            None => Ok(None),
        }
    }

    fn read_head_locked(conn: &Connection, scope: &Scope) -> Result<LogHead> {
        let row = conn
            .query_row(
                "SELECT seq, link, bytes_cum FROM v2_log
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1",
                params![scope.app(), scope.account()],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match row {
            Some((seq, link_hex, bytes_cum)) => Ok(LogHead {
                seq: from_sql_u64(seq)?,
                link: decode_hash_hex(&link_hex)?,
                bytes_cum: from_sql_u64(bytes_cum)?,
            }),
            None => Ok(LogHead::default()),
        }
    }
}

fn to_sql_i64(v: u64) -> Result<i64> {
    if v > MAX_SEQUENCE {
        return Err(ServerError::Corrupt);
    }
    i64::try_from(v).map_err(|_| ServerError::Corrupt)
}

fn from_sql_u64(v: i64) -> Result<u64> {
    u64::try_from(v).map_err(|_| ServerError::Corrupt)
}

fn ledger_row(row: &Row<'_>) -> rightkit_db::rusqlite::Result<LedgerFile> {
    Ok(LedgerFile {
        app: row.get(0)?,
        account: row.get(1)?,
        id: row.get(2)?,
        size: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
        sha256: row.get(4)?,
        committed: row.get::<_, i64>(5)? != 0,
        at: row.get(6)?,
        expires_at: row.get(7)?,
    })
}

fn cap(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn db_err(e: rightkit_db::rusqlite::Error) -> ServerError {
    ServerError::Storage(e.to_string())
}

impl SqliteSyncStore {
    fn ledger_rows(
        &self,
        sql: &str,
        args: impl rightkit_db::rusqlite::Params,
    ) -> Result<Vec<LedgerFile>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn.prepare(sql).map_err(db_err)?;
        let rows = stmt.query_map(args, ledger_row).map_err(db_err)?;
        rows.collect::<rightkit_db::rusqlite::Result<_>>()
            .map_err(db_err)
    }

    fn ledger_write(&self, sql: &str, args: impl rightkit_db::rusqlite::Params) -> Result<usize> {
        self.lock_conn()?.execute(sql, args).map_err(db_err)
    }
}

#[async_trait(?Send)]
impl FileLedger for SqliteSyncStore {
    async fn is_backfilled(&self, scope: &Scope) -> Result<bool> {
        let found = self
            .lock_conn()?
            .query_row(
                IS_BACKFILLED_SQL,
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(db_err)?;
        Ok(found == Some(1))
    }

    async fn backfill(&self, scope: &Scope, files: &[LedgerFile], done: bool) -> Result<()> {
        let rows: Vec<(&str, u64, i64)> = files
            .iter()
            .map(|f| (f.id.as_str(), f.size, f.at))
            .collect();
        let json = serde_json::to_string(&rows).map_err(|_| ServerError::Corrupt)?;
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_err)?;
        tx.execute(BACKFILL_SQL, params![scope.app(), scope.account(), json])
            .map_err(db_err)?;
        if done {
            tx.execute(MARK_BACKFILLED_SQL, params![scope.app(), scope.account()])
                .map_err(db_err)?;
            tx.execute(CLEAR_TOMBSTONES_SQL, params![scope.app(), scope.account()])
                .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    async fn reserve(&self, file: &LedgerFile, caps: FileCaps) -> Result<bool> {
        let changed = self.ledger_write(
            RESERVE_SQL,
            params![
                file.app,
                file.account,
                file.id,
                cap(file.size),
                file.sha256,
                file.at,
                cap(caps.bytes),
                cap(caps.files),
                file.expires_at
            ],
        )?;
        Ok(changed > 0)
    }

    async fn commit(&self, file: &LedgerFile) -> Result<bool> {
        self.ledger_write(
            COMMIT_SQL,
            params![
                file.app,
                file.account,
                file.id,
                cap(file.size),
                file.sha256,
                file.at,
                file.expires_at
            ],
        )?;
        let found = self.ledger_rows(FIND_SQL, params![file.app, file.account, file.id])?;
        Ok(!found.is_empty())
    }

    async fn release(&self, file: &LedgerFile) -> Result<()> {
        self.ledger_write(
            RELEASE_SQL,
            params![file.app, file.account, file.id, file.sha256],
        )?;
        Ok(())
    }

    async fn remove(&self, scope: &Scope, ids: &[String]) -> Result<()> {
        let json = serde_json::to_string(ids).map_err(|_| ServerError::Corrupt)?;
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_err)?;
        tx.execute(TOMBSTONE_SQL, params![scope.app(), scope.account(), json])
            .map_err(db_err)?;
        tx.execute(REMOVE_SQL, params![scope.app(), scope.account(), json])
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    async fn find(&self, scope: &Scope, id: &str) -> Result<Option<LedgerFile>> {
        Ok(self
            .ledger_rows(FIND_SQL, params![scope.app(), scope.account(), id])?
            .pop())
    }

    async fn page(
        &self,
        scope: &Scope,
        after: &str,
        now_ms: i64,
        limit: usize,
    ) -> Result<Vec<LedgerFile>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.ledger_rows(
            PAGE_SQL,
            params![scope.app(), scope.account(), after, now_ms, limit],
        )
    }

    async fn due(&self, stale_before: i64, now_ms: i64, limit: usize) -> Result<Vec<LedgerFile>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.ledger_rows(DUE_SQL, params![stale_before, now_ms, limit])
    }
}

impl SqliteSyncStore {
    fn run(&self, statement: &str, values: impl rightkit_db::rusqlite::Params) -> Result<usize> {
        self.lock_conn()?
            .execute(statement, values)
            .map_err(|e| ServerError::Storage(e.to_string()))
    }

    fn first<T>(
        &self,
        statement: &str,
        values: impl rightkit_db::rusqlite::Params,
        map: impl FnOnce(&rightkit_db::rusqlite::Row<'_>) -> rightkit_db::rusqlite::Result<T>,
    ) -> Result<Option<T>> {
        self.lock_conn()?
            .query_row(statement, values, map)
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))
    }
}

#[async_trait(?Send)]
impl AuthStore for SqliteSyncStore {
    async fn load_worker_auth(&self, scope: &Scope) -> Result<Option<WorkerAuthRecord>> {
        let row = self.first(
            auth_sql::LOAD_AUTH,
            params![scope.app(), scope.account()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )?;
        row.map(|(public_key, salt_hex, kdf_json)| {
            Ok(WorkerAuthRecord {
                public_key: decode_hash_hex(&public_key)?,
                salt_hex,
                kdf_json,
            })
        })
        .transpose()
    }

    async fn put_worker_auth(
        &self,
        scope: &Scope,
        record: &WorkerAuthRecord,
        expected: Option<&[u8; 32]>,
        now_ms: i64,
    ) -> Result<bool> {
        let key = encode_hash_hex(&record.public_key);
        let written = match expected {
            None => self.first(
                auth_sql::INSERT_AUTH,
                params![
                    scope.app(),
                    scope.account(),
                    key,
                    record.salt_hex,
                    record.kdf_json,
                    now_ms
                ],
                |r| r.get::<_, i64>(0),
            )?,
            Some(old) => self.first(
                auth_sql::REPLACE_AUTH,
                params![
                    scope.app(),
                    scope.account(),
                    key,
                    record.salt_hex,
                    record.kdf_json,
                    now_ms,
                    encode_hash_hex(old)
                ],
                |r| r.get::<_, i64>(0),
            )?,
        };
        Ok(written.is_some())
    }

    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool> {
        Ok(self
            .first(auth_sql::INSERT_ONCE, params![id, expires_at_ms], |r| {
                r.get::<_, i64>(0)
            })?
            .is_some())
    }

    async fn take_once(&self, id: &str, now_ms: i64) -> Result<Option<i64>> {
        self.first(auth_sql::TAKE_ONCE, params![id, now_ms], |r| {
            r.get::<_, i64>(0)
        })
    }

    async fn count_proof_attempt(&self, key: &str, now_ms: i64) -> Result<i64> {
        self.first(auth_sql::COUNT_ATTEMPT, params![key, now_ms], |r| {
            r.get::<_, i64>(0)
        })?
        .ok_or(ServerError::Corrupt)
    }

    async fn clear_proof_attempts(&self, key: &str) -> Result<()> {
        self.run(auth_sql::CLEAR_ATTEMPTS, params![key])?;
        Ok(())
    }

    async fn load_vault_header(&self, scope: &Scope) -> Result<Option<String>> {
        self.first(
            auth_sql::LOAD_HEADER,
            params![scope.app(), scope.account()],
            |r| r.get::<_, String>(0),
        )
    }

    async fn put_vault_header(&self, scope: &Scope, header: &str, now_ms: i64) -> Result<()> {
        self.run(
            auth_sql::PUT_HEADER,
            params![scope.app(), scope.account(), header, now_ms],
        )?;
        Ok(())
    }
}

#[async_trait(?Send)]
impl CompactionStore for SqliteSyncStore {
    async fn record_log_reader(&self, scope: &Scope, device: &DeviceId) -> Result<()> {
        self.run(
            compaction_sql::INSERT_READER,
            params![scope.app(), scope.account(), device.as_str()],
        )?;
        Ok(())
    }

    async fn load_log_readers(&self, scope: &Scope) -> Result<BTreeSet<DeviceId>> {
        let conn = self.lock_conn()?;
        let mut statement = conn
            .prepare(compaction_sql::LOAD_READERS)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let rows = statement
            .query_map(params![scope.app(), scope.account()], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        rows.map(|row| {
            let raw = row.map_err(|e| ServerError::Storage(e.to_string()))?;
            DeviceId::parse(&raw).map_err(|_| ServerError::Corrupt)
        })
        .collect()
    }

    async fn load_log_meta(
        &self,
        scope: &Scope,
        after: u64,
        through: u64,
        limit: usize,
    ) -> Result<Vec<LogMeta>> {
        let conn = self.lock_conn()?;
        let mut statement = conn
            .prepare(compaction_sql::LOAD_META)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let rows = statement
            .query_map(
                params![
                    scope.app(),
                    scope.account(),
                    to_sql_i64(after)?,
                    to_sql_i64(through)?,
                    i64::try_from(limit).map_err(|_| ServerError::Corrupt)?
                ],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        rows.map(|row| {
            let (seq, op, has_body) = row.map_err(|e| ServerError::Storage(e.to_string()))?;
            Ok(LogMeta {
                seq: from_sql_u64(seq)?,
                op: decode_stored_op(&op, None)?,
                has_body,
            })
        })
        .collect()
    }

    async fn compact_log_rows(&self, scope: &Scope, seqs: &[u64]) -> Result<()> {
        let list = serde_json::to_string(seqs).map_err(|e| ServerError::Encoding(e.to_string()))?;
        self.run(
            compaction_sql::COMPACT_ROWS,
            params![scope.app(), scope.account(), list],
        )?;
        Ok(())
    }

    async fn load_freed_bytes(&self, scope: &Scope) -> Result<u64> {
        let total = self
            .first(
                compaction_sql::FREED_BYTES,
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )?
            .unwrap_or(0);
        from_sql_u64(total)
    }
}
