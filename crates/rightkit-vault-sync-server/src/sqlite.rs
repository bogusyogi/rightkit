//! Native SQLite [`SyncStore`] implementation (`sqlite` feature) sharing the exact
//! `0003_account_log.sql` table schema (`v2_roster`, `v2_devices`, `v2_log`) with Cloudflare D1.

use std::collections::BTreeMap;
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

/// SQLite `PRAGMA user_version` for the `0001`..`0008` schema supported by this binary.
pub const SQLITE_SCHEMA_VERSION: i32 = 8;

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

#[async_trait(?Send)]
impl SyncStore for SqliteSyncStore {
    fn file_ledger(&self) -> &dyn FileLedger {
        self
    }

    async fn load_roster(&self, scope: &Scope) -> Result<Option<Roster>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT seq, entry FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq ASC LIMIT ?3",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let limit = i64::try_from(MAX_ROSTER_ENTRIES)
            .map_err(|_| ServerError::Corrupt)?
            .saturating_add(1);
        let mut rows = stmt
            .query(params![scope.app(), scope.account(), limit])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut roster: Option<Roster> = None;
        let mut count = 0usize;
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            count = count.saturating_add(1);
            if count > MAX_ROSTER_ENTRIES {
                return Err(ServerError::Corrupt);
            }
            let seq = from_sql_u64(
                row.get::<_, i64>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            )?;
            let raw = row
                .get::<_, String>(1)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let entry: RosterEntry =
                serde_json::from_str(&raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
            if entry.seq != seq {
                return Err(ServerError::Corrupt);
            }
            let current =
                roster.get_or_insert_with(|| Roster::new(scope.account(), entry.device.clone()));
            current.apply(&entry).map_err(|_| ServerError::Corrupt)?;
        }
        Ok(roster)
    }

    async fn load_admission_snapshot(
        &self,
        scope: &Scope,
        caller_device: Option<&DeviceId>,
        check_owner: bool,
        rate_window_start: i64,
        rate_cost: u64,
    ) -> Result<AdmissionSnapshot> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let erased_at: Option<i64> = tx
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let erase_pending_count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                params![acct_key],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let erase_pending = erase_pending_count > 0;

        let rate_count_i64: i64 = tx
            .query_row(
                "INSERT INTO rate_limits (app, account_id, window_start, count)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (app, account_id, window_start) DO UPDATE SET count = count + excluded.count
                 RETURNING count",
                params![scope.app(), scope.account(), rate_window_start, to_sql_i64(rate_cost)?],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let rate_count = from_sql_u64(rate_count_i64)?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let dev_param = caller_device.map_or("", DeviceId::as_str);
        let (known, active): (i64, i64) = tx
            .query_row(
                "SELECT COUNT(*) AS known,
                        COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0) AS active
                 FROM v2_devices WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account(), dev_param],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let owner = if check_owner {
            tx.query_row(
                "SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        } else {
            None
        };

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let caller_device_state = caller_device.map(|_| {
            if active > 0 {
                CallerDeviceState::Active
            } else {
                CallerDeviceState::RevokedOrUnknown
            }
        });

        Ok(AdmissionSnapshot {
            owner,
            erased_at,
            erase_pending,
            has_any_device: known > 0,
            caller_device_state,
            rate_count,
        })
    }

    async fn bump_throttle(&self, scope_name: &str, key: &str, window_start: i64) -> Result<u64> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row(
                "INSERT INTO v2_throttle (scope, key, window_start, count) VALUES (?1, ?2, ?3, 1)
                 ON CONFLICT (scope, key, window_start) DO UPDATE SET count = count + 1
                 RETURNING count",
                params![scope_name, key, window_start],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        from_sql_u64(count)
    }

    async fn claim_owner(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
        hash: &Hash,
        entry_json: &str,
        now_ms: i64,
    ) -> Result<ClaimOwnerResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let hash_hex = encode_hash_hex(hash);
        let zero_hex = encode_hash_hex(&ZERO_HASH);
        let sign_key_hex = encode_hash_hex(&entry.sign_key);

        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let owner_inserted: Option<i64> = tx
            .query_row(
                "INSERT INTO v2_deployment_owner (singleton, app, account_id, root_device, claimed_at)
                 SELECT 1, ?1, ?2, ?3, ?4
                 WHERE NOT EXISTS (SELECT 1 FROM v2_deployment_owner WHERE singleton = 1)
                   AND NOT EXISTS (SELECT 1 FROM v2_roster)
                   AND NOT EXISTS (SELECT 1 FROM v2_devices)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?5 AND window_start = 0)
                 ON CONFLICT (singleton) DO NOTHING
                 RETURNING singleton",
                params![scope.app(), scope.account(), entry.device.as_str(), now_ms, acct_key],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if owner_inserted.is_none() {
            return Ok(ClaimOwnerResult::AlreadyClaimed);
        }

        let roster_inserted: Option<i64> = tx
            .query_row(
                "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                 VALUES (?1, ?2, 1, ?3, ?4, 'Enroll', ?5, ?5, 0, ?6, ?7)
                 ON CONFLICT DO NOTHING
                 RETURNING seq",
                params![
                    scope.app(),
                    scope.account(),
                    hash_hex,
                    zero_hex,
                    entry.device.as_str(),
                    entry_json,
                    now_ms,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let device_inserted: Option<String> = tx
            .query_row(
                "INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq)
                 VALUES (?1, ?2, ?3, ?4, 1)
                 ON CONFLICT (app, account_id, device) DO NOTHING
                 RETURNING device",
                params![
                    scope.app(),
                    scope.account(),
                    entry.device.as_str(),
                    sign_key_hex
                ],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if roster_inserted.is_none() || device_inserted.is_none() {
            return Ok(ClaimOwnerResult::AlreadyClaimed);
        }

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(ClaimOwnerResult::Claimed)
    }

    async fn list_roster_page(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<RosterPage> {
        let conn = self.lock_conn()?;
        let head_row: Option<(i64, String)> = conn
            .query_row(
                "SELECT seq, hash FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1",
                params![scope.app(), scope.account()],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let (head_seq, head_hash) = match head_row {
            Some((seq, hash_hex)) => {
                let s = from_sql_u64(seq)?;
                if s > u64::try_from(MAX_ROSTER_ENTRIES).map_err(|_| ServerError::Corrupt)? {
                    return Err(ServerError::Corrupt);
                }
                (s, decode_hash_hex(&hash_hex)?)
            }
            None => (0, ZERO_HASH),
        };

        let fetch_limit =
            i64::try_from(limit.saturating_add(1)).map_err(|_| ServerError::Corrupt)?;
        let mut stmt = conn
            .prepare(
                "SELECT entry FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 AND seq > ?3 ORDER BY seq ASC LIMIT ?4",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![
                scope.app(),
                scope.account(),
                to_sql_i64(after)?,
                fetch_limit,
            ])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut raw_entries = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            raw_entries.push(
                row.get::<_, String>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            );
        }
        let more = raw_entries.len() > limit;
        let mut entries = Vec::with_capacity(raw_entries.len().min(limit));
        for raw in raw_entries.into_iter().take(limit) {
            let val: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
            entries.push(val);
        }
        Ok(RosterPage {
            entries,
            head_seq,
            head_hash,
            more,
        })
    }

    async fn load_roster_append_snapshot(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
    ) -> Result<RosterAppendSnapshot> {
        let conn = self.lock_conn()?;
        let head = match conn
            .query_row(
                "SELECT seq, hash, log_seq FROM v2_roster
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
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            Some((seq, hash_hex, log_seq)) => RosterHead {
                seq: from_sql_u64(seq)?,
                hash: decode_hash_hex(&hash_hex)?,
                log_seq: from_sql_u64(log_seq)?,
            },
            None => RosterHead::default(),
        };

        let hash_at_seq = conn
            .query_row(
                "SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                params![scope.app(), scope.account(), to_sql_i64(entry.seq)?],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
            .as_deref()
            .map(decode_hash_hex)
            .transpose()?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let mut devices = BTreeMap::new();
        {
            let mut dev_stmt = conn
                .prepare(
                    "SELECT device, sign_key, revoked_seq, ck_seq FROM v2_devices
                     WHERE app = ?1 AND account_id = ?2 AND (device = ?3 OR device = ?4)",
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let mut rows = dev_stmt
                .query(params![
                    scope.app(),
                    scope.account(),
                    entry.signer.as_str(),
                    entry.device.as_str(),
                ])
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            while let Some(row) = rows
                .next()
                .map_err(|e| ServerError::Storage(e.to_string()))?
            {
                let dev_str = row
                    .get::<_, String>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let sign_key_hex = row
                    .get::<_, String>(1)
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let revoked_seq = row
                    .get::<_, Option<i64>>(2)
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let ck_seq = from_sql_u64(
                    row.get::<_, i64>(3)
                        .map_err(|e| ServerError::Storage(e.to_string()))?,
                )?;
                let dev = DeviceId::parse(&dev_str).map_err(|_| ServerError::Corrupt)?;
                devices.insert(
                    dev,
                    DeviceRecord {
                        sign_key: decode_hash_hex(&sign_key_hex)?,
                        revoked: revoked_seq.is_some(),
                        ck_seq,
                    },
                );
            }
        }

        let log_link_at_seq = if entry.log_seq == 0 {
            Some(ZERO_HASH)
        } else {
            conn.query_row(
                "SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                params![scope.app(), scope.account(), to_sql_i64(entry.log_seq)?],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
            .as_deref()
            .map(decode_hash_hex)
            .transpose()?
        };

        let active_i64: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND revoked_seq IS NULL",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let active_device_count = from_sql_u64(active_i64)?;

        let mut key_reused = false;
        if entry.action == Action::Enroll {
            let mut enroll_stmt = conn
                .prepare(
                    "SELECT entry FROM v2_roster
                     WHERE app = ?1 AND account_id = ?2 AND action = 'Enroll'",
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let mut enroll_rows = enroll_stmt
                .query(params![scope.app(), scope.account()])
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            while let Some(row) = enroll_rows
                .next()
                .map_err(|e| ServerError::Storage(e.to_string()))?
            {
                let raw = row
                    .get::<_, String>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let existing: RosterEntry =
                    serde_json::from_str(&raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
                if existing.sign_key == entry.sign_key
                    || existing.sign_key == entry.enc_key
                    || existing.enc_key == entry.sign_key
                    || existing.enc_key == entry.enc_key
                {
                    key_reused = true;
                    break;
                }
            }
        }

        Ok(RosterAppendSnapshot {
            head,
            hash_at_seq,
            devices,
            log_link_at_seq,
            active_device_count,
            key_reused,
        })
    }

    async fn append_roster_entry(
        &self,
        scope: &Scope,
        write_guard: RosterWriteGuard<'_>,
        entry: &RosterEntry,
        hash: &Hash,
        entry_json: &str,
        now_ms: i64,
    ) -> Result<AppendRosterResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let hash_hex = encode_hash_hex(hash);
        let prev_hex = encode_hash_hex(&entry.prev_hash);
        let zero_hex = encode_hash_hex(&ZERO_HASH);
        let action_str = match entry.action {
            Action::Enroll => "Enroll",
            Action::Revoke => "Revoke",
        };
        let seq_i64 = to_sql_i64(entry.seq)?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let inserted: Option<i64> = match write_guard {
            RosterWriteGuard::Caller(caller) => {
                let dev_opt = caller.device.map(DeviceId::as_str);
                tx.query_row(
                    "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
                     WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2)
                       AND ?5 = COALESCE((SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
                       AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?13)
                       AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?14 AND window_start = 0)
                       AND ((?15 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?15 AND revoked_seq IS NULL))
                         OR (?15 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2)))
                     ON CONFLICT DO NOTHING
                     RETURNING seq",
                    params![
                        scope.app(),
                        scope.account(),
                        seq_i64,
                        hash_hex,
                        prev_hex,
                        action_str,
                        entry.device.as_str(),
                        entry.signer.as_str(),
                        to_sql_i64(entry.log_seq)?,
                        entry_json,
                        now_ms,
                        zero_hex,
                        caller.erase_cutoff_ms,
                        acct_key,
                        dev_opt,
                    ],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(|e| ServerError::Storage(e.to_string()))?
            }
            RosterWriteGuard::Recovery { generation } => tx
                .query_row(
                    "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
                     WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2)
                       AND ?5 = COALESCE((SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
                       AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?13 AND window_start = 0)
                       AND EXISTS (SELECT 1 FROM v2_recovery WHERE app = ?1 AND account_id = ?2 AND generation = ?14 AND state = 'claimed')
                     ON CONFLICT DO NOTHING
                     RETURNING seq",
                    params![
                        scope.app(),
                        scope.account(),
                        seq_i64,
                        hash_hex,
                        prev_hex,
                        action_str,
                        entry.device.as_str(),
                        entry.signer.as_str(),
                        to_sql_i64(entry.log_seq)?,
                        entry_json,
                        now_ms,
                        zero_hex,
                        acct_key,
                        to_sql_i64(generation)?,
                    ],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(|e| ServerError::Storage(e.to_string()))?,
        };

        if inserted.is_none() {
            match write_guard {
                RosterWriteGuard::Caller(caller) => {
                    let erased_at: Option<i64> = tx
                        .query_row(
                            "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                            params![scope.app(), scope.account()],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()
                        .map_err(|e| ServerError::Storage(e.to_string()))?;
                    if erased_at.is_some_and(|t| t >= caller.erase_cutoff_ms) {
                        return Ok(AppendRosterResult::TokenRevoked);
                    }
                    let pending: i64 = tx
                        .query_row(
                            "SELECT COUNT(*) FROM v2_throttle
                             WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                            params![acct_key],
                            |r| r.get::<_, i64>(0),
                        )
                        .map_err(|e| ServerError::Storage(e.to_string()))?;
                    if pending > 0 {
                        return Ok(AppendRosterResult::EraseInProgress);
                    }
                    let dev_param = caller.device.map_or("", DeviceId::as_str);
                    let (known, active): (i64, i64) = tx
                        .query_row(
                            "SELECT COUNT(*),
                                    COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0)
                             FROM v2_devices WHERE app = ?1 AND account_id = ?2",
                            params![scope.app(), scope.account(), dev_param],
                            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                        )
                        .map_err(|e| ServerError::Storage(e.to_string()))?;
                    if caller.device.is_some() && active == 0 {
                        return Ok(AppendRosterResult::DeviceRevoked);
                    }
                    if caller.device.is_none() && known > 0 {
                        return Ok(AppendRosterResult::DeviceTokenNeeded);
                    }
                }
                RosterWriteGuard::Recovery { generation } => {
                    let pending: i64 = tx
                        .query_row(
                            "SELECT COUNT(*) FROM v2_throttle
                             WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                            params![acct_key],
                            |r| r.get::<_, i64>(0),
                        )
                        .map_err(|e| ServerError::Storage(e.to_string()))?;
                    if pending > 0 {
                        return Ok(AppendRosterResult::EraseInProgress);
                    }
                    let claimed: i64 = tx
                        .query_row(
                            "SELECT COUNT(*) FROM v2_recovery
                             WHERE app = ?1 AND account_id = ?2 AND generation = ?3 AND state = 'claimed'",
                            params![scope.app(), scope.account(), to_sql_i64(generation)?],
                            |r| r.get::<_, i64>(0),
                        )
                        .map_err(|e| ServerError::Storage(e.to_string()))?;
                    if claimed == 0 {
                        return Ok(AppendRosterResult::RecoveryNotClaimed);
                    }
                }
            }
            let existing: Option<String> = tx
                .query_row(
                    "SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                    params![scope.app(), scope.account(), seq_i64],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if existing.as_deref() == Some(hash_hex.as_str()) {
                return Ok(AppendRosterResult::AlreadyPresent {
                    head_seq: entry.seq,
                    head_hash: *hash,
                });
            }
            return Ok(AppendRosterResult::SeqTaken);
        }

        match entry.action {
            Action::Enroll => {
                let sign_key_hex = encode_hash_hex(&entry.sign_key);
                tx.execute(
                    "INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (app, account_id, device) DO NOTHING",
                    params![
                        scope.app(),
                        scope.account(),
                        entry.device.as_str(),
                        sign_key_hex,
                        seq_i64,
                    ],
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            }
            Action::Revoke => {
                tx.execute(
                    "UPDATE v2_devices SET revoked_seq = ?4, revoked_at = ?5
                     WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NULL",
                    params![
                        scope.app(),
                        scope.account(),
                        entry.device.as_str(),
                        seq_i64,
                        now_ms,
                    ],
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            }
        }

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(AppendRosterResult::Appended)
    }

    async fn store_device_challenge(
        &self,
        scope: &Scope,
        challenge_hex: &str,
        device: &DeviceId,
        created_at: i64,
        expires_at: i64,
    ) -> Result<()> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_recovery_tokens WHERE kind = 'device' AND expires_at <= ?1",
            params![created_at],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        tx.execute(
            "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
             SELECT ?1, 'device', ?2, ?3, ?4, 0, ?5, ?6
             WHERE NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?7 AND window_start = 0)",
            params![
                challenge_hex,
                scope.app(),
                scope.account(),
                device.as_str(),
                created_at,
                expires_at,
                acct_key,
            ],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn consume_device_challenge(
        &self,
        scope: &Scope,
        challenge_hex: &str,
        device: &DeviceId,
        now_ms: i64,
        check_owner: bool,
    ) -> Result<DeviceSessionLookup> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let expires_at: Option<i64> = tx
            .query_row(
                "DELETE FROM v2_recovery_tokens
                 WHERE id = ?1 AND kind = 'device' AND app = ?2 AND account_id = ?3
                   AND lookup = ?4 AND expires_at > ?5
                 RETURNING expires_at",
                params![
                    challenge_hex,
                    scope.app(),
                    scope.account(),
                    device.as_str(),
                    now_ms,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let sign_key_hex: Option<String> = tx
            .query_row(
                "SELECT sign_key FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NULL",
                params![scope.app(), scope.account(), device.as_str()],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let active_sign_key = sign_key_hex.as_deref().map(decode_hash_hex).transpose()?;

        let owner = if check_owner {
            tx.query_row(
                "SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        } else {
            None
        };

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(DeviceSessionLookup {
            expires_at,
            active_sign_key,
            owner,
        })
    }

    async fn load_log_snapshot(
        &self,
        scope: &Scope,
        candidate_op_ids: &[String],
    ) -> Result<LogSnapshot> {
        let conn = self.lock_conn()?;
        let head = Self::read_head_locked(&conn, scope)?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let limit = i64::try_from(MAX_ROSTER_ENTRIES)
            .map_err(|_| ServerError::Corrupt)?
            .saturating_add(1);
        let mut dev_stmt = conn
            .prepare(
                "SELECT device, sign_key, revoked_seq, ck_seq FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 LIMIT ?3",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut dev_rows = dev_stmt
            .query(params![scope.app(), scope.account(), limit])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut devices = BTreeMap::new();
        let mut count = 0usize;
        while let Some(row) = dev_rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            count = count.saturating_add(1);
            if count > MAX_ROSTER_ENTRIES {
                return Err(ServerError::Corrupt);
            }
            let dev_str = row
                .get::<_, String>(0)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let sign_key_hex = row
                .get::<_, String>(1)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let revoked_seq = row
                .get::<_, Option<i64>>(2)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let ck_seq = from_sql_u64(
                row.get::<_, i64>(3)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            )?;
            let dev = DeviceId::parse(&dev_str).map_err(|_| ServerError::Corrupt)?;
            let sign_key = decode_hash_hex(&sign_key_hex)?;
            devices.insert(
                dev,
                DeviceRecord {
                    sign_key,
                    revoked: revoked_seq.is_some(),
                    ck_seq,
                },
            );
        }

        let mut existing_ops = BTreeMap::new();
        if !candidate_op_ids.is_empty() {
            let mut op_stmt = conn
                .prepare(
                    "SELECT seq, link FROM v2_log
                     WHERE app = ?1 AND account_id = ?2 AND op_id = ?3",
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            for op_id in candidate_op_ids {
                if let Some((seq, link_hex)) = op_stmt
                    .query_row(params![scope.app(), scope.account(), op_id], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                    })
                    .optional()
                    .map_err(|e| ServerError::Storage(e.to_string()))?
                {
                    existing_ops.insert(
                        op_id.clone(),
                        (from_sql_u64(seq)?, decode_hash_hex(&link_hex)?),
                    );
                }
            }
        }

        Ok(LogSnapshot {
            head,
            devices,
            existing_ops,
        })
    }

    async fn load_log_head(&self, scope: &Scope) -> Result<LogHead> {
        let conn = self.lock_conn()?;
        Self::read_head_locked(&conn, scope)
    }

    async fn load_floors(&self, scope: &Scope) -> Result<BTreeMap<DeviceId, u64>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT device, ck_seq FROM v2_devices WHERE app = ?1 AND account_id = ?2")
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![scope.app(), scope.account()])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut floors = BTreeMap::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            let dev_str = row
                .get::<_, String>(0)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let ck_seq = from_sql_u64(
                row.get::<_, i64>(1)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            )?;
            let dev = DeviceId::parse(&dev_str).map_err(|_| ServerError::Corrupt)?;
            floors.insert(dev, ck_seq);
        }
        Ok(floors)
    }

    async fn load_link_at(&self, scope: &Scope, seq: u64) -> Result<Option<Hash>> {
        if seq == 0 {
            return Ok(Some(ZERO_HASH));
        }
        let conn = self.lock_conn()?;
        let hex = conn
            .query_row(
                "SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                params![scope.app(), scope.account(), to_sql_i64(seq)?],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        hex.as_deref().map(decode_hash_hex).transpose()
    }

    async fn find_op_by_id(&self, scope: &Scope, op_id: &str) -> Result<Option<(u64, Hash)>> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "SELECT seq, link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND op_id = ?3",
                params![scope.app(), scope.account(), op_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match row {
            Some((seq, link_hex)) => Ok(Some((from_sql_u64(seq)?, decode_hash_hex(&link_hex)?))),
            None => Ok(None),
        }
    }

    async fn append_log_row(&self, scope: &Scope, row: &NewLogRow) -> Result<AppendRowResult> {
        let conn = self.lock_conn()?;
        let zero_hex = encode_hash_hex(&ZERO_HASH);
        let link_hex = encode_hash_hex(&row.link);
        let prev_hex = encode_hash_hex(&row.prev_link);
        let ct: Option<&[u8]> = if row.ciphertext.is_empty() {
            None
        } else {
            Some(row.ciphertext.as_slice())
        };

        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let inserted = conn
            .query_row(
                "INSERT INTO v2_log (app, account_id, seq, op_id, link, prev_link, device, size_bytes, bytes_cum, op, ciphertext, created_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                        COALESCE((SELECT bytes_cum FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), 0) + ?8,
                        ?9, ?10, ?11
                 WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_log WHERE app = ?1 AND account_id = ?2)
                   AND ?6 = COALESCE((SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
                   AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?7 AND revoked_seq IS NULL)
                   AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?13)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?14 AND window_start = 0)
                 ON CONFLICT DO NOTHING
                 RETURNING seq",
                params![
                    scope.app(),
                    scope.account(),
                    to_sql_i64(row.seq)?,
                    row.op_id,
                    link_hex,
                    prev_hex,
                    row.device.as_str(),
                    to_sql_i64(row.size_bytes)?,
                    row.op_meta_json,
                    ct,
                    row.created_at,
                    zero_hex,
                    row.erase_cutoff_ms,
                    acct_key,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if inserted.is_some() {
            return Ok(AppendRowResult::Accepted);
        }

        // Resolve why the conditional insert did not land: erase, duplicate op_id, revoked device, or concurrent writer.
        let erased_at: Option<i64> = conn
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if erased_at.is_some_and(|t| t >= row.erase_cutoff_ms) {
            return Ok(AppendRowResult::TokenRevoked);
        }
        let pending: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                params![acct_key],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if pending > 0 {
            return Ok(AppendRowResult::EraseInProgress);
        }
        let dup = conn
            .query_row(
                "SELECT seq, link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND op_id = ?3",
                params![scope.app(), scope.account(), row.op_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if let Some((seq, link_str)) = dup {
            return Ok(AppendRowResult::Duplicate {
                server_seq: from_sql_u64(seq)?,
                link: decode_hash_hex(&link_str)?,
            });
        }

        let revoked: Option<i64> = conn
            .query_row(
                "SELECT revoked_seq FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NOT NULL",
                params![scope.app(), scope.account(), row.device.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if revoked.is_some() {
            return Ok(AppendRowResult::DeviceRevoked);
        }

        let head = Self::read_head_locked(&conn, scope)?;
        Ok(AppendRowResult::ChainMismatch { head })
    }

    async fn read_log_page(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<Vec<StoredLogRow>> {
        let conn = self.lock_conn()?;
        let limit_i64 = i64::try_from(limit).map_err(|_| ServerError::Corrupt)?;
        let mut stmt = conn
            .prepare(
                "SELECT seq, op, ciphertext FROM v2_log
                 WHERE app = ?1 AND account_id = ?2 AND seq > ?3 ORDER BY seq ASC LIMIT ?4",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![
                scope.app(),
                scope.account(),
                to_sql_i64(after)?,
                limit_i64,
            ])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut out = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            let seq = from_sql_u64(
                row.get::<_, i64>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            )?;
            let op_json = row
                .get::<_, String>(1)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let ct = row
                .get::<_, Option<Vec<u8>>>(2)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let op = decode_stored_op(&op_json, ct)?;
            out.push(StoredLogRow { seq, op });
        }
        Ok(out)
    }

    async fn load_erased_at(&self, scope: &Scope) -> Result<Option<i64>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| ServerError::Storage(e.to_string()))
    }

    async fn has_any_device(&self, scope: &Scope) -> Result<bool> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM v2_devices WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(count > 0)
    }

    async fn load_deployment_owner(&self) -> Result<Option<(String, String)>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(|e| ServerError::Storage(e.to_string()))
    }

    async fn load_or_create_jwt_secret(&self, candidate: &str, now_ms: i64) -> Result<String> {
        if candidate.len() < 32 {
            return Err(ServerError::Encoding(
                "candidate SYNC_JWT_SECRET must be at least 32 characters".to_owned(),
            ));
        }
        let conn = self.lock_conn()?;
        if let Some(existing) = conn
            .query_row(
                "SELECT jwt_secret FROM v2_deployment_secrets WHERE singleton = 1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            return Ok(existing);
        }
        conn.execute(
            "INSERT INTO v2_deployment_secrets (singleton, jwt_secret, created_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT (singleton) DO NOTHING",
            params![candidate, now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        conn.query_row(
            "SELECT jwt_secret FROM v2_deployment_secrets WHERE singleton = 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .map_err(|e| ServerError::Storage(e.to_string()))
    }

    async fn load_checkpoint_prefetch(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
    ) -> Result<CheckpointPrefetch> {
        let conn = self.lock_conn()?;
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let dev_row: Option<(Option<i64>, String, i64, i64, Option<String>)> = conn
            .query_row(
                "SELECT revoked_seq, sign_key, ck_counter, ck_seq, ck_body FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3",
                params![scope.app(), scope.account(), cp.device.as_str()],
                |r| {
                    Ok((
                        r.get::<_, Option<i64>>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let device = match dev_row {
            Some((rev, sk_hex, ck_counter, ck_seq, ck_body)) => Some(CheckpointDeviceState {
                revoked: rev.is_some(),
                sign_key: decode_hash_hex(&sk_hex)?,
                ck_counter: from_sql_u64(ck_counter)?,
                ck_seq: from_sql_u64(ck_seq)?,
                ck_body,
            }),
            None => None,
        };
        let head_seq_i64: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM v2_log WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let log_head_seq = from_sql_u64(head_seq_i64)?;
        let log_link_at_seq = if cp.server_seq == 0 {
            Some(ZERO_HASH)
        } else {
            conn.query_row(
                "SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                params![scope.app(), scope.account(), to_sql_i64(cp.server_seq)?],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
            .as_deref()
            .map(decode_hash_hex)
            .transpose()?
        };
        let roster_hash_at_seq = if cp.roster_seq == 0 {
            Some(ZERO_HASH)
        } else {
            conn.query_row(
                "SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3",
                params![scope.app(), scope.account(), to_sql_i64(cp.roster_seq)?],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?
            .as_deref()
            .map(decode_hash_hex)
            .transpose()?
        };
        Ok(CheckpointPrefetch {
            device,
            log_head_seq,
            log_link_at_seq,
            roster_hash_at_seq,
        })
    }

    async fn put_checkpoint(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
        body_json: &str,
        erase_cutoff_ms: i64,
        now_ms: i64,
    ) -> Result<PutCheckpointResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let counter_i64 = to_sql_i64(cp.counter)?;
        let seq_i64 = to_sql_i64(cp.server_seq)?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let changes = tx
            .execute(
                "UPDATE v2_devices SET ck_counter = ?4, ck_seq = ?5, ck_body = ?6, ck_at = ?7
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3
                   AND revoked_seq IS NULL AND ck_counter < ?4 AND ck_seq <= ?5
                   AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?8)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?9 AND window_start = 0)",
                params![
                    scope.app(),
                    scope.account(),
                    cp.device.as_str(),
                    counter_i64,
                    seq_i64,
                    body_json,
                    now_ms,
                    erase_cutoff_ms,
                    acct_key,
                ],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if changes > 0 {
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            return Ok(PutCheckpointResult::Updated);
        }
        let erased_at: Option<i64> = tx
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if erased_at.is_some_and(|t| t >= erase_cutoff_ms) {
            return Ok(PutCheckpointResult::TokenRevoked);
        }
        let pending: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                params![acct_key],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if pending > 0 {
            return Ok(PutCheckpointResult::EraseInProgress);
        }
        let now_row: Option<(i64, i64, Option<String>, Option<i64>)> = tx
            .query_row(
                "SELECT ck_counter, ck_seq, ck_body, revoked_seq FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3",
                params![scope.app(), scope.account(), cp.device.as_str()],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let sig_hex = data_encoding::HEXLOWER.encode(&cp.signature);
        if let Some((ck_counter, ck_seq, Some(ck_body), None)) = now_row {
            if from_sql_u64(ck_counter)? == cp.counter
                && serde_json::from_str::<serde_json::Value>(&ck_body)
                    .ok()
                    .and_then(|v| {
                        v.get("signature")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    })
                    .as_deref()
                    == Some(sig_hex.as_str())
            {
                return Ok(PutCheckpointResult::Idempotent {
                    floor: from_sql_u64(ck_seq)?,
                });
            }
        }
        Ok(PutCheckpointResult::Stale)
    }

    async fn list_checkpoints(&self, scope: &Scope) -> Result<Vec<StoredCheckpointRow>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT device, ck_seq, ck_body FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND ck_counter > 0 AND ck_body IS NOT NULL
                 ORDER BY device",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![scope.app(), scope.account()])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut out = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            let device = row
                .get::<_, String>(0)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let ck_seq = from_sql_u64(
                row.get::<_, i64>(1)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            )?;
            let raw = row
                .get::<_, String>(2)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let ck_body: serde_json::Value =
                serde_json::from_str(&raw).map_err(|e| ServerError::Encoding(e.to_string()))?;
            out.push(StoredCheckpointRow {
                device,
                ck_seq,
                ck_body,
            });
        }
        Ok(out)
    }

    async fn open_pair_slot(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        slot: &str,
        secret_hash: &Hash,
        now_ms: i64,
        expires_at: i64,
    ) -> Result<OpenPairSlotResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let secret_hex = encode_hash_hex(secret_hash);
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let dev_opt = caller.device.map(DeviceId::as_str);
        tx.execute(
            "DELETE FROM v2_pair_messages
             WHERE slot IN (SELECT slot FROM v2_pair_slots WHERE expires_at <= ?1)",
            params![now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_pair_slots WHERE expires_at <= ?1",
            params![now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let inserted: Option<String> = tx
            .query_row(
                "INSERT INTO v2_pair_slots (slot, app, account_id, secret_hash, created_at, expires_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6
                 WHERE NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?2 AND account_id = ?3 AND erased_at >= ?7)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?8 AND window_start = 0)
                   AND ((?9 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?2 AND account_id = ?3 AND device = ?9 AND revoked_seq IS NULL))
                     OR (?9 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?2 AND account_id = ?3)))
                 ON CONFLICT (slot) DO NOTHING RETURNING slot",
                params![
                    slot,
                    scope.app(),
                    scope.account(),
                    secret_hex,
                    now_ms,
                    expires_at,
                    caller.erase_cutoff_ms,
                    acct_key,
                    dev_opt,
                ],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if inserted.is_some() {
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            return Ok(OpenPairSlotResult::Opened { expires_at });
        }
        let erased_at: Option<i64> = tx
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if erased_at.is_some_and(|t| t >= caller.erase_cutoff_ms) {
            return Ok(OpenPairSlotResult::TokenRevoked);
        }
        let pending: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                params![acct_key],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if pending > 0 {
            return Ok(OpenPairSlotResult::EraseInProgress);
        }
        let dev_param = dev_opt.unwrap_or("");
        let (known, active): (i64, i64) = tx
            .query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0)
                 FROM v2_devices WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account(), dev_param],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if caller.device.is_some() && active == 0 {
            return Ok(OpenPairSlotResult::DeviceRevoked);
        }
        if caller.device.is_none() && known > 0 {
            return Ok(OpenPairSlotResult::DeviceTokenNeeded);
        }
        let existing: Option<(String, String, String, i64)> = tx
            .query_row(
                "SELECT app, account_id, secret_hash, expires_at FROM v2_pair_slots WHERE slot = ?1",
                params![slot],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if let Some((app, acct, sh, exp)) = existing {
            if app == scope.app() && acct == scope.account() && sh == secret_hex {
                return Ok(OpenPairSlotResult::AlreadyOpenSame { expires_at: exp });
            }
        }
        Ok(OpenPairSlotResult::Taken)
    }

    async fn get_pair_slot(&self, slot: &str) -> Result<Option<PairSlotRow>> {
        let conn = self.lock_conn()?;
        Self::read_pair_slot_locked(&conn, slot)
    }

    async fn post_pair_message(
        &self,
        input: PostPairMessageInput<'_>,
    ) -> Result<PostPairMessageResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let inserted: Option<i64> = tx
            .query_row(
                "INSERT INTO v2_pair_messages (slot, n, sender, kind, body, created_at)
                 SELECT s.slot, s.next_n, ?2, ?3, ?4, ?5 FROM v2_pair_slots s
                 WHERE s.slot = ?1 AND s.expires_at > ?5 AND s.next_n <= ?6
                   AND (?3 <> 'request' OR s.has_request = 0)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = s.app || '|' || s.account_id AND window_start = 0)
                   AND (?7 IS NULL OR NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = s.app AND account_id = s.account_id AND erased_at >= ?7))
                 RETURNING n",
                params![
                    input.slot,
                    input.role,
                    input.kind,
                    input.body,
                    input.now_ms,
                    to_sql_i64(input.max_messages)?,
                    input.approver_erase_cutoff_ms,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if let Some(n_i64) = inserted {
            tx.execute(
                "UPDATE v2_pair_slots
                 SET next_n = next_n + 1,
                     has_request = CASE WHEN ?2 = 'request' THEN 1 ELSE has_request END
                 WHERE slot = ?1",
                params![input.slot, input.kind],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            return Ok(PostPairMessageResult::Posted {
                n: from_sql_u64(n_i64)?,
            });
        }
        let slot_row = Self::read_pair_slot_locked(&tx, input.slot)?;
        if let Some(ref r) = slot_row {
            if let Some(cutoff) = input.approver_erase_cutoff_ms {
                let erased_at: Option<i64> = tx
                    .query_row(
                        "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                        params![r.app, r.account_id],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                if erased_at.is_some_and(|t| t >= cutoff) {
                    return Ok(PostPairMessageResult::TokenRevoked);
                }
            }
            let acct_key = format!("{}|{}", r.app, r.account_id);
            let pending: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM v2_throttle
                     WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                    params![acct_key],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if pending > 0 {
                return Ok(PostPairMessageResult::EraseInProgress);
            }
        }
        match slot_row {
            None => Ok(PostPairMessageResult::UnknownSlot),
            Some(r) if r.expires_at <= input.now_ms => Ok(PostPairMessageResult::Expired),
            Some(r) if input.kind == "request" && r.has_request => {
                Ok(PostPairMessageResult::RequestExists)
            }
            Some(_) => Ok(PostPairMessageResult::MailboxFull),
        }
    }

    async fn get_pair_slot_and_messages(
        &self,
        slot: &str,
        after: u64,
        limit: u64,
    ) -> Result<(Option<PairSlotRow>, Vec<PairMessageRow>)> {
        let conn = self.lock_conn()?;
        let slot_row = Self::read_pair_slot_locked(&conn, slot)?;
        let mut stmt = conn
            .prepare(
                "SELECT n, sender, kind, body FROM v2_pair_messages
                 WHERE slot = ?1 AND n > ?2 ORDER BY n ASC LIMIT ?3",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![slot, to_sql_i64(after)?, to_sql_i64(limit)?])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut msgs = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            msgs.push(PairMessageRow {
                n: from_sql_u64(
                    row.get::<_, i64>(0)
                        .map_err(|e| ServerError::Storage(e.to_string()))?,
                )?,
                sender: row
                    .get::<_, String>(1)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
                kind: row
                    .get::<_, String>(2)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
                body: row
                    .get::<_, String>(3)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            });
        }
        Ok((slot_row, msgs))
    }

    async fn shorten_pair_slot_expiry(&self, slot: &str, new_expires_at: i64) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE v2_pair_slots SET expires_at = ?2 WHERE slot = ?1 AND expires_at > ?2",
            params![slot, new_expires_at],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn delete_pair_slot(&self, slot: &str) -> Result<()> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_pair_messages WHERE slot = ?1",
            params![slot],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute("DELETE FROM v2_pair_slots WHERE slot = ?1", params![slot])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn record_recovery_failure(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
        let conn = self.lock_conn()?;
        let key = format!("{}|{}", scope.app(), scope.account());
        let strikes: i64 = conn
            .query_row(
                "INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until)
                 VALUES ('rec_lock', ?1, 0, ?2, 1, 0)
                 ON CONFLICT (scope, key, window_start)
                 DO UPDATE SET count = excluded.count, strikes = v2_throttle.strikes + 1, until = 0
                 RETURNING strikes",
                params![key, now_ms],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        from_sql_u64(strikes)
    }

    async fn store_recovery_challenge(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        created_at: i64,
        expires_at: i64,
    ) -> Result<Option<String>> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_recovery_tokens WHERE kind = ?1 AND expires_at <= ?2",
            params![kind, created_at],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        tx.execute(
            "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
             SELECT ?1, ?2, ?3, ?4, ?5, 0, ?6, ?7
             WHERE NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?8 AND window_start = 0)",
            params![
                challenge_hex,
                kind,
                scope.app(),
                scope.account(),
                lookup,
                created_at,
                expires_at,
                acct_key,
            ],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let webauthn: Option<String> = tx
            .query_row(
                "SELECT webauthn FROM v2_recovery WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(webauthn)
    }

    async fn consume_recovery_challenge(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        now_ms: i64,
    ) -> Result<Option<RecoveryChallengeConsumed>> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let expires_at: Option<i64> = tx
            .query_row(
                "DELETE FROM v2_recovery_tokens
                 WHERE id = ?1 AND kind = ?2 AND app = ?3 AND account_id = ?4
                   AND lookup = ?5 AND expires_at > ?6
                 RETURNING expires_at",
                params![
                    challenge_hex,
                    kind,
                    scope.app(),
                    scope.account(),
                    lookup,
                    now_ms,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let row = Self::read_recovery_row_locked(&tx, scope)?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match (expires_at, row) {
            (Some(exp), Some(r)) if r.state == "active" => Ok(Some(RecoveryChallengeConsumed {
                expires_at: exp,
                row: r,
            })),
            _ => Ok(None),
        }
    }

    async fn update_recovery_webauthn(&self, scope: &Scope, webauthn_json: &str) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE v2_recovery SET webauthn = ?3 WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account(), webauthn_json],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn store_recovery_session(
        &self,
        scope: &Scope,
        token_hash_hex: &str,
        generation: u64,
        now_ms: i64,
        expires_at: i64,
    ) -> Result<bool> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let key = format!("{}|{}", scope.app(), scope.account());
        tx.execute(
            "DELETE FROM v2_recovery_tokens WHERE kind = 'session' AND expires_at <= ?1",
            params![now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let inserted: Option<String> = tx
            .query_row(
                "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
                 SELECT ?1, 'session', ?2, ?3, '', ?4, ?5, ?6
                 WHERE NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?7 AND window_start = 0)
                   AND EXISTS (SELECT 1 FROM v2_recovery WHERE app = ?2 AND account_id = ?3 AND generation = ?4 AND state = 'active')
                 RETURNING id",
                params![
                    token_hash_hex,
                    scope.app(),
                    scope.account(),
                    to_sql_i64(generation)?,
                    now_ms,
                    expires_at,
                    key,
                ],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if inserted.is_none() {
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            return Ok(false);
        }
        tx.execute(
            "DELETE FROM v2_throttle WHERE scope = 'rec_lock' AND key = ?1",
            params![key],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(true)
    }

    async fn lookup_recovery_session(
        &self,
        app: &str,
        token_hash_hex: &str,
        now_ms: i64,
    ) -> Result<Option<RecoverySessionRow>> {
        let conn = self.lock_conn()?;
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT account_id, generation FROM v2_recovery_tokens
                 WHERE id = ?1 AND kind = 'session' AND app = ?2 AND expires_at > ?3",
                params![token_hash_hex, app, now_ms],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match row {
            Some((account_id, generation)) => Ok(Some(RecoverySessionRow {
                account_id,
                generation: from_sql_u64(generation)?,
            })),
            None => Ok(None),
        }
    }

    async fn load_recovery_bundle(&self, scope: &Scope) -> Result<RecoveryBundleData> {
        let conn = self.lock_conn()?;
        let row = Self::read_recovery_row_locked(&conn, scope)?;
        let limit = i64::try_from(MAX_ROSTER_ENTRIES).map_err(|_| ServerError::Corrupt)?;
        let mut stmt = conn
            .prepare(
                "SELECT entry FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq ASC LIMIT ?3",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut rows = stmt
            .query(params![scope.app(), scope.account(), limit])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut roster_entries = Vec::new();
        while let Some(r) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
            roster_entries.push(
                r.get::<_, String>(0)
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
            );
        }
        Ok(RecoveryBundleData {
            row,
            roster_entries,
        })
    }

    async fn load_recovery_row(&self, scope: &Scope) -> Result<Option<RecoveryRow>> {
        let conn = self.lock_conn()?;
        Self::read_recovery_row_locked(&conn, scope)
    }

    async fn claim_recovery_enroll(
        &self,
        scope: &Scope,
        generation: u64,
        now_ms: i64,
    ) -> Result<bool> {
        let conn = self.lock_conn()?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let claimed: Option<i64> = conn
            .query_row(
                "UPDATE v2_recovery SET state = 'claimed', claimed_at = ?3
                 WHERE app = ?1 AND account_id = ?2 AND generation = ?4 AND state = 'active'
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?5 AND window_start = 0)
                 RETURNING generation",
                params![
                    scope.app(),
                    scope.account(),
                    now_ms,
                    to_sql_i64(generation)?,
                    acct_key,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(claimed.is_some())
    }

    async fn release_recovery_enroll(
        &self,
        scope: &Scope,
        generation: u64,
        claimed_at: i64,
    ) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE v2_recovery SET state = 'active', claimed_at = NULL
             WHERE app = ?1 AND account_id = ?2 AND generation = ?3
               AND state = 'claimed' AND claimed_at = ?4",
            params![
                scope.app(),
                scope.account(),
                to_sql_i64(generation)?,
                claimed_at,
            ],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn complete_recovery_enroll(
        &self,
        scope: &Scope,
        input: CompleteRecoveryEnrollInput<'_>,
    ) -> Result<u64> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let verifier_hex = encode_hash_hex(input.new_verifier);
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let gen_i64: Option<i64> = tx
            .query_row(
                "UPDATE v2_recovery
                 SET verifier = ?3, generation = generation + 1, state = 'active',
                     claimed_at = NULL, statements = ?4, updated_at = ?5
                 WHERE app = ?1 AND account_id = ?2 AND generation = ?6 AND state = 'claimed'
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?7 AND window_start = 0)
                 RETURNING generation",
                params![
                    scope.app(),
                    scope.account(),
                    verifier_hex,
                    input.statements_json,
                    input.now_ms,
                    to_sql_i64(input.generation)?,
                    acct_key,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_recovery_tokens WHERE id = ?1",
            params![input.session_token_hash],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        match gen_i64 {
            Some(g) => from_sql_u64(g),
            None => Ok(input.generation.saturating_add(1)),
        }
    }

    async fn register_recovery(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        input: RegisterRecoveryInput<'_>,
    ) -> Result<RegisterRecoveryResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let verifier_hex = encode_hash_hex(input.verifier);
        let replace_flag: i64 = if input.replace_webauthn { 1 } else { 0 };
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let dev_opt = caller.device.map(DeviceId::as_str);
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let gen_i64: Option<i64> = tx
            .query_row(
                "INSERT INTO v2_recovery (app, account_id, verifier, generation, state, meta, webauthn, updated_at)
                 SELECT ?1, ?2, ?3, ?4, 'active', ?5, ?6, ?7
                 WHERE NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?9)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?10 AND window_start = 0)
                   AND ((?11 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?11 AND revoked_seq IS NULL))
                     OR (?11 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2)))
                   AND ?4 <= COALESCE((SELECT generation FROM v2_recovery WHERE app = ?1 AND account_id = ?2), 0) + ?12
                 ON CONFLICT (app, account_id) DO UPDATE SET
                   verifier = excluded.verifier,
                   generation = excluded.generation,
                   state = 'active',
                   claimed_at = NULL,
                   meta = excluded.meta,
                   webauthn = CASE WHEN ?8 = 1 THEN excluded.webauthn ELSE v2_recovery.webauthn END,
                   updated_at = excluded.updated_at
                 WHERE excluded.generation >= v2_recovery.generation
                 RETURNING generation",
                params![
                    scope.app(),
                    scope.account(),
                    verifier_hex,
                    to_sql_i64(input.generation)?,
                    input.meta_json,
                    input.webauthn_json,
                    input.now_ms,
                    replace_flag,
                    caller.erase_cutoff_ms,
                    acct_key,
                    dev_opt,
                    to_sql_i64(input.max_step)?,
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if let Some(g) = gen_i64 {
            tx.commit()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            return Ok(RegisterRecoveryResult::Registered {
                generation: from_sql_u64(g)?,
            });
        }

        let erased_at: Option<i64> = tx
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if erased_at.is_some_and(|t| t >= caller.erase_cutoff_ms) {
            return Ok(RegisterRecoveryResult::TokenRevoked);
        }
        let pending: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                params![acct_key],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if pending > 0 {
            return Ok(RegisterRecoveryResult::EraseInProgress);
        }
        let dev_param = dev_opt.unwrap_or("");
        let (known, active): (i64, i64) = tx
            .query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0)
                 FROM v2_devices WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account(), dev_param],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if caller.device.is_some() && active == 0 {
            return Ok(RegisterRecoveryResult::DeviceRevoked);
        }
        if caller.device.is_none() && known > 0 {
            return Ok(RegisterRecoveryResult::DeviceTokenNeeded);
        }
        let held: Option<i64> = tx
            .query_row(
                "SELECT generation FROM v2_recovery WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let held_gen = match held {
            Some(g) => from_sql_u64(g)?,
            None => 0,
        };
        if input.generation > held_gen.saturating_add(input.max_step) {
            return Ok(RegisterRecoveryResult::GenerationTooHigh);
        }
        Ok(RegisterRecoveryResult::GenerationRegressed)
    }

    async fn load_erase_state(&self, scope: &Scope) -> Result<EraseState> {
        let conn = self.lock_conn()?;
        let erased_at: Option<i64> = conn
            .query_row(
                "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let pending: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
                params![acct_key],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(EraseState {
            erased_at,
            erase_pending: pending > 0,
        })
    }

    async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "INSERT INTO erased_accounts (app, account_id, erased_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (app, account_id) DO UPDATE SET erased_at = MAX(erased_at, excluded.erased_at)",
            params![scope.app(), scope.account(), now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let erase_gen_i64: i64 = tx
            .query_row(
                "INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until)
                 VALUES ('erase_pending', ?1, 0, ?2, 1, 0)
                 ON CONFLICT (scope, key, window_start)
                 DO UPDATE SET count = MAX(count, excluded.count), strikes = v2_throttle.strikes + 1
                 RETURNING strikes",
                params![acct_key, now_ms],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        from_sql_u64(erase_gen_i64)
    }

    async fn delete_account_rows(&self, scope: &Scope) -> Result<EraseDbCounts> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let records = tx
            .execute(
                "DELETE FROM records WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let zones = tx
            .execute(
                "DELETE FROM zones WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM rate_limits WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        for sql in [
            "DELETE FROM v2_files WHERE app = ?1 AND account_id = ?2",
            "DELETE FROM v2_file_usage WHERE app = ?1 AND account_id = ?2",
            "DELETE FROM v2_file_tombstones WHERE app = ?1 AND account_id = ?2",
        ] {
            tx.execute(sql, params![scope.app(), scope.account()])
                .map_err(|e| ServerError::Storage(e.to_string()))?;
        }
        let log_ops = tx
            .execute(
                "DELETE FROM v2_log WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_roster WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_devices WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_pair_messages
             WHERE slot IN (SELECT slot FROM v2_pair_slots WHERE app = ?1 AND account_id = ?2)",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_pair_slots WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_recovery WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_recovery_tokens WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let acct_prefix = format!("{acct_key}|");
        tx.execute(
            "DELETE FROM v2_throttle
             WHERE scope <> 'erase_pending'
               AND (key = ?1 OR substr(key, 1, length(?2)) = ?2)",
            params![acct_key, acct_prefix],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;

        // Policy invariant: `v2_deployment_owner` is intentionally NOT deleted on API erase,
        // and `erase_pending` is cleared only after the post-DB blob sweep succeeds.
        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(EraseDbCounts {
            records: u64::try_from(records).unwrap_or(0),
            zones: u64::try_from(zones).unwrap_or(0),
            log_ops: u64::try_from(log_ops).unwrap_or(0),
        })
    }

    async fn clear_erase_pending(&self, scope: &Scope, erase_gen: u64) -> Result<()> {
        let conn = self.lock_conn()?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        conn.execute(
            "DELETE FROM v2_throttle
             WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0 AND strikes = ?2",
            params![acct_key, to_sql_i64(erase_gen)?],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(())
    }

    async fn prune_housekeeping(
        &self,
        now_ms: i64,
        erase_marker_ttl_ms: i64,
    ) -> Result<PruneReport> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let hour_cutoff = now_ms.saturating_sub(3_600_000);
        let day_cutoff = now_ms.saturating_sub(86_400_000);
        let erase_cutoff = now_ms.saturating_sub(erase_marker_ttl_ms);

        let rate_windows = tx
            .execute(
                "DELETE FROM rate_limits WHERE window_start < ?1",
                params![hour_cutoff],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let erase_markers = tx
            .execute(
                "DELETE FROM erased_accounts WHERE erased_at < ?1",
                params![erase_cutoff],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        tx.execute(
            "DELETE FROM v2_pair_messages
             WHERE slot IN (SELECT slot FROM v2_pair_slots WHERE expires_at < ?1)",
            params![now_ms],
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
        let pair_slots = tx
            .execute(
                "DELETE FROM v2_pair_slots WHERE expires_at < ?1",
                params![now_ms],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let recovery_tokens = tx
            .execute(
                "DELETE FROM v2_recovery_tokens WHERE expires_at < ?1",
                params![now_ms],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let throttle_rows = tx
            .execute(
                "DELETE FROM v2_throttle
                 WHERE (scope NOT IN ('rec_lock', 'erase_pending') AND window_start < ?1)
                    OR (scope = 'rec_lock' AND count < ?2 AND until < ?1)",
                params![hour_cutoff, day_cutoff],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(PruneReport {
            rate_windows: u64::try_from(rate_windows).unwrap_or(0),
            erase_markers: u64::try_from(erase_markers).unwrap_or(0),
            pair_slots: u64::try_from(pair_slots).unwrap_or(0),
            recovery_tokens: u64::try_from(recovery_tokens).unwrap_or(0),
            throttle_rows: u64::try_from(throttle_rows).unwrap_or(0),
        })
    }

    async fn charge_rate_limit(&self, scope: &Scope, window_start: i64, cost: u64) -> Result<u64> {
        let conn = self.lock_conn()?;
        let count: i64 = conn
            .query_row(
                "INSERT INTO rate_limits (app, account_id, window_start, count)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (app, account_id, window_start) DO UPDATE SET count = count + excluded.count
                 RETURNING count",
                params![scope.app(), scope.account(), window_start, to_sql_i64(cost)?],
                |r| r.get(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        from_sql_u64(count)
    }

    async fn prepare_zone(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        max_zones: u64,
        now_ms: i64,
    ) -> Result<PrepareZoneResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if let Some(reason) = check_caller_guard_tx(&tx, scope, caller)? {
            return Ok(match reason {
                CallerGuardRefusal::TokenRevoked => PrepareZoneResult::TokenRevoked,
                CallerGuardRefusal::EraseInProgress => PrepareZoneResult::EraseInProgress,
                CallerGuardRefusal::DeviceRevoked => PrepareZoneResult::DeviceRevoked,
                CallerGuardRefusal::DeviceTokenNeeded => PrepareZoneResult::DeviceTokenNeeded,
            });
        }

        let changed = tx
            .execute(
                "INSERT OR IGNORE INTO zones (app, account_id, zone, last_seq, floor_seq, created_at)
                 SELECT ?1, ?2, ?3, 0, 0, ?4
                 WHERE (SELECT COUNT(*) FROM zones WHERE app = ?1 AND account_id = ?2) < ?5",
                params![
                    scope.app(),
                    scope.account(),
                    zone,
                    now_ms,
                    to_sql_i64(max_zones)?,
                ],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        let present: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
                params![scope.app(), scope.account(), zone],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if present.is_none() {
            Ok(PrepareZoneResult::ZoneLimit)
        } else if changed > 0 {
            Ok(PrepareZoneResult::Created)
        } else {
            Ok(PrepareZoneResult::AlreadyExists)
        }
    }

    async fn fetch_zone_changes(
        &self,
        scope: &Scope,
        zone: &str,
        since: u64,
        limit: usize,
    ) -> Result<Option<(ZoneInfo, Vec<StoredV1Record>)>> {
        let conn = self.lock_conn()?;
        let Some(info) = load_zone_info_conn(&conn, scope, zone)? else {
            return Ok(None);
        };
        let limit_i64 = to_sql_i64(u64::try_from(limit).map_err(|_| ServerError::Corrupt)?)?;
        let mut stmt = conn
            .prepare(
                "SELECT name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, compacted_at
                 FROM records
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3 AND seq > ?4
                 ORDER BY seq ASC LIMIT ?5",
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mapped = stmt
            .query_map(
                params![
                    scope.app(),
                    scope.account(),
                    zone,
                    to_sql_i64(since)?,
                    limit_i64,
                ],
                decode_v1_record_row,
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut out = Vec::new();
        for item in mapped {
            out.push(item.map_err(|e| ServerError::Storage(e.to_string()))??);
        }
        Ok(Some((info, out)))
    }

    async fn fetch_zone_record(
        &self,
        scope: &Scope,
        zone: &str,
        name: &str,
    ) -> Result<Option<(ZoneInfo, Option<StoredV1Record>)>> {
        let conn = self.lock_conn()?;
        let Some(info) = load_zone_info_conn(&conn, scope, zone)? else {
            return Ok(None);
        };
        let row = conn
            .query_row(
                "SELECT name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, compacted_at
                 FROM records
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3 AND name = ?4",
                params![scope.app(), scope.account(), zone, name],
                decode_v1_record_row,
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let record = match row {
            Some(r) => Some(r?),
            None => None,
        };
        Ok(Some((info, record)))
    }

    async fn load_zone_save_prefetch(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<ZoneSavePrefetch> {
        let conn = self.lock_conn()?;
        let info = load_zone_info_conn(&conn, scope, zone)?;
        let used_raw: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(size_bytes), 0) FROM records WHERE app = ?1 AND account_id = ?2",
                params![scope.app(), scope.account()],
                |r| r.get(0),
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let used_bytes = from_sql_u64(used_raw)?;
        let existing = load_v1_records_by_names_conn(&conn, scope, zone, names)?;
        Ok(ZoneSavePrefetch {
            zone: info,
            used_bytes,
            existing,
        })
    }

    async fn commit_zone_writes(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        writes: &[PendingZoneWrite],
        now_ms: i64,
    ) -> Result<ZoneCommitResult> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if let Some(reason) = check_caller_guard_tx(&tx, scope, caller)? {
            return Ok(match reason {
                CallerGuardRefusal::TokenRevoked => ZoneCommitResult::TokenRevoked,
                CallerGuardRefusal::EraseInProgress => ZoneCommitResult::EraseInProgress,
                CallerGuardRefusal::DeviceRevoked => ZoneCommitResult::DeviceRevoked,
                CallerGuardRefusal::DeviceTokenNeeded => ZoneCommitResult::DeviceTokenNeeded,
            });
        }

        let zone_exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
                params![scope.app(), scope.account(), zone],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        if zone_exists.is_none() {
            return Ok(ZoneCommitResult::ZoneMissing);
        }

        let mut outcomes = Vec::with_capacity(writes.len());
        for (idx, w) in writes.iter().enumerate() {
            let offset = to_sql_i64(
                u64::try_from(idx.saturating_add(1)).map_err(|_| ServerError::Corrupt)?,
            )?;
            let size_i64 = to_sql_i64(w.size_bytes)?;
            let enc_slice = w.enc.as_deref();
            let r2_ref = w.r2_key.as_deref();

            let row_opt: Option<(i64, i64)> = match w.policy {
                ZoneSavePolicy::Overwrite => tx
                    .query_row(
                        "INSERT INTO records (app, account_id, zone, name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, (SELECT last_seq FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3) + ?12, 1, ?6, ?7, ?8, ?9, ?10, ?11)
                         ON CONFLICT (app, account_id, zone, name) DO UPDATE SET
                           type = excluded.type, seq = excluded.seq, version = records.version + 1,
                           updated_at = excluded.updated_at, deleted_at = excluded.deleted_at, enc = excluded.enc,
                           r2_key = excluded.r2_key, size_bytes = excluded.size_bytes, compacted_at = NULL
                         RETURNING version, seq",
                        params![
                            scope.app(),
                            scope.account(),
                            zone,
                            w.name,
                            w.record_type,
                            w.updated_at,
                            w.deleted_at,
                            enc_slice,
                            r2_ref,
                            size_i64,
                            now_ms,
                            offset,
                        ],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| ServerError::Storage(e.to_string()))?,
                ZoneSavePolicy::IfServerUnchanged => match w.expected_version {
                    None => tx
                        .query_row(
                            "INSERT INTO records (app, account_id, zone, name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, (SELECT last_seq FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3) + ?12, 1, ?6, ?7, ?8, ?9, ?10, ?11)
                             ON CONFLICT (app, account_id, zone, name) DO NOTHING
                             RETURNING version, seq",
                            params![
                                scope.app(),
                                scope.account(),
                                zone,
                                w.name,
                                w.record_type,
                                w.updated_at,
                                w.deleted_at,
                                enc_slice,
                                r2_ref,
                                size_i64,
                                now_ms,
                                offset,
                            ],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()
                        .map_err(|e| ServerError::Storage(e.to_string()))?,
                    Some(exp) => tx
                        .query_row(
                            "UPDATE records SET type = ?5,
                               seq = (SELECT last_seq FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3) + ?12,
                               version = version + 1, updated_at = ?6, deleted_at = ?7,
                               enc = ?8, r2_key = ?9, size_bytes = ?10, compacted_at = NULL
                             WHERE app = ?1 AND account_id = ?2 AND zone = ?3 AND name = ?4 AND version = ?11
                             RETURNING version, seq",
                            params![
                                scope.app(),
                                scope.account(),
                                zone,
                                w.name,
                                w.record_type,
                                w.updated_at,
                                w.deleted_at,
                                enc_slice,
                                r2_ref,
                                size_i64,
                                to_sql_i64(exp)?,
                                offset,
                            ],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()
                        .map_err(|e| ServerError::Storage(e.to_string()))?,
                },
            };

            match row_opt {
                Some((ver, seq)) => outcomes.push(ZoneWriteOutcome::Saved {
                    version: from_sql_u64(ver)?,
                    seq: from_sql_u64(seq)?,
                }),
                None => outcomes.push(ZoneWriteOutcome::Lost),
            }
        }

        if !writes.is_empty() {
            let bump = to_sql_i64(u64::try_from(writes.len()).map_err(|_| ServerError::Corrupt)?)?;
            tx.execute(
                "UPDATE zones SET last_seq = last_seq + ?4 WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
                params![scope.app(), scope.account(), zone, bump],
            )
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        }

        tx.commit()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(ZoneCommitResult::Committed(outcomes))
    }

    async fn load_zone_records_by_names(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<BTreeMap<String, StoredV1Record>> {
        let conn = self.lock_conn()?;
        load_v1_records_by_names_conn(&conn, scope, zone, names)
    }
}

enum CallerGuardRefusal {
    TokenRevoked,
    EraseInProgress,
    DeviceRevoked,
    DeviceTokenNeeded,
}

fn check_caller_guard_tx(
    tx: &Connection,
    scope: &Scope,
    caller: CallerGuard<'_>,
) -> Result<Option<CallerGuardRefusal>> {
    let erased_at: Option<i64> = tx
        .query_row(
            "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
            params![scope.app(), scope.account()],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    if erased_at.is_some_and(|t| t >= caller.erase_cutoff_ms) {
        return Ok(Some(CallerGuardRefusal::TokenRevoked));
    }
    let acct_key = format!("{}|{}", scope.app(), scope.account());
    let pending: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
            params![acct_key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    if pending.is_some() {
        return Ok(Some(CallerGuardRefusal::EraseInProgress));
    }
    // `v2_devices` is trusted only because every row is written alongside a verified
    // `v2_roster` entry in the same atomic transaction.
    match caller.device {
        Some(dev) => {
            let active: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM v2_devices
                     WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NULL",
                    params![scope.app(), scope.account(), dev.as_str()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if active.is_none() {
                return Ok(Some(CallerGuardRefusal::DeviceRevoked));
            }
        }
        None => {
            let any_dev: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 LIMIT 1",
                    params![scope.app(), scope.account()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if any_dev.is_some() {
                return Ok(Some(CallerGuardRefusal::DeviceTokenNeeded));
            }
        }
    }
    Ok(None)
}

fn load_zone_info_conn(conn: &Connection, scope: &Scope, zone: &str) -> Result<Option<ZoneInfo>> {
    let row: Option<(i64, i64)> = conn
        .query_row(
            "SELECT last_seq, floor_seq FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
            params![scope.app(), scope.account(), zone],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    match row {
        Some((last_seq, floor_seq)) => Ok(Some(ZoneInfo {
            last_seq: from_sql_u64(last_seq)?,
            floor_seq: from_sql_u64(floor_seq)?,
        })),
        None => Ok(None),
    }
}

fn decode_v1_record_row(r: &Row<'_>) -> rightkit_db::rusqlite::Result<Result<StoredV1Record>> {
    let name: String = r.get(0)?;
    let record_type: String = r.get(1)?;
    let seq_raw: i64 = r.get(2)?;
    let ver_raw: i64 = r.get(3)?;
    let updated_at: i64 = r.get(4)?;
    let deleted_at: Option<i64> = r.get(5)?;
    let enc: Option<Vec<u8>> = r.get(6)?;
    let r2_key: Option<String> = r.get(7)?;
    let size_raw: i64 = r.get(8)?;
    let compacted_at: Option<i64> = r.get(9)?;
    Ok((|| {
        Ok(StoredV1Record {
            name,
            record_type,
            seq: from_sql_u64(seq_raw)?,
            version: from_sql_u64(ver_raw)?,
            updated_at,
            deleted_at,
            enc,
            r2_key,
            size_bytes: from_sql_u64(size_raw)?,
            compacted_at,
        })
    })())
}

fn load_v1_records_by_names_conn(
    conn: &Connection,
    scope: &Scope,
    zone: &str,
    names: &[String],
) -> Result<BTreeMap<String, StoredV1Record>> {
    if names.is_empty() {
        return Ok(BTreeMap::new());
    }
    let names_json =
        serde_json::to_string(names).map_err(|e| ServerError::Encoding(e.to_string()))?;
    let mut stmt = conn
        .prepare(
            "SELECT name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, compacted_at
             FROM records
             WHERE app = ?1 AND account_id = ?2 AND zone = ?3
               AND name IN (SELECT value FROM json_each(?4))",
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    let mapped = stmt
        .query_map(
            params![scope.app(), scope.account(), zone, names_json],
            decode_v1_record_row,
        )
        .map_err(|e| ServerError::Storage(e.to_string()))?;
    let mut out = BTreeMap::new();
    for item in mapped {
        let rec = item.map_err(|e| ServerError::Storage(e.to_string()))??;
        out.insert(rec.name.clone(), rec);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::service::{block_on, LogOutcome, ServiceConfig, SyncService};
    use rightkit_vault_sync::{DeviceKeys, OpDraft, OpKind, PushItem, RosterEntry, SignedOp};

    #[test]
    fn sqlite_store_round_trips_push_duplicate_race_and_pull(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = SqliteSyncStore::open_in_memory()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let dev = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &dev);
        store.seed_roster_entry(&scope, &root, 1_700_000_000_000)?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let svc = SyncService::new(
            store,
            ServiceConfig::new("secret-0123456789abcdef0123456789", apps),
        );

        let op1 = SignedOp::create(
            &dev,
            OpDraft {
                account: "alice",
                counter: 1,
                collection: "vault",
                item: "i1",
                parents: Vec::new(),
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: b"sqlite-ciphertext".to_vec(),
            },
        )?;
        let op_racer = SignedOp::create(
            &dev,
            OpDraft {
                account: "alice",
                counter: 2,
                collection: "vault",
                item: "i2",
                parents: Vec::new(),
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: b"racer-ciphertext".to_vec(),
            },
        )?;

        // Two competing pushes proposing seq=1 with the same prev=ZERO_HASH:
        // first wins Accepted; second hits SQL conditional-insert conflict -> ChainMismatch.
        let res1 = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op1.clone(),
            }],
            1_700_000_000_000,
        ))?;
        assert!(matches!(
            res1.outcomes.first(),
            Some(LogOutcome::Accepted { server_seq: 1, .. })
        ));

        let res2 = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op_racer.clone(),
            }],
            1_700_000_000_001,
        ))?;
        assert!(matches!(
            res2.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: false,
                code: "chain_mismatch",
                ..
            })
        ));
        assert_eq!(res2.head_seq, 1);

        // Direct conditional-insert conflict on SQLite store itself (simulating true TOCTOU race):
        let race_row = NewLogRow {
            seq: 1,
            op_id: op_racer.op_id.clone(),
            link: [9u8; 32],
            prev_link: ZERO_HASH,
            device: dev.id().clone(),
            size_bytes: op_racer.ciphertext.len() as u64,
            bytes_cum: op_racer.ciphertext.len() as u64,
            op_meta_json: crate::store::encode_stored_op_meta(&op_racer)?,
            ciphertext: op_racer.ciphertext.clone(),
            created_at: 1_700_000_000_002,
            erase_cutoff_ms: 1_700_000_000_000,
        };
        let direct_race = block_on(svc.store().append_log_row(&scope, &race_row))?;
        assert!(matches!(
            direct_race,
            AppendRowResult::ChainMismatch { head } if head.seq == 1 && head.link == res1.head_link
        ));

        let page = block_on(svc.pull_log(&scope, 0, 50, Some(dev.id())))?;
        assert_eq!(page.ops.len(), 1);
        assert_eq!(page.ops.first().map(|o| &o.op), Some(&op1));
        assert_eq!(page.head_seq, 1);
        assert!(!page.more);
        Ok(())
    }

    #[test]
    fn sqlite_batched_admission_and_v2_devices_revocation_parity(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::auth::mint_test_jwt;
        use crate::service::HttpRequest;

        const SECRET: &str = "sqlite-test-secret-0123456789abcdef";
        const NOW_S: i64 = 1_700_000_000;
        const NOW_MS: i64 = NOW_S * 1000;

        let store = SqliteSyncStore::open_in_memory()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &d1), NOW_MS)?;
        // Enroll d2 directly in v2_devices via a roster entry, then revoke ONLY in v2_devices
        // (without adding a v2_roster revoke row) to prove push/pull/admission trust v2_devices.
        let mut enroll_d2 = RosterEntry::bootstrap("alice", &d2);
        enroll_d2.seq = 2;
        store.seed_roster_entry(&scope, &enroll_d2, NOW_MS)?;
        store.revoke_device_row(&scope, d2.id(), 3, NOW_MS)?;
        store.seed_floor(&scope, d1.id(), 0)?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.single_owner = true;
        let svc = SyncService::new(store, cfg);

        let mint = |account: &str, dev: Option<&DeviceId>, iat: i64| -> Result<String> {
            let mut claims = serde_json::json!({
                "sub": account,
                "app": "ward",
                "aud": "rightkit-sync",
                "scp": "sync",
                "iat": iat,
                "exp": iat + 3600,
            });
            if let Some(d) = dev {
                if let Some(obj) = claims.as_object_mut() {
                    obj.insert("dev".to_owned(), serde_json::json!(d.as_str()));
                }
            }
            Ok(format!("Bearer {}", mint_test_jwt(SECRET, &claims)?))
        };

        // 1. Single-owner unclaimed -> 403 deployment_unclaimed.
        let d1_auth = mint("alice", Some(d1.id()), NOW_S)?;
        let unclaimed = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(d1_auth.clone()),
            body: b"{}".to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(unclaimed.status, 403);

        // 2. Claim deployment for ("ward", "alice"); bob gets 403 owner_mismatch.
        svc.store()
            .seed_deployment_owner("ward", "alice", d1.id(), NOW_MS)?;
        let bob_auth = mint("bob", None, NOW_S)?;
        let wrong_owner = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(bob_auth),
            body: b"{}".to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(wrong_owner.status, 403);

        // 3. Device-less token refused with 401 device_token_needed once v2_devices has rows.
        let deviceless = mint("alice", None, NOW_S)?;
        let need_dev = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(deviceless),
            body: b"{}".to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(need_dev.status, 401);

        // 4. Device revoked ONLY in v2_devices is refused on admission (401 device_revoked),
        //    on push (permanent device_revoked outcome), AND on pull (409 device_revoked).
        let d2_auth = mint("alice", Some(d2.id()), NOW_S)?;
        let d2_admit = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(d2_auth),
            body: b"{}".to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(d2_admit.status, 401);
        let d2_err: serde_json::Value = serde_json::from_slice(&d2_admit.body)?;
        assert_eq!(
            d2_err.pointer("/error/code"),
            Some(&serde_json::json!("device_revoked"))
        );

        let d2_op = SignedOp::create(
            &d2,
            OpDraft {
                account: "alice",
                counter: 1,
                collection: "vault",
                item: "i-rev",
                parents: Vec::new(),
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 2,
                ciphertext: b"revoked-op".to_vec(),
            },
        )?;
        let d2_push = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: d2_op,
            }],
            NOW_MS,
        ))?;
        assert!(matches!(
            d2_push.outcomes.first(),
            Some(LogOutcome::Rejected {
                permanent: true,
                code: "device_revoked",
                ..
            })
        ));

        let d2_pull = block_on(svc.pull_log(&scope, 0, 10, Some(d2.id())));
        assert!(matches!(
            d2_pull,
            Err(ServerError::Refused {
                status: 409,
                code: "device_revoked",
                ..
            })
        ));

        // 5. Erased account marker in SQLite refuses tokens with iat * 1000 <= erased_at.
        svc.store().seed_erased_at(&scope, NOW_MS)?;
        let erased_push = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            query: None,
            authorization: Some(d1_auth),
            body: b"{}".to_vec(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(erased_push.status, 401);
        let erased_err: serde_json::Value = serde_json::from_slice(&erased_push.body)?;
        assert_eq!(
            erased_err.pointer("/error/code"),
            Some(&serde_json::json!("token_revoked"))
        );
        Ok(())
    }

    #[test]
    fn sqlite_toctou_append_rejects_device_revoked_after_snapshot(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        const NOW_MS: i64 = 1_700_000_000_000;

        let store = SqliteSyncStore::open_in_memory()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let dev = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &dev), NOW_MS)?;

        // 1. Snapshot observes the device as active at head seq 0.
        let snap = block_on(store.load_log_snapshot(&scope, &[]))?;
        assert_eq!(snap.head.seq, 0);
        assert_eq!(snap.devices.get(dev.id()).map(|d| d.revoked), Some(false));

        let op = SignedOp::create(
            &dev,
            OpDraft {
                account: "alice",
                counter: 1,
                collection: "vault",
                item: "toctou-item",
                parents: Vec::new(),
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: b"toctou-ciphertext".to_vec(),
            },
        )?;
        let row = NewLogRow {
            seq: 1,
            op_id: op.op_id.clone(),
            link: rightkit_vault_sync::chain_link(&ZERO_HASH, 1, &op.envelope_hash()),
            prev_link: ZERO_HASH,
            device: dev.id().clone(),
            size_bytes: u64::try_from(op.ciphertext.len())?,
            bytes_cum: u64::try_from(op.ciphertext.len())?,
            op_meta_json: crate::store::encode_stored_op_meta(&op)?,
            ciphertext: op.ciphertext.clone(),
            created_at: NOW_MS + 2,
            erase_cutoff_ms: NOW_MS,
        };

        // 2. Concurrent revocation lands in `v2_devices` AFTER `load_log_snapshot` and BEFORE `append_log_row`.
        store.revoke_device_row(&scope, dev.id(), 2, NOW_MS + 1)?;

        // 3. Atomic SQL guard (`EXISTS (... AND revoked_seq IS NULL)`) refuses the append and persists 0 rows.
        let res = block_on(store.append_log_row(&scope, &row))?;
        assert_eq!(res, AppendRowResult::DeviceRevoked);

        let head = block_on(store.load_log_head(&scope))?;
        assert_eq!(head.seq, 0);
        let page = block_on(store.read_log_page(&scope, 0, 10))?;
        assert!(page.is_empty());
        Ok(())
    }

    #[test]
    fn sqlite_slice1_owner_claim_roster_device_session_and_rate_limits_parity(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::service::{HttpRequest, RATE_WINDOW_MS};
        use data_encoding::HEXLOWER;
        use rightkit_vault_sync::{sign_session, PairingProof, SessionChallenge};

        const SECRET: &str = "sqlite-slice1-jwt-secret-0123456789abcdef";
        const CLAIM_SECRET: &str = "sqlite-slice1-claim-secret-0123456789abcdef";
        const NOW_MS: i64 = 1_700_000_000_000;
        const ORIGIN: &str = "https://sqlite.example.com";

        let store = SqliteSyncStore::open_in_memory()?;
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.single_owner = true;
        cfg.recovery_app = Some("ward".to_owned());
        cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
        cfg.rate_limit_per_minute = 5;
        let svc = SyncService::new(store, cfg);

        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);

        // 1. Atomic SQLite owner claim: writes v2_deployment_owner + v2_roster + v2_devices.
        let claim = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.5".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(claim.status, 201);
        let claim_json: serde_json::Value = serde_json::from_slice(&claim.body)?;
        let d1_tok = claim_json
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing token")?
            .to_owned();

        // Second claim refused with 409 deployment_already_claimed.
        let claim2 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.5".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "app": "ward", "entry": root }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(claim2.status, 409);

        // 2. Atomic SQLite roster enrol of d2 + idempotent retry + GET pagination.
        let mut enroll_d2 = RosterEntry {
            account: "alice".to_owned(),
            seq: 2,
            prev_hash: root.hash(),
            action: Action::Enroll,
            device: d2.id().clone(),
            sign_key: d2.sign_public(),
            enc_key: d2.enc_public(),
            signer: d1.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: Some(PairingProof {
                nonce_new: [7u8; 16],
                nonce_approver: [8u8; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        enroll_d2.sign(&d1);
        enroll_d2.countersign(&d2);
        let enr_body = serde_json::to_vec(&serde_json::json!({ "entry": enroll_d2 }))?;

        let enr = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(format!("Bearer {d1_tok}")),
            body: enr_body.clone(),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(enr.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&enr.body)?.get("outcome"),
            Some(&serde_json::json!("appended"))
        );

        let retry = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(format!("Bearer {d1_tok}")),
            body: enr_body,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(retry.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&retry.body)?.get("outcome"),
            Some(&serde_json::json!("already_present"))
        );

        let listed = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            query: Some("after=0&limit=1".to_owned()),
            authorization: Some(format!("Bearer {d1_tok}")),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(listed.status, 200);
        let listed_json: serde_json::Value = serde_json::from_slice(&listed.body)?;
        assert_eq!(listed_json.get("head_seq"), Some(&serde_json::json!(2)));
        assert_eq!(listed_json.get("more"), Some(&serde_json::json!(true)));

        // 3. SQLite device challenge + single-use session consumption for newly enrolled d2!
        let ch = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.6".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "device": d2.id().as_str(),
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ch.status, 200);
        let ch_json: serde_json::Value = serde_json::from_slice(&ch.body)?;
        let ch_hex = ch_json
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing challenge")?;
        let ch_raw: [u8; 32] = HEXLOWER
            .decode(ch_hex.as_bytes())
            .map_err(|_| "bad hex")?
            .try_into()
            .map_err(|_| "bad len")?;
        let ch_exp = ch_json
            .get("expiresAt")
            .and_then(serde_json::Value::as_u64)
            .ok_or("missing expiresAt")?;
        let sig = sign_session(
            &d2,
            "alice",
            &SessionChallenge {
                challenge: ch_raw,
                audience: ORIGIN.to_owned(),
                expires_at: ch_exp,
            },
        )?;
        let sess_body = serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "device": d2.id().as_str(),
            "challenge": ch_hex,
            "signature": HEXLOWER.encode(&sig),
        }))?;
        let sess = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/session".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.6".to_owned()),
            body: sess_body.clone(),
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(sess.status, 200);

        // Replay of single-use SQLite challenge -> 401 device_refused.
        let replay = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/device/session".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.6".to_owned()),
            body: sess_body,
            now_ms: NOW_MS + 1_500,
            ..HttpRequest::default()
        }));
        assert_eq!(replay.status, 401);

        // 4. SQLite authenticated rate_limits windowing (3 requests already used in this window; 2 more pass, 6th returns 429 + Retry-After, next window resets).
        for _ in 0..2 {
            let ok = block_on(svc.handle_request(HttpRequest {
                method: "GET".to_owned(),
                path: "/v2/sync/log".to_owned(),
                authorization: Some(format!("Bearer {d1_tok}")),
                now_ms: NOW_MS,
                ..HttpRequest::default()
            }));
            assert_eq!(ok.status, 200);
        }
        let limited = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(format!("Bearer {d1_tok}")),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(limited.status, 429);
        assert!(limited
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("retry-after")));

        let reset = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(format!("Bearer {d1_tok}")),
            now_ms: NOW_MS + RATE_WINDOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(reset.status, 200);

        // 5. Expired device challenges are purged when a later challenge is issued.
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        block_on(svc.store().store_device_challenge(
            &scope,
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            d1.id(),
            NOW_MS,
            NOW_MS + 10_000,
        ))?;
        block_on(svc.store().store_device_challenge(
            &scope,
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            d1.id(),
            NOW_MS,
            NOW_MS + 10_000,
        ))?;
        assert_eq!(svc.store().pending_device_challenge_count()?, 2);
        // At NOW_MS + 20_000 both prior rows are expired and purged when storing the new challenge.
        block_on(svc.store().store_device_challenge(
            &scope,
            "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
            d1.id(),
            NOW_MS + 20_000,
            NOW_MS + 140_000,
        ))?;
        assert_eq!(svc.store().pending_device_challenge_count()?, 1);
        Ok(())
    }

    struct TempDbDir(PathBuf);

    impl TempDbDir {
        fn new(label: &str) -> core::result::Result<Self, Box<dyn std::error::Error>> {
            let suffix = rightkit_vault_sync::random_id("")?;
            let dir = std::env::temp_dir().join(format!(
                "rk-sync-sqlite-{label}-{}-{suffix}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir)?;
            Ok(Self(dir))
        }

        fn db_path(&self) -> PathBuf {
            self.0.join("sync.db")
        }
    }

    impl Drop for TempDbDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sqlite_concurrent_claims_allow_exactly_one_winner(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use std::sync::Barrier;

        let temp = TempDbDir::new("claim-race")?;
        let path = temp.db_path();
        let store_a = SqliteSyncStore::open(&path)?;
        let store_b = SqliteSyncStore::open(&path)?;

        let scope_a = Scope::for_authenticated_principal("ward", "alice")?;
        let scope_b = Scope::for_authenticated_principal("ward", "bob")?;
        let da = DeviceKeys::generate()?;
        let db = DeviceKeys::generate()?;
        let root_a = RosterEntry::bootstrap("alice", &da);
        let root_b = RosterEntry::bootstrap("bob", &db);
        let hash_a = root_a.hash();
        let hash_b = root_b.hash();
        let json_a = serde_json::to_string(&root_a)?;
        let json_b = serde_json::to_string(&root_b)?;

        let barrier = Barrier::new(2);
        let (res_a, res_b) = std::thread::scope(|s| {
            let t1 = s.spawn(|| {
                barrier.wait();
                block_on(store_a.claim_owner(
                    &scope_a,
                    &root_a,
                    &hash_a,
                    &json_a,
                    1_700_000_000_000,
                ))
            });
            let t2 = s.spawn(|| {
                barrier.wait();
                block_on(store_b.claim_owner(
                    &scope_b,
                    &root_b,
                    &hash_b,
                    &json_b,
                    1_700_000_000_000,
                ))
            });
            (t1.join(), t2.join())
        });

        let r1 = res_a.map_err(|_| "claim thread A panicked")??;
        let r2 = res_b.map_err(|_| "claim thread B panicked")??;
        let claimed_count = [r1, r2]
            .iter()
            .filter(|&&r| r == ClaimOwnerResult::Claimed)
            .count();
        let already_count = [r1, r2]
            .iter()
            .filter(|&&r| r == ClaimOwnerResult::AlreadyClaimed)
            .count();
        assert_eq!(claimed_count, 1);
        assert_eq!(already_count, 1);
        Ok(())
    }

    #[test]
    fn sqlite_concurrent_roster_appends_same_seq_allow_exactly_one_winner(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use rightkit_vault_sync::PairingProof;
        use std::sync::Barrier;

        let temp = TempDbDir::new("roster-race")?;
        let path = temp.db_path();
        let store_a = SqliteSyncStore::open(&path)?;
        let store_b = SqliteSyncStore::open(&path)?;

        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let d3 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        store_a.seed_roster_entry(&scope, &root, 1_700_000_000_000)?;

        let make_enr = |sub: &DeviceKeys, nonce_byte: u8| {
            let mut e = RosterEntry {
                account: "alice".to_owned(),
                seq: 2,
                prev_hash: root.hash(),
                action: Action::Enroll,
                device: sub.id().clone(),
                sign_key: sub.sign_public(),
                enc_key: sub.enc_public(),
                signer: d1.id().clone(),
                log_seq: 0,
                log_link: ZERO_HASH,
                pairing: Some(PairingProof {
                    nonce_new: [nonce_byte; 16],
                    nonce_approver: [nonce_byte; 16],
                }),
                signature: Vec::new(),
                subject_signature: Vec::new(),
            };
            e.sign(&d1);
            e.countersign(sub);
            e
        };
        let e2 = make_enr(&d2, 2);
        let e3 = make_enr(&d3, 3);
        let h2 = e2.hash();
        let h3 = e3.hash();
        let j2 = serde_json::to_string(&e2)?;
        let j3 = serde_json::to_string(&e3)?;

        let caller_guard = RosterWriteGuard::Caller(CallerGuard {
            erase_cutoff_ms: 1_700_000_000_000,
            device: Some(d1.id()),
        });
        let barrier = Barrier::new(2);
        let (res_a, res_b) = std::thread::scope(|s| {
            let t1 = s.spawn(|| {
                barrier.wait();
                block_on(store_a.append_roster_entry(
                    &scope,
                    caller_guard,
                    &e2,
                    &h2,
                    &j2,
                    1_700_000_000_001,
                ))
            });
            let t2 = s.spawn(|| {
                barrier.wait();
                block_on(store_b.append_roster_entry(
                    &scope,
                    caller_guard,
                    &e3,
                    &h3,
                    &j3,
                    1_700_000_000_001,
                ))
            });
            (t1.join(), t2.join())
        });

        let r1 = res_a.map_err(|_| "roster thread A panicked")??;
        let r2 = res_b.map_err(|_| "roster thread B panicked")??;
        let appended_count = [r1, r2]
            .iter()
            .filter(|&&r| r == AppendRosterResult::Appended)
            .count();
        let taken_count = [r1, r2]
            .iter()
            .filter(|&&r| r == AppendRosterResult::SeqTaken)
            .count();
        assert_eq!(appended_count, 1);
        assert_eq!(taken_count, 1);
        Ok(())
    }

    #[test]
    fn sqlite_concurrent_device_challenge_consume_allows_exactly_one_winner(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use std::sync::Barrier;

        let temp = TempDbDir::new("challenge-race")?;
        let path = temp.db_path();
        let store_a = SqliteSyncStore::open(&path)?;
        let store_b = SqliteSyncStore::open(&path)?;

        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        store_a.seed_roster_entry(
            &scope,
            &RosterEntry::bootstrap("alice", &d1),
            1_700_000_000_000,
        )?;
        let ch = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        block_on(store_a.store_device_challenge(
            &scope,
            ch,
            d1.id(),
            1_700_000_000_000,
            1_700_000_120_000,
        ))?;

        let barrier = Barrier::new(2);
        let (res_a, res_b) = std::thread::scope(|s| {
            let t1 = s.spawn(|| {
                barrier.wait();
                block_on(store_a.consume_device_challenge(
                    &scope,
                    ch,
                    d1.id(),
                    1_700_000_001_000,
                    false,
                ))
            });
            let t2 = s.spawn(|| {
                barrier.wait();
                block_on(store_b.consume_device_challenge(
                    &scope,
                    ch,
                    d1.id(),
                    1_700_000_001_000,
                    false,
                ))
            });
            (t1.join(), t2.join())
        });

        let l1 = res_a.map_err(|_| "challenge thread A panicked")??;
        let l2 = res_b.map_err(|_| "challenge thread B panicked")??;
        let winners = [l1.expires_at, l2.expires_at]
            .iter()
            .filter(|e| e.is_some())
            .count();
        let losers = [l1.expires_at, l2.expires_at]
            .iter()
            .filter(|e| e.is_none())
            .count();
        assert_eq!(winners, 1);
        assert_eq!(losers, 1);
        Ok(())
    }

    #[test]
    fn sqlite_concurrent_checkpoints_never_regress_and_same_counter_has_one_winner(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use std::sync::Barrier;

        let temp = TempDbDir::new("checkpoint-race")?;
        let path = temp.db_path();
        let store_a = SqliteSyncStore::open(&path)?;
        let store_b = SqliteSyncStore::open(&path)?;

        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        store_a.seed_roster_entry(&scope, &root, 1_700_000_000_000)?;

        let make_cp = |counter: u64, heads_byte: u8| {
            let mut cp = SignedCheckpoint {
                account: "alice".to_owned(),
                device: d1.id().clone(),
                counter,
                server_seq: 0,
                chain_link: ZERO_HASH,
                roster_seq: 1,
                roster_hash: root.hash(),
                heads_digest: [heads_byte; 32],
                signature: Vec::new(),
            };
            cp.signature = d1.sign(&cp.signing_bytes());
            cp
        };

        // 1. Two threads race with DIFFERENT checkpoints at the same counter = 1 -> exactly 1 Updated, 1 Stale.
        let cp_a = make_cp(1, 0xaa);
        let cp_b = make_cp(1, 0xbb);
        let json_a = serde_json::to_string(&cp_a)?;
        let json_b = serde_json::to_string(&cp_b)?;
        let barrier = Barrier::new(2);
        let (r_a, r_b) = std::thread::scope(|s| {
            let t1 = s.spawn(|| {
                barrier.wait();
                block_on(store_a.put_checkpoint(
                    &scope,
                    &cp_a,
                    &json_a,
                    1_700_000_000_000,
                    1_700_000_000_100,
                ))
            });
            let t2 = s.spawn(|| {
                barrier.wait();
                block_on(store_b.put_checkpoint(
                    &scope,
                    &cp_b,
                    &json_b,
                    1_700_000_000_000,
                    1_700_000_000_100,
                ))
            });
            (t1.join(), t2.join())
        });
        let res1 = r_a.map_err(|_| "cp thread A panicked")??;
        let res2 = r_b.map_err(|_| "cp thread B panicked")??;
        let updated = [res1, res2]
            .iter()
            .filter(|&&r| r == PutCheckpointResult::Updated)
            .count();
        let stale = [res1, res2]
            .iter()
            .filter(|&&r| r == PutCheckpointResult::Stale)
            .count();
        assert_eq!(updated, 1);
        assert_eq!(stale, 1);

        // 2. Two threads race counter = 2 vs counter = 3 -> stored counter ends at 3 (never regresses to 2).
        let cp_2 = make_cp(2, 0x22);
        let cp_3 = make_cp(3, 0x33);
        let json_2 = serde_json::to_string(&cp_2)?;
        let json_3 = serde_json::to_string(&cp_3)?;
        let barrier2 = Barrier::new(2);
        let (r2, r3) = std::thread::scope(|s| {
            let t1 = s.spawn(|| {
                barrier2.wait();
                block_on(store_a.put_checkpoint(
                    &scope,
                    &cp_2,
                    &json_2,
                    1_700_000_000_000,
                    1_700_000_000_200,
                ))
            });
            let t2 = s.spawn(|| {
                barrier2.wait();
                block_on(store_b.put_checkpoint(
                    &scope,
                    &cp_3,
                    &json_3,
                    1_700_000_000_000,
                    1_700_000_000_200,
                ))
            });
            (t1.join(), t2.join())
        });
        let _ = r2.map_err(|_| "cp2 thread panicked")??;
        let _ = r3.map_err(|_| "cp3 thread panicked")??;
        let prefetch = block_on(store_a.load_checkpoint_prefetch(&scope, &cp_3))?;
        let dev = prefetch.device.ok_or("missing device")?;
        assert_eq!(dev.ck_counter, 3);
        Ok(())
    }

    #[test]
    fn sqlite_concurrent_pair_request_allows_exactly_one_winner(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use std::sync::Barrier;

        let temp = TempDbDir::new("pair-request-race")?;
        let path = temp.db_path();
        let store_a = SqliteSyncStore::open(&path)?;
        let store_b = SqliteSyncStore::open(&path)?;

        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let slot = "0123456789abcdef0123456789abcdef";
        let secret_hash = [0x55u8; 32];
        let now_ms = 1_700_000_000_000i64;
        let opened = block_on(store_a.open_pair_slot(
            &scope,
            CallerGuard {
                erase_cutoff_ms: now_ms,
                device: None,
            },
            slot,
            &secret_hash,
            now_ms,
            now_ms + 600_000,
        ))?;
        assert_eq!(
            opened,
            OpenPairSlotResult::Opened {
                expires_at: now_ms + 600_000
            }
        );

        let barrier = Barrier::new(2);
        let (r_a, r_b) = std::thread::scope(|s| {
            let t1 = s.spawn(|| {
                barrier.wait();
                block_on(store_a.post_pair_message(PostPairMessageInput {
                    slot,
                    role: "new",
                    kind: "request",
                    body: "req-a",
                    now_ms: now_ms + 1_000,
                    max_messages: 8,
                    approver_erase_cutoff_ms: None,
                }))
            });
            let t2 = s.spawn(|| {
                barrier.wait();
                block_on(store_b.post_pair_message(PostPairMessageInput {
                    slot,
                    role: "new",
                    kind: "request",
                    body: "req-b",
                    now_ms: now_ms + 1_000,
                    max_messages: 8,
                    approver_erase_cutoff_ms: None,
                }))
            });
            (t1.join(), t2.join())
        });
        let res1 = r_a.map_err(|_| "pair thread A panicked")??;
        let res2 = r_b.map_err(|_| "pair thread B panicked")??;
        let posted = [res1, res2]
            .iter()
            .filter(|&&r| r == PostPairMessageResult::Posted { n: 1 })
            .count();
        let conflict = [res1, res2]
            .iter()
            .filter(|&&r| r == PostPairMessageResult::RequestExists)
            .count();
        assert_eq!(posted, 1);
        assert_eq!(conflict, 1);
        Ok(())
    }

    #[test]
    fn sqlite_slice2_checkpoints_pair_and_recovery_parity(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::auth::mint_device_token;
        use crate::service::{HttpRequest, PAIR_LINGER_MS, RECOVERY_CHALLENGE_TTL_MS};
        use data_encoding::HEXLOWER;
        use rightkit_vault_sync::PairingProof;
        use sha2::{Digest, Sha256};

        const SECRET: &str = "sqlite-slice2-jwt-secret-0123456789abcdef";
        const NOW_MS: i64 = 1_700_000_000_000;
        const ORIGIN: &str = "https://sqlite.example.com";

        let store = SqliteSyncStore::open_in_memory()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let rec1 = DeviceKeys::generate()?;
        let rec2 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        store.seed_roster_entry(&scope, &root, NOW_MS)?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = Some("ward".to_owned());
        let svc = SyncService::new(store, cfg);
        let tok = mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_MS / 1000)?;
        let auth = format!("Bearer {tok}");

        // 1. Checkpoints: POST + GET over SQLite.
        let mut cp = SignedCheckpoint {
            account: "alice".to_owned(),
            device: d1.id().clone(),
            counter: 1,
            server_seq: 0,
            chain_link: ZERO_HASH,
            roster_seq: 1,
            roster_hash: root.hash(),
            heads_digest: [0x44u8; 32],
            signature: Vec::new(),
        };
        cp.signature = d1.sign(&cp.signing_bytes());
        let cp_put = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/checkpoints".to_owned(),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({ "checkpoint": cp }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(cp_put.status, 200);
        let cp_get = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/checkpoints".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(cp_get.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&cp_get.body)?
                .get("checkpoints")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len),
            Some(1)
        );

        // 2. Pairing over SQLite: open -> request -> bundle -> linger -> expiry sweep.
        let slot = "11223344556677889900aabbccddeeff";
        let secret_bytes = [0x7au8; 16];
        let secret_hex = HEXLOWER.encode(&secret_bytes);
        let secret_hash_hex = {
            let mut h = Sha256::new();
            h.update(secret_bytes);
            let d: [u8; 32] = h.finalize().into();
            HEXLOWER.encode(&d)
        };
        let open = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}"),
            authorization: Some(auth.clone()),
            client_ip: Some("203.0.113.10".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(open.status, 201);
        let req_msg = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("203.0.113.11".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "new",
                "kind": "request",
                "body": "hello-sqlite",
            }))?,
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(req_msg.status, 201);
        let bundle_msg = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(auth.clone()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "approver",
                "kind": "bundle",
                "body": "bundle-sqlite",
            }))?,
            now_ms: NOW_MS + 200,
            ..HttpRequest::default()
        }));
        assert_eq!(bundle_msg.status, 201);
        let poll = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {secret_hex}")),
            client_ip: Some("203.0.113.11".to_owned()),
            now_ms: NOW_MS + 300,
            ..HttpRequest::default()
        }));
        assert_eq!(poll.status, 200);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&poll.body)?.get("expiresAt"),
            Some(&serde_json::json!(NOW_MS + 300 + PAIR_LINGER_MS))
        );
        // Opening another slot after linger expiry sweeps the expired slot from SQLite.
        let open2 = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/pair/ffeeddccbbaa00998877665544332211".to_owned(),
            authorization: Some(auth.clone()),
            client_ip: Some("203.0.113.10".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "secretHash": secret_hash_hex }))?,
            now_ms: NOW_MS + 300 + PAIR_LINGER_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(open2.status, 201);
        assert_eq!(svc.store().pending_pair_slot_count()?, 1);

        // 3. Recovery over SQLite: register -> challenge (with purge) -> session -> bundle -> enroll.
        let reg = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/register".to_owned(),
            authorization: Some(auth),
            body: serde_json::to_vec(&serde_json::json!({
                "verifier": HEXLOWER.encode(&rec1.sign_public()),
                "meta": { "k": "v" },
                "generation": 1,
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(reg.status, 200);

        let lookup = HEXLOWER.encode(&[0x12u8; 32]);
        // Issue one challenge that expires, then another after TTL -> old challenge purged.
        let ch_old = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.12".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "account": "alice", "lookup": lookup }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(ch_old.status, 200);
        let t_ch = NOW_MS + RECOVERY_CHALLENGE_TTL_MS + 1_000;
        let ch = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.12".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "account": "alice", "lookup": lookup }))?,
            now_ms: t_ch,
            ..HttpRequest::default()
        }));
        assert_eq!(ch.status, 200);
        assert_eq!(svc.store().pending_recovery_token_count("challenge")?, 1);
        let ch_j: serde_json::Value = serde_json::from_slice(&ch.body)?;
        let ch_hex = ch_j
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing challenge")?;
        let ch_exp = ch_j
            .get("expiresAt")
            .and_then(serde_json::Value::as_i64)
            .ok_or("missing expiresAt")?;
        let msg = format!(
            "rightpass-recovery/1 proof\0rightpass-recovery/1\nalice\n{lookup}\n{ch_hex}\n{ORIGIN}\n{ch_exp}"
        );
        let sig = rec1.sign(msg.as_bytes());
        let sess = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/session".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.12".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "lookup": lookup,
                "challenge": ch_hex,
                "signature": HEXLOWER.encode(&sig),
            }))?,
            now_ms: t_ch + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(sess.status, 200);
        let rec_tok = serde_json::from_slice::<serde_json::Value>(&sess.body)?
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing recovery token")?
            .to_owned();

        let bundle = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/recovery/bundle".to_owned(),
            authorization: Some(format!("Bearer {rec_tok}")),
            client_ip: Some("203.0.113.12".to_owned()),
            now_ms: t_ch + 2_000,
            ..HttpRequest::default()
        }));
        assert_eq!(bundle.status, 200);

        let mut enroll_d2 = RosterEntry {
            account: "alice".to_owned(),
            seq: 2,
            prev_hash: root.hash(),
            action: Action::Enroll,
            device: d2.id().clone(),
            sign_key: d2.sign_public(),
            enc_key: d2.enc_public(),
            signer: d1.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: Some(PairingProof {
                nonce_new: [3u8; 16],
                nonce_approver: [4u8; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        enroll_d2.sign(&d1);
        enroll_d2.countersign(&d2);
        let enr = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/enroll".to_owned(),
            authorization: Some(format!("Bearer {rec_tok}")),
            client_ip: Some("203.0.113.12".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "entry": enroll_d2,
                "statement": { "recovered_by": "sqlite-test" },
                "newVerifier": HEXLOWER.encode(&rec2.sign_public()),
            }))?,
            now_ms: t_ch + 3_000,
            ..HttpRequest::default()
        }));
        assert_eq!(enr.status, 201);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&enr.body)?.get("generation"),
            Some(&serde_json::json!(2))
        );
        Ok(())
    }

    #[test]
    fn sqlite_put_checkpoint_sql_guards_refuse_revoked_regression_and_stale_counter(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = SqliteSyncStore::open_in_memory()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        store.seed_roster_entry(&scope, &root, 1_700_000_000_000)?;

        let make_cp = |counter: u64, server_seq: u64, heads_byte: u8| {
            let mut cp = SignedCheckpoint {
                account: "alice".to_owned(),
                device: d1.id().clone(),
                counter,
                server_seq,
                chain_link: ZERO_HASH,
                roster_seq: 1,
                roster_hash: root.hash(),
                heads_digest: [heads_byte; 32],
                signature: Vec::new(),
            };
            cp.signature = d1.sign(&cp.signing_bytes());
            cp
        };

        // Initial commit at counter=2, server_seq=5 succeeds.
        let cp_init = make_cp(2, 5, 0x11);
        let init_json = serde_json::to_string(&cp_init)?;
        assert_eq!(
            block_on(store.put_checkpoint(
                &scope,
                &cp_init,
                &init_json,
                1_700_000_000_000,
                1_700_000_000_100,
            ))?,
            PutCheckpointResult::Updated
        );

        // 1. SQL guard `ck_counter < ?4`: lower counter (1 < 2) and differing equal counter (2 == 2) return Stale.
        let cp_lower = make_cp(1, 5, 0x22);
        let lower_json = serde_json::to_string(&cp_lower)?;
        assert_eq!(
            block_on(store.put_checkpoint(
                &scope,
                &cp_lower,
                &lower_json,
                1_700_000_000_000,
                1_700_000_000_200,
            ))?,
            PutCheckpointResult::Stale
        );
        let cp_fork = make_cp(2, 5, 0x33);
        let fork_json = serde_json::to_string(&cp_fork)?;
        assert_eq!(
            block_on(store.put_checkpoint(
                &scope,
                &cp_fork,
                &fork_json,
                1_700_000_000_000,
                1_700_000_000_200,
            ))?,
            PutCheckpointResult::Stale
        );

        // 2. SQL guard `ck_seq <= ?5`: higher counter (3 > 2) with regressed seq (4 < 5) returns Stale.
        let cp_reg = make_cp(3, 4, 0x44);
        let reg_json = serde_json::to_string(&cp_reg)?;
        assert_eq!(
            block_on(store.put_checkpoint(
                &scope,
                &cp_reg,
                &reg_json,
                1_700_000_000_000,
                1_700_000_000_300,
            ))?,
            PutCheckpointResult::Stale
        );

        // 3. SQL guard `revoked_seq IS NULL`: once device row is revoked, advancing counter+seq returns Stale.
        store.revoke_device_row(&scope, d1.id(), 2, 1_700_000_000_350)?;
        let cp_after_rev = make_cp(4, 6, 0x55);
        let rev_json = serde_json::to_string(&cp_after_rev)?;
        assert_eq!(
            block_on(store.put_checkpoint(
                &scope,
                &cp_after_rev,
                &rev_json,
                1_700_000_000_000,
                1_700_000_000_400,
            ))?,
            PutCheckpointResult::Stale
        );

        // Verify stored checkpoint remained at counter=2, seq=5.
        let prefetch = block_on(store.load_checkpoint_prefetch(&scope, &cp_after_rev))?;
        let dev = prefetch.device.ok_or("missing device")?;
        assert_eq!(dev.ck_counter, 2);
        assert_eq!(dev.ck_seq, 5);
        Ok(())
    }

    #[test]
    fn sqlite_concurrent_recovery_enroll_allows_exactly_one_winner(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::auth::mint_device_token;
        use crate::service::HttpRequest;
        use data_encoding::HEXLOWER;
        use rightkit_vault_sync::PairingProof;
        use std::sync::Barrier;

        const SECRET: &str = "sqlite-rec-enroll-race-secret-0123456789";
        const NOW_MS: i64 = 1_700_000_000_000;
        const ORIGIN: &str = "https://sqlite.example.com";

        let temp = TempDbDir::new("recovery-enroll-race")?;
        let path = temp.db_path();
        let store_a = SqliteSyncStore::open(&path)?;
        let store_b = SqliteSyncStore::open(&path)?;

        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let d3 = DeviceKeys::generate()?;
        let rec1 = DeviceKeys::generate()?;
        let rec_new_a = DeviceKeys::generate()?;
        let rec_new_b = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        store_a.seed_roster_entry(&scope, &root, NOW_MS)?;

        let make_svc = |s: SqliteSyncStore| {
            let mut apps = BTreeSet::new();
            apps.insert("ward".to_owned());
            let mut cfg = ServiceConfig::new(SECRET, apps);
            cfg.recovery_app = Some("ward".to_owned());
            SyncService::new(s, cfg)
        };
        let svc_a = make_svc(store_a);
        let svc_b = make_svc(store_b);

        // Register recovery verifier & open one recovery session.
        let tok = mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_MS / 1000)?;
        let reg = block_on(svc_a.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/register".to_owned(),
            authorization: Some(format!("Bearer {tok}")),
            body: serde_json::to_vec(&serde_json::json!({
                "verifier": HEXLOWER.encode(&rec1.sign_public()),
                "meta": { "v": 1 },
                "generation": 1,
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(reg.status, 200);

        let lookup = HEXLOWER.encode(&[0x44u8; 32]);
        let ch = block_on(svc_a.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.20".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "account": "alice", "lookup": lookup }))?,
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(ch.status, 200);
        let ch_j: serde_json::Value = serde_json::from_slice(&ch.body)?;
        let ch_hex = ch_j
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing challenge")?;
        let ch_exp = ch_j
            .get("expiresAt")
            .and_then(serde_json::Value::as_i64)
            .ok_or("missing expiresAt")?;
        let msg = format!(
            "rightpass-recovery/1 proof\0rightpass-recovery/1\nalice\n{lookup}\n{ch_hex}\n{ORIGIN}\n{ch_exp}"
        );
        let sig = rec1.sign(msg.as_bytes());
        let sess = block_on(svc_a.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/session".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.20".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "lookup": lookup,
                "challenge": ch_hex,
                "signature": HEXLOWER.encode(&sig),
            }))?,
            now_ms: NOW_MS + 200,
            ..HttpRequest::default()
        }));
        assert_eq!(sess.status, 200);
        let rec_tok = serde_json::from_slice::<serde_json::Value>(&sess.body)?
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing token")?
            .to_owned();

        let make_enr = |sub: &DeviceKeys, nonce_byte: u8| {
            let mut e = RosterEntry {
                account: "alice".to_owned(),
                seq: 2,
                prev_hash: root.hash(),
                action: Action::Enroll,
                device: sub.id().clone(),
                sign_key: sub.sign_public(),
                enc_key: sub.enc_public(),
                signer: d1.id().clone(),
                log_seq: 0,
                log_link: ZERO_HASH,
                pairing: Some(PairingProof {
                    nonce_new: [nonce_byte; 16],
                    nonce_approver: [nonce_byte; 16],
                }),
                signature: Vec::new(),
                subject_signature: Vec::new(),
            };
            e.sign(&d1);
            e.countersign(sub);
            e
        };
        let body_a = serde_json::to_vec(&serde_json::json!({
            "entry": make_enr(&d2, 2),
            "statement": { "branch": "a" },
            "newVerifier": HEXLOWER.encode(&rec_new_a.sign_public()),
        }))?;
        let body_b = serde_json::to_vec(&serde_json::json!({
            "entry": make_enr(&d3, 3),
            "statement": { "branch": "b" },
            "newVerifier": HEXLOWER.encode(&rec_new_b.sign_public()),
        }))?;

        let barrier = Barrier::new(2);
        let (r_a, r_b) = std::thread::scope(|s| {
            let t1 = s.spawn(|| {
                barrier.wait();
                block_on(svc_a.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: "/v2/recovery/enroll".to_owned(),
                    authorization: Some(format!("Bearer {rec_tok}")),
                    client_ip: Some("203.0.113.21".to_owned()),
                    body: body_a.clone(),
                    now_ms: NOW_MS + 500,
                    ..HttpRequest::default()
                }))
            });
            let t2 = s.spawn(|| {
                barrier.wait();
                block_on(svc_b.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: "/v2/recovery/enroll".to_owned(),
                    authorization: Some(format!("Bearer {rec_tok}")),
                    client_ip: Some("203.0.113.22".to_owned()),
                    body: body_b.clone(),
                    now_ms: NOW_MS + 500,
                    ..HttpRequest::default()
                }))
            });
            (t1.join(), t2.join())
        });

        let resp1 = r_a.map_err(|_| "enroll thread A panicked")?;
        let resp2 = r_b.map_err(|_| "enroll thread B panicked")?;
        let (winner, loser) = if resp1.status == 201 {
            (&resp1, &resp2)
        } else {
            (&resp2, &resp1)
        };
        assert_eq!(winner.status, 201);
        // The loser either meets the winner's claim, or comes after it spent the session.
        let loser_json = serde_json::from_slice::<serde_json::Value>(&loser.body)?;
        let refusal = (
            loser.status,
            loser_json
                .pointer("/error/code")
                .and_then(serde_json::Value::as_str),
        );
        assert!(
            matches!(
                refusal,
                (403, Some("recovery_consumed")) | (401, Some("invalid_token"))
            ),
            "{refusal:?}"
        );
        let roster_rows: i64 =
            Connection::open(&path)?
                .query_row("SELECT COUNT(*) FROM v2_roster", [], |r| r.get(0))?;
        assert_eq!(roster_rows, 2);
        Ok(())
    }

    #[test]
    fn sqlite_concurrent_recovery_challenge_allows_exactly_one_winner(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::auth::mint_device_token;
        use crate::service::HttpRequest;
        use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
        use p256::ecdsa::{signature::Signer as _, Signature as P256Sig, SigningKey};
        use p256::pkcs8::EncodePublicKey as _;
        use sha2::{Digest, Sha256};
        use std::sync::Barrier;

        const SECRET: &str = "sqlite-rec-ch-race-secret-0123456789abcd";
        const NOW_MS: i64 = 1_700_000_000_000;
        const ORIGIN: &str = "https://sqlite.example.com";

        let temp = TempDbDir::new("recovery-challenge-race")?;
        let path = temp.db_path();
        let store_a = SqliteSyncStore::open(&path)?;
        let store_b = SqliteSyncStore::open(&path)?;

        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let rec1 = DeviceKeys::generate()?;
        store_a.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &d1), NOW_MS)?;

        let make_svc = |s: SqliteSyncStore| {
            let mut apps = BTreeSet::new();
            apps.insert("ward".to_owned());
            let mut cfg = ServiceConfig::new(SECRET, apps);
            cfg.recovery_app = Some("ward".to_owned());
            SyncService::new(s, cfg)
        };
        let svc_a = make_svc(store_a);
        let svc_b = make_svc(store_b);

        let sk = SigningKey::from_slice(&[0x6bu8; 32])?;
        let spki = sk.verifying_key().to_public_key_der()?;
        let cred_id = "cred-sqlite-race-1";
        let rp_id = "vault.example.com";
        let rp_origin = "https://vault.example.com";

        let tok = mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_MS / 1000)?;
        let reg = block_on(svc_a.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/register".to_owned(),
            authorization: Some(format!("Bearer {tok}")),
            body: serde_json::to_vec(&serde_json::json!({
                "verifier": HEXLOWER.encode(&rec1.sign_public()),
                "meta": { "v": 1 },
                "generation": 1,
                "webauthn": [{
                    "id": cred_id,
                    "publicKey": BASE64URL_NOPAD.encode(spki.as_bytes()),
                    "alg": -7,
                    "rpId": rp_id,
                    "origin": rp_origin,
                }],
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(reg.status, 200);

        // 1. Two threads race on one Ed25519 recovery proof challenge -> exactly one 200 and one 401 recovery_failed.
        let lookup = HEXLOWER.encode(&[0x77u8; 32]);
        let ch = block_on(svc_a.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.30".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "account": "alice", "lookup": lookup }))?,
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(ch.status, 200);
        let ch_j: serde_json::Value = serde_json::from_slice(&ch.body)?;
        let ch_hex = ch_j
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing challenge")?;
        let ch_exp = ch_j
            .get("expiresAt")
            .and_then(serde_json::Value::as_i64)
            .ok_or("missing expiresAt")?;
        let msg = format!(
            "rightpass-recovery/1 proof\0rightpass-recovery/1\nalice\n{lookup}\n{ch_hex}\n{ORIGIN}\n{ch_exp}"
        );
        let sig = rec1.sign(msg.as_bytes());
        let sess_body = serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "lookup": lookup,
            "challenge": ch_hex,
            "signature": HEXLOWER.encode(&sig),
        }))?;

        let barrier1 = Barrier::new(2);
        let (r1, r2) = std::thread::scope(|s| {
            let t1 = s.spawn(|| {
                barrier1.wait();
                block_on(svc_a.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: "/v2/recovery/session".to_owned(),
                    origin: ORIGIN.to_owned(),
                    client_ip: Some("203.0.113.31".to_owned()),
                    body: sess_body.clone(),
                    now_ms: NOW_MS + 200,
                    ..HttpRequest::default()
                }))
            });
            let t2 = s.spawn(|| {
                barrier1.wait();
                block_on(svc_b.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: "/v2/recovery/session".to_owned(),
                    origin: ORIGIN.to_owned(),
                    client_ip: Some("203.0.113.32".to_owned()),
                    body: sess_body.clone(),
                    now_ms: NOW_MS + 200,
                    ..HttpRequest::default()
                }))
            });
            (t1.join(), t2.join())
        });
        let resp1 = r1.map_err(|_| "proof thread A panicked")?;
        let resp2 = r2.map_err(|_| "proof thread B panicked")?;
        let mut st = [resp1.status, resp2.status];
        st.sort_unstable();
        assert_eq!(st, [200, 401]);

        // 2. Two threads race on one WebAuthn recovery challenge -> exactly one 200 and one 401 recovery_failed.
        let wa_ch = block_on(svc_a.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/webauthn/challenge".to_owned(),
            origin: ORIGIN.to_owned(),
            client_ip: Some("203.0.113.33".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "account": "alice" }))?,
            now_ms: NOW_MS + 300,
            ..HttpRequest::default()
        }));
        assert_eq!(wa_ch.status, 200);
        let wa_hex = serde_json::from_slice::<serde_json::Value>(&wa_ch.body)?
            .get("challenge")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing wa challenge")?
            .to_owned();
        let wa_bytes = HEXLOWER.decode(wa_hex.as_bytes())?;
        let cdj = serde_json::to_vec(&serde_json::json!({
            "type": "webauthn.get",
            "challenge": BASE64URL_NOPAD.encode(&wa_bytes),
            "origin": rp_origin,
        }))?;
        let rp_hash: [u8; 32] = Sha256::digest(rp_id.as_bytes()).into();
        let mut auth_data = Vec::with_capacity(37);
        auth_data.extend_from_slice(&rp_hash);
        auth_data.push(0x05);
        auth_data.extend_from_slice(&1u32.to_be_bytes());
        let cdj_hash: [u8; 32] = Sha256::digest(&cdj).into();
        let mut signed = Vec::with_capacity(auth_data.len() + 32);
        signed.extend_from_slice(&auth_data);
        signed.extend_from_slice(&cdj_hash);
        let wa_sig: P256Sig = sk.sign(&signed);
        let raw_bytes: [u8; 64] = wa_sig
            .to_bytes()
            .as_slice()
            .try_into()
            .map_err(|_| "bad p256 sig len")?;
        let der = crate::webauthn::encode_der_p256(&raw_bytes);
        let wa_body = serde_json::to_vec(&serde_json::json!({
            "account": "alice",
            "challenge": wa_hex,
            "assertion": {
                "id": cred_id,
                "clientDataJSON": BASE64URL_NOPAD.encode(&cdj),
                "authenticatorData": BASE64URL_NOPAD.encode(&auth_data),
                "signature": BASE64URL_NOPAD.encode(&der),
            },
        }))?;

        let barrier2 = Barrier::new(2);
        let (w1, w2) = std::thread::scope(|s| {
            let t1 = s.spawn(|| {
                barrier2.wait();
                block_on(svc_a.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: "/v2/recovery/webauthn/session".to_owned(),
                    origin: ORIGIN.to_owned(),
                    client_ip: Some("203.0.113.34".to_owned()),
                    body: wa_body.clone(),
                    now_ms: NOW_MS + 400,
                    ..HttpRequest::default()
                }))
            });
            let t2 = s.spawn(|| {
                barrier2.wait();
                block_on(svc_b.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: "/v2/recovery/webauthn/session".to_owned(),
                    origin: ORIGIN.to_owned(),
                    client_ip: Some("203.0.113.35".to_owned()),
                    body: wa_body.clone(),
                    now_ms: NOW_MS + 400,
                    ..HttpRequest::default()
                }))
            });
            (t1.join(), t2.join())
        });
        let wresp1 = w1.map_err(|_| "wa thread A panicked")?;
        let wresp2 = w2.map_err(|_| "wa thread B panicked")?;
        let mut wst = [wresp1.status, wresp2.status];
        wst.sort_unstable();
        assert_eq!(wst, [200, 401]);
        Ok(())
    }

    #[test]
    fn sqlite_slice3_erase_preserves_owner_lock_and_prune_housekeeping_parity(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::blobs::FsBlobStore;
        use crate::crypto::DalekVerifier;
        use crate::service::HttpRequest;
        use crate::store::ERASE_MARKER_TTL_MS;
        use data_encoding::HEXLOWER;
        use rightkit_vault_sync::{OpDraft, OpKind, PushItem, SignedOp, ZERO_HASH};
        use sha2::{Digest, Sha256};

        const SECRET: &str = "sqlite-slice3-jwt-secret-0123456789abcdef";
        const CLAIM_SECRET: &str = "sqlite-slice3-claim-secret-0123456789abcd";
        const NOW_MS: i64 = 1_700_000_000_000;

        let temp = TempDbDir::new("slice3-erase-prune")?;
        let db_path = temp.db_path();
        let blobs_dir = temp.0.join("blobs");
        let store = SqliteSyncStore::open(&db_path)?;
        let blobs = FsBlobStore::open(&blobs_dir)?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.single_owner = true;
        cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
        cfg.recovery_app = Some("ward".to_owned());
        let svc = SyncService::with_verifier_and_blobs(store, cfg, DalekVerifier, blobs);

        let d1 = DeviceKeys::generate()?;
        let rec1 = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);

        // 1. Claim single-owner deployment.
        let claim = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            client_ip: Some("203.0.113.40".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "app": "ward",
                "entry": root,
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(claim.status, 201);
        let tok = serde_json::from_slice::<serde_json::Value>(&claim.body)?
            .get("token")
            .and_then(serde_json::Value::as_str)
            .ok_or("missing claim token")?
            .to_owned();

        // 2. Push one log op.
        let op = SignedOp::create(
            &d1,
            OpDraft {
                account: "alice",
                counter: 1,
                collection: "vault",
                item: "s3-item",
                parents: Vec::new(),
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: b"sealed-op-sqlite".to_vec(),
            },
        )?;
        let push = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/sync/log/push".to_owned(),
            authorization: Some(format!("Bearer {tok}")),
            body: serde_json::to_vec(&serde_json::json!({
                "ops": [PushItem {
                    seq: 1,
                    prev_link: ZERO_HASH,
                    op,
                }]
            }))?,
            now_ms: NOW_MS + 100,
            ..HttpRequest::default()
        }));
        assert_eq!(push.status, 200);

        // 3. Upload one sealed file into FsBlobStore.
        let file_id = "0123456789abcdef0123456789abcdef";
        let payload = b"sqlite-slice3-sealed-blob".to_vec();
        let sha_hex = HEXLOWER.encode(Sha256::digest(&payload).as_slice());
        let put_file = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/files/{file_id}"),
            authorization: Some(format!("Bearer {tok}")),
            content_length: Some(payload.len().to_string()),
            x_rightkit_sha256: Some(sha_hex),
            body: payload.clone(),
            now_ms: NOW_MS + 200,
            ..HttpRequest::default()
        }));
        assert_eq!(put_file.status, 200);
        let get_file = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/files/{file_id}"),
            authorization: Some(format!("Bearer {tok}")),
            now_ms: NOW_MS + 250,
            ..HttpRequest::default()
        }));
        assert_eq!(get_file.status, 200);
        assert_eq!(get_file.body, payload);

        // 4. Open a pairing slot + post one message + register recovery + issue a recovery challenge.
        let slot = "0123456789abcdef0123456789abcdef";
        let pair_secret_bytes = [0x42u8; 16];
        let pair_secret_hex = HEXLOWER.encode(&pair_secret_bytes);
        let pair_secret_hash_hex = HEXLOWER.encode(Sha256::digest(pair_secret_bytes).as_slice());
        let open_pair = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}"),
            authorization: Some(format!("Bearer {tok}")),
            client_ip: Some("203.0.113.41".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({ "secretHash": pair_secret_hash_hex }))?,
            now_ms: NOW_MS + 300,
            ..HttpRequest::default()
        }));
        assert_eq!(open_pair.status, 201);
        let post_pair = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(format!("Pair {pair_secret_hex}")),
            client_ip: Some("203.0.113.42".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "from": "new",
                "kind": "request",
                "body": "opaque",
            }))?,
            now_ms: NOW_MS + 350,
            ..HttpRequest::default()
        }));
        assert_eq!(post_pair.status, 201);
        let reg = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/register".to_owned(),
            authorization: Some(format!("Bearer {tok}")),
            body: serde_json::to_vec(&serde_json::json!({
                "verifier": HEXLOWER.encode(&rec1.sign_public()),
                "meta": { "v": 1 },
                "generation": 1,
            }))?,
            now_ms: NOW_MS + 400,
            ..HttpRequest::default()
        }));
        assert_eq!(reg.status, 200);
        let rec_ch = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/recovery/challenge".to_owned(),
            client_ip: Some("203.0.113.43".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "account": "alice",
                "lookup": HEXLOWER.encode(&[0x55u8; 32]),
            }))?,
            now_ms: NOW_MS + 450,
            ..HttpRequest::default()
        }));
        assert_eq!(rec_ch.status, 200);

        // 5. Erase account via DELETE /v1/sync/account.
        let erase = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: "/v1/sync/account".to_owned(),
            authorization: Some(format!("Bearer {tok}")),
            x_rightkit_confirm: Some("erase-account".to_owned()),
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(erase.status, 200);
        let erase_json: serde_json::Value = serde_json::from_slice(&erase.body)?;
        assert_eq!(
            erase_json
                .pointer("/erased/log_ops")
                .and_then(serde_json::Value::as_u64),
            Some(1)
        );
        assert_eq!(
            erase_json
                .pointer("/erased/blobs")
                .and_then(serde_json::Value::as_u64),
            Some(1)
        );

        // Verify all account tables are empty in SQLite, erased_accounts has 1 row,
        // and v2_deployment_owner STILL has 1 row (locked!).
        let conn = Connection::open(&db_path)?;
        for table in [
            "v2_log",
            "v2_roster",
            "v2_devices",
            "v2_pair_slots",
            "v2_pair_messages",
            "v2_recovery",
            "v2_recovery_tokens",
            "rate_limits",
        ] {
            let count: i64 =
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?;
            assert_eq!(count, 0, "expected {table} to be empty after erase");
        }
        let erased_rows: i64 =
            conn.query_row("SELECT COUNT(*) FROM erased_accounts", [], |r| r.get(0))?;
        assert_eq!(erased_rows, 1);
        let owner_rows: i64 =
            conn.query_row("SELECT COUNT(*) FROM v2_deployment_owner", [], |r| r.get(0))?;
        assert_eq!(owner_rows, 1);

        // Old token is refused as revoked.
        let after_log = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(format!("Bearer {tok}")),
            now_ms: NOW_MS + 2_000,
            ..HttpRequest::default()
        }));
        assert_eq!(after_log.status, 401);
        let after_log_j: serde_json::Value = serde_json::from_slice(&after_log.body)?;
        assert_eq!(
            after_log_j
                .pointer("/error/code")
                .and_then(serde_json::Value::as_str),
            Some("token_revoked")
        );

        // Single-owner claim remains locked after erase!
        let d2 = DeviceKeys::generate()?;
        let root2 = RosterEntry::bootstrap("bob", &d2);
        let reclaim = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            client_ip: Some("203.0.113.44".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "app": "ward",
                "entry": root2,
            }))?,
            now_ms: NOW_MS + 2_500,
            ..HttpRequest::default()
        }));
        assert_eq!(reclaim.status, 409);
        let reclaim_j: serde_json::Value = serde_json::from_slice(&reclaim.body)?;
        assert_eq!(
            reclaim_j
                .pointer("/error/code")
                .and_then(serde_json::Value::as_str),
            Some("deployment_already_claimed")
        );

        // 6. Verify prune_housekeeping removes expired rows across all 6 tables while preserving live rows.
        let prune_now = NOW_MS + 10 * 86_400_000;
        let old_hour = prune_now - 2 * 3_600_000;
        let fresh_hour = prune_now - 60_000;
        let old_erase = prune_now - ERASE_MARKER_TTL_MS - 1_000;
        let fresh_erase = prune_now - 60_000;

        conn.execute(
            "INSERT INTO rate_limits (app, account_id, window_start, count) VALUES ('ward', 'old', ?1, 1), ('ward', 'live', ?2, 1)",
            params![old_hour, fresh_hour],
        )?;
        conn.execute(
            "INSERT INTO erased_accounts (app, account_id, erased_at) VALUES ('ward', 'old', ?1), ('ward', 'live', ?2)",
            params![old_erase, fresh_erase],
        )?;
        conn.execute(
            "INSERT INTO v2_pair_slots (slot, app, account_id, secret_hash, created_at, expires_at)
             VALUES ('slot_old', 'ward', 'a', 'aa', ?1, ?2), ('slot_live', 'ward', 'a', 'bb', ?1, ?3)",
            params![old_hour, prune_now - 1_000, prune_now + 60_000],
        )?;
        conn.execute(
            "INSERT INTO v2_pair_messages (slot, n, sender, kind, body, created_at)
             VALUES ('slot_old', 1, 'new', 'request', 'x', ?1), ('slot_live', 1, 'new', 'request', 'y', ?1)",
            params![old_hour],
        )?;
        conn.execute(
            "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
             VALUES ('tok_old', 'device', 'ward', 'a', '', 0, ?1, ?2), ('tok_live', 'device', 'ward', 'a', '', 0, ?1, ?3)",
            params![old_hour, prune_now - 1_000, prune_now + 60_000],
        )?;
        conn.execute(
            "INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until)
             VALUES ('pair_ip', 'old_ip', ?1, 1, 0, 0),
                    ('pair_ip', 'live_ip', ?2, 1, 0, 0),
                    ('rec_lock', 'ward|old_rec', 0, ?3, 3, 0),
                    ('rec_lock', 'ward|live_rec', 0, ?4, 1, 0)",
            params![old_hour, fresh_hour, prune_now - 2 * 86_400_000, fresh_hour],
        )?;

        let report = block_on(svc.prune_housekeeping(prune_now))?;
        // The refused read after the erase counted one request; the other is the seeded old row.
        assert_eq!(report.rate_windows, 2);
        // 'alice' from step 5 (at NOW_MS+1000, >7d ago) + 'old' -> 2 expired markers pruned; 'live' survives.
        assert_eq!(report.erase_markers, 2);
        assert_eq!(report.pair_slots, 1);
        assert_eq!(report.recovery_tokens, 1);
        // All old throttle rows (including step 1/4/5 old IP rows plus old_ip and old_rec) pruned; only live_ip and live_rec survive!
        assert!(report.throttle_rows >= 2);

        let live_rl: i64 = conn.query_row("SELECT COUNT(*) FROM rate_limits", [], |r| r.get(0))?;
        let live_er: i64 =
            conn.query_row("SELECT COUNT(*) FROM erased_accounts", [], |r| r.get(0))?;
        let live_pm: i64 =
            conn.query_row("SELECT COUNT(*) FROM v2_pair_messages", [], |r| r.get(0))?;
        let live_ps: i64 =
            conn.query_row("SELECT COUNT(*) FROM v2_pair_slots", [], |r| r.get(0))?;
        let live_rt: i64 =
            conn.query_row("SELECT COUNT(*) FROM v2_recovery_tokens", [], |r| r.get(0))?;
        let live_th: i64 = conn.query_row("SELECT COUNT(*) FROM v2_throttle", [], |r| r.get(0))?;
        assert_eq!(live_rl, 1);
        assert_eq!(live_er, 1);
        assert_eq!(live_pm, 1);
        assert_eq!(live_ps, 1);
        assert_eq!(live_rt, 1);
        assert_eq!(live_th, 2);
        Ok(())
    }

    #[test]
    fn sqlite_slice3_atomic_guards_half_done_erase_and_concurrent_fs_blob_conflicts(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::auth::{mint_device_token, mint_test_jwt};
        use crate::blobs::FsBlobStore;
        use crate::crypto::DalekVerifier;
        use crate::service::{HttpRequest, RouteHeaders};
        use data_encoding::HEXLOWER;
        use sha2::{Digest, Sha256};
        use std::sync::{Arc, Barrier};

        const SECRET: &str = "sqlite-s3-guards-jwt-secret-0123456789ab";
        const NOW_MS: i64 = 1_700_000_000_000;

        let temp = TempDbDir::new("slice3-guards-races")?;
        let db_path = temp.db_path();
        let blobs_dir = temp.0.join("blobs");
        let store = SqliteSyncStore::open(&db_path)?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let d1 = DeviceKeys::generate()?;
        let d2 = DeviceKeys::generate()?;
        let rec_key = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        let mut enr_d2 = RosterEntry {
            account: "alice".to_owned(),
            seq: 2,
            prev_hash: root.hash(),
            action: Action::Enroll,
            device: d2.id().clone(),
            sign_key: d2.sign_public(),
            enc_key: d2.enc_public(),
            signer: d1.id().clone(),
            log_seq: 0,
            log_link: ZERO_HASH,
            pairing: Some(rightkit_vault_sync::PairingProof {
                nonce_new: [3u8; 16],
                nonce_approver: [4u8; 16],
            }),
            signature: Vec::new(),
            subject_signature: Vec::new(),
        };
        enr_d2.sign(&d1);
        enr_d2.countersign(&d2);
        store.seed_roster_entry(&scope, &root, NOW_MS)?;
        store.seed_roster_entry(&scope, &enr_d2, NOW_MS)?;

        let make_svc = |s: SqliteSyncStore| -> Result<_> {
            let mut apps = BTreeSet::new();
            apps.insert("ward".to_owned());
            let mut cfg = ServiceConfig::new(SECRET, apps);
            cfg.recovery_app = Some("ward".to_owned());
            Ok(SyncService::with_verifier_and_blobs(
                s,
                cfg,
                DalekVerifier,
                FsBlobStore::open(&blobs_dir)?,
            ))
        };
        let svc = make_svc(store)?;
        let d1_auth = format!(
            "Bearer {}",
            mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_MS / 1000)?
        );
        let d2_auth = format!(
            "Bearer {}",
            mint_device_token(SECRET, "ward", "alice", d2.id(), NOW_MS / 1000)?
        );

        // 1. Concurrent same-file_id uploads with different bodies over real FsBlobStore + SQLite:
        //    never overwrites; exactly one 200 and one 409 file_exists; GET matches winner bytes.
        let svc_a = make_svc(SqliteSyncStore::open(&db_path)?)?;
        let svc_b = make_svc(SqliteSyncStore::open(&db_path)?)?;
        let body_a = b"sqlite-fs-concurrent-body-alpha".to_vec();
        let body_b = b"sqlite-fs-concurrent-body-bravo!".to_vec();
        let sha_a = HEXLOWER.encode(Sha256::digest(&body_a).as_slice());
        let sha_b = HEXLOWER.encode(Sha256::digest(&body_b).as_slice());
        let file_id = "0123456789abcdef0123456789abcdef";
        let barrier = Arc::new(Barrier::new(2));
        let (r_a, r_b) = std::thread::scope(|s| {
            let b1 = Arc::clone(&barrier);
            let auth1 = d1_auth.clone();
            let p1 = body_a.clone();
            let t1 = s.spawn(move || {
                b1.wait();
                block_on(svc_a.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: format!("/v2/files/{file_id}"),
                    authorization: Some(auth1),
                    content_length: Some(p1.len().to_string()),
                    x_rightkit_sha256: Some(sha_a),
                    body: p1,
                    now_ms: NOW_MS + 100,
                    ..HttpRequest::default()
                }))
            });
            let b2 = Arc::clone(&barrier);
            let auth2 = d1_auth.clone();
            let p2 = body_b.clone();
            let t2 = s.spawn(move || {
                b2.wait();
                block_on(svc_b.handle_request(HttpRequest {
                    method: "POST".to_owned(),
                    path: format!("/v2/files/{file_id}"),
                    authorization: Some(auth2),
                    content_length: Some(p2.len().to_string()),
                    x_rightkit_sha256: Some(sha_b),
                    body: p2,
                    now_ms: NOW_MS + 100,
                    ..HttpRequest::default()
                }))
            });
            (t1.join(), t2.join())
        });
        let resp_a = r_a.map_err(|_| "file race thread A panicked")?;
        let resp_b = r_b.map_err(|_| "file race thread B panicked")?;
        let mut statuses = [resp_a.status, resp_b.status];
        statuses.sort_unstable();
        assert_eq!(statuses, [200, 409]);
        let loser = if resp_a.status == 409 {
            &resp_a
        } else {
            &resp_b
        };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&loser.body)?.pointer("/error/code"),
            Some(&serde_json::json!("file_exists"))
        );
        let winner_body = if resp_a.status == 200 {
            &body_a
        } else {
            &body_b
        };
        let fetched = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/files/{file_id}"),
            authorization: Some(d1_auth.clone()),
            now_ms: NOW_MS + 150,
            ..HttpRequest::default()
        }));
        assert_eq!(fetched.status, 200);
        assert_eq!(&fetched.body, winner_body);

        // 2. Atomic SQL guards on POST /v2/pair/{slot} and POST /v2/recovery/register:
        //    (a) Device revoked between admit and execute -> 401 device_revoked, 0 rows written.
        let adm_pair_rev = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/pair/11111111111111111111111111111111",
            RouteHeaders {
                authorization: Some(&d2_auth),
                client_ip: Some("203.0.113.80"),
                ..RouteHeaders::default()
            },
            NOW_MS + 200,
        ))?;
        let adm_rec_rev = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/recovery/register",
            RouteHeaders {
                authorization: Some(&d2_auth),
                ..RouteHeaders::default()
            },
            NOW_MS + 200,
        ))?;
        svc.store()
            .revoke_device_row(&scope, d2.id(), 3, NOW_MS + 210)?;

        let pair_body = serde_json::to_vec(&serde_json::json!({
            "secretHash": HEXLOWER.encode([0x77u8; 32].as_slice()),
        }))?;
        let rec_body = serde_json::to_vec(&serde_json::json!({
            "verifier": HEXLOWER.encode(rec_key.sign_public().as_slice()),
            "meta": { "v": 1 },
            "generation": 1,
        }))?;
        assert!(matches!(
            block_on(svc.execute_route(
                adm_pair_rev,
                None,
                "https://api.example.com",
                &pair_body,
                NOW_MS + 220,
            )),
            Err(ServerError::Refused {
                status: 401,
                code: "device_revoked",
                ..
            })
        ));
        assert!(matches!(
            block_on(svc.execute_route(
                adm_rec_rev,
                None,
                "https://api.example.com",
                &rec_body,
                NOW_MS + 220,
            )),
            Err(ServerError::Refused {
                status: 401,
                code: "device_revoked",
                ..
            })
        ));

        //    (b) Account erased between admit and execute -> 401 token_revoked, 0 rows written.
        let adm_pair_er = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/pair/22222222222222222222222222222222",
            RouteHeaders {
                authorization: Some(&d1_auth),
                client_ip: Some("203.0.113.81"),
                ..RouteHeaders::default()
            },
            NOW_MS + 300,
        ))?;
        let adm_rec_er = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/recovery/register",
            RouteHeaders {
                authorization: Some(&d1_auth),
                ..RouteHeaders::default()
            },
            NOW_MS + 300,
        ))?;
        // Also simulates half-done erase (sets erased_accounts + erase_pending without finishing).
        let _ = block_on(svc.store().mark_account_erased(&scope, NOW_MS + 310))?;

        assert!(matches!(
            block_on(svc.execute_route(
                adm_pair_er,
                None,
                "https://api.example.com",
                &pair_body,
                NOW_MS + 320,
            )),
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));
        assert!(matches!(
            block_on(svc.execute_route(
                adm_rec_er,
                None,
                "https://api.example.com",
                &rec_body,
                NOW_MS + 320,
            )),
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));

        let conn = Connection::open(&db_path)?;
        let pair_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM v2_pair_slots", [], |r| r.get(0))?;
        let rec_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM v2_recovery", [], |r| r.get(0))?;
        assert_eq!(pair_count, 0);
        assert_eq!(rec_count, 0);

        // 3. Half-done erase in SQLite blocks brand-new token (iat > erased_at) with 409 erase_in_progress,
        //    survives prune_housekeeping, and clears ONLY when DELETE /v1/sync/account retry finishes.
        let _ = block_on(svc.prune_housekeeping(NOW_MS + 10 * 86_400_000))?;
        let pending_after_prune: i64 = conn.query_row(
            "SELECT COUNT(*) FROM v2_throttle WHERE scope = 'erase_pending'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(pending_after_prune, 1);

        let fresh_iat = (NOW_MS + 5_000) / 1000;
        let fresh_jwt = mint_test_jwt(
            SECRET,
            &serde_json::json!({
                "sub": "alice",
                "app": "ward",
                "aud": "rightkit-sync",
                "scp": "sync",
                "dev": d1.id().as_str(),
                "iat": fresh_iat,
                "exp": fresh_iat + 3600,
            }),
        )?;
        let blocked = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(format!("Bearer {fresh_jwt}")),
            now_ms: NOW_MS + 5_500,
            ..HttpRequest::default()
        }));
        assert_eq!(blocked.status, 409);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&blocked.body)?.pointer("/error/code"),
            Some(&serde_json::json!("erase_in_progress"))
        );

        let retry = block_on(svc.handle_request(HttpRequest {
            method: "DELETE".to_owned(),
            path: "/v1/sync/account".to_owned(),
            authorization: Some(d1_auth),
            x_rightkit_confirm: Some("erase-account".to_owned()),
            now_ms: NOW_MS + 6_000,
            ..HttpRequest::default()
        }));
        assert_eq!(retry.status, 200);
        let pending_after_finish: i64 = conn.query_row(
            "SELECT COUNT(*) FROM v2_throttle WHERE scope = 'erase_pending'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(pending_after_finish, 0);
        Ok(())
    }

    #[test]
    fn sqlite_roster_bootstrap_racing_erase_and_external_clock_skew_refused_atomically(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::auth::mint_test_jwt;
        use crate::service::{HttpRequest, RouteHeaders, ServiceConfig, SyncService};
        use std::collections::BTreeSet;

        const SECRET: &str = "sqlite-bootstrap-skew-secret-0123456789";
        const NOW_MS: i64 = 1_700_000_000_000;
        const NOW_S: i64 = 1_700_000_000;

        let store = SqliteSyncStore::open_in_memory()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.recovery_app = Some("ward".to_owned());
        let svc = SyncService::new(store, cfg);

        // Externally minted deviceless token with +45s clock skew (within CLOCK_SKEW_S = 60s).
        let skewed_iat = NOW_S + 45;
        let skewed_jwt = mint_test_jwt(
            SECRET,
            &serde_json::json!({
                "sub": "alice",
                "app": "ward",
                "aud": "rightkit-sync",
                "scp": "sync",
                "iat": skewed_iat,
                "exp": skewed_iat + 3600,
            }),
        )?;
        let skewed_auth = format!("Bearer {skewed_jwt}");

        // Admit POST /v2/sync/roster (seq 1 bootstrap) BEFORE erase lands at NOW_MS.
        let admitted_boot = block_on(svc.admit_route_with_headers(
            "POST",
            "/v2/sync/roster",
            RouteHeaders {
                authorization: Some(&skewed_auth),
                ..RouteHeaders::default()
            },
            NOW_MS,
        ))?;

        // Account erase completes at NOW_MS (erased_at = NOW_MS, which is >= skewed_iat*1000 - 60_000!).
        let erase_gen = block_on(svc.store().mark_account_erased(&scope, NOW_MS))?;
        block_on(svc.store().clear_erase_pending(&scope, erase_gen))?;

        // 1. Atomic SQL guard inside `append_roster_entry` refuses bootstrap -> 401 token_revoked, 0 rows written!
        let d1 = DeviceKeys::generate()?;
        let root_body = serde_json::to_vec(&serde_json::json!({
            "entry": RosterEntry::bootstrap("alice", &d1),
        }))?;
        let boot_res = block_on(svc.execute_route(
            admitted_boot,
            None,
            "https://api.example.com",
            &root_body,
            NOW_MS + 1_000,
        ));
        assert!(matches!(
            boot_res,
            Err(ServerError::Refused {
                status: 401,
                code: "token_revoked",
                ..
            })
        ));
        let conn = svc.store().lock_conn()?;
        let roster_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM v2_roster", [], |r| r.get(0))?;
        let device_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM v2_devices", [], |r| r.get(0))?;
        drop(conn);
        assert_eq!(roster_count, 0);
        assert_eq!(device_count, 0);

        // 2. SQLite admission also refuses the skewed backend token with 401 token_revoked.
        let adm = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            authorization: Some(skewed_auth),
            now_ms: NOW_MS + 1_000,
            ..HttpRequest::default()
        }));
        assert_eq!(adm.status, 401);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&adm.body)?.pointer("/error/code"),
            Some(&serde_json::json!("token_revoked"))
        );
        Ok(())
    }

    #[test]
    fn sqlite_concurrent_erases_generation_token_prevents_early_clear(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        const NOW_MS: i64 = 1_700_000_000_000;

        let store = SqliteSyncStore::open_in_memory()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;

        // Two overlapping erases bump the generation token on the same `v2_throttle` PK row.
        let gen1 = block_on(store.mark_account_erased(&scope, NOW_MS + 100))?;
        let gen2 = block_on(store.mark_account_erased(&scope, NOW_MS + 200))?;
        assert_eq!(gen1, 1);
        assert_eq!(gen2, 2);

        // Earlier finisher (`gen1`) MUST NOT delete Erase 2's `erase_pending` marker.
        block_on(store.clear_erase_pending(&scope, gen1))?;
        let state_mid = block_on(store.load_erase_state(&scope))?;
        assert!(state_mid.erase_pending);
        assert_eq!(state_mid.erased_at, Some(NOW_MS + 200));

        // Newer finisher (`gen2`) clears the marker cleanly.
        block_on(store.clear_erase_pending(&scope, gen2))?;
        let state_end = block_on(store.load_erase_state(&scope))?;
        assert!(!state_end.erase_pending);
        assert_eq!(state_end.erased_at, Some(NOW_MS + 200));
        Ok(())
    }

    #[test]
    fn sqlite_opens_and_reads_existing_ts_migrations_0001_to_0005_database(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::auth::mint_device_token;
        use crate::service::{HttpRequest, ServiceConfig, SyncService};
        use data_encoding::HEXLOWER;
        use sha2::{Digest, Sha256};
        use std::collections::BTreeSet;

        const SECRET: &str = "ts-migration-compat-secret-0123456789abcdef";
        const CLAIM_SECRET: &str = "ts-migration-claim-secret-0123456789abcdef";
        const NOW_MS: i64 = 1_700_000_000_000;
        const NOW_S: i64 = 1_700_000_000;

        let migrations_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../rightkit-vault-sync-worker/migrations");
        let migration_files = [
            "0001_init.sql",
            "0002_erase_and_compaction.sql",
            "0003_account_log.sql",
            "0004_pair_and_recovery.sql",
            "0005_single_owner_claim.sql",
        ];

        let temp = TempDbDir::new("ts-migrations-compat")?;
        let db_path = temp.db_path();

        let d1 = DeviceKeys::generate()?;
        let rec_key = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &d1);
        let root_json = serde_json::to_string(&root)?;
        let root_hash_hex = encode_hash_hex(&root.hash());
        let zero_hex = encode_hash_hex(&ZERO_HASH);
        let sign_key_hex = encode_hash_hex(&d1.sign_public());

        let op1 = SignedOp::create(
            &d1,
            OpDraft {
                account: "alice",
                counter: 1,
                collection: "vault",
                item: "ts-item-1",
                parents: Vec::new(),
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: b"ts-migrated-ciphertext".to_vec(),
            },
        )?;
        let link1 = rightkit_vault_sync::chain_link(&ZERO_HASH, 1, &op1.envelope_hash());
        let link1_hex = encode_hash_hex(&link1);
        let op1_meta = crate::store::encode_stored_op_meta(&op1)?;

        let mut cp1 = SignedCheckpoint {
            account: "alice".to_owned(),
            device: d1.id().clone(),
            counter: 1,
            server_seq: 1,
            chain_link: link1,
            roster_seq: 1,
            roster_hash: root.hash(),
            heads_digest: [0x77u8; 32],
            signature: Vec::new(),
        };
        cp1.signature = d1.sign(&cp1.signing_bytes());
        let cp1_json = serde_json::to_string(&cp1)?;

        let slot = "0123456789abcdef0123456789abcdef";
        let secret_bytes = [0x42u8; 16];
        let secret_hash: [u8; 32] = Sha256::digest(secret_bytes.as_slice()).into();
        let secret_hash_hex = HEXLOWER.encode(secret_hash.as_slice());

        let rec_token = "ts_migrated_recovery_session_token_0123456789";
        let rec_token_hash: [u8; 32] =
            Sha256::digest(format!("rightpass-recovery-session|{rec_token}").as_bytes()).into();
        let rec_token_hash_hex = HEXLOWER.encode(rec_token_hash.as_slice());

        // 1. Build a TS-migrated SQLite database from raw 0001..0005 SQL files and seed all 11 tables.
        {
            let raw_conn = Connection::open(&db_path)?;
            for file in migration_files {
                let sql = std::fs::read_to_string(migrations_dir.join(file))?;
                raw_conn.execute_batch(&sql)?;
            }
            raw_conn.execute(
                "INSERT INTO v2_deployment_owner (singleton, app, account_id, root_device, claimed_at)
                 VALUES (1, 'ward', 'alice', ?1, ?2)",
                params![d1.id().as_str(), NOW_MS - 500],
            )?;
            raw_conn.execute(
                "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                 VALUES ('ward', 'alice', 1, ?1, ?2, 'Enroll', ?3, ?3, 0, ?4, ?5)",
                params![root_hash_hex, zero_hex, d1.id().as_str(), root_json, NOW_MS - 500],
            )?;
            raw_conn.execute(
                "INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq, ck_counter, ck_seq, ck_body, ck_at)
                 VALUES ('ward', 'alice', ?1, ?2, 1, 1, 1, ?3, ?4)",
                params![d1.id().as_str(), sign_key_hex, cp1_json, NOW_MS - 200],
            )?;
            raw_conn.execute(
                "INSERT INTO v2_log (app, account_id, seq, op_id, link, prev_link, device, size_bytes, bytes_cum, op, ciphertext, created_at)
                 VALUES ('ward', 'alice', 1, ?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8)",
                params![
                    op1.op_id,
                    link1_hex,
                    zero_hex,
                    d1.id().as_str(),
                    i64::try_from(op1.ciphertext.len())?,
                    op1_meta,
                    op1.ciphertext.as_slice(),
                    NOW_MS - 300,
                ],
            )?;
            raw_conn.execute(
                "INSERT INTO v2_pair_slots (slot, app, account_id, secret_hash, created_at, expires_at, next_n, has_request)
                 VALUES (?1, 'ward', 'alice', ?2, ?3, ?4, 2, 1)",
                params![slot, secret_hash_hex, NOW_MS - 100, NOW_MS + 300_000],
            )?;
            raw_conn.execute(
                "INSERT INTO v2_pair_messages (slot, n, sender, kind, body, created_at)
                 VALUES (?1, 1, 'new', 'request', 'ts-sealed-pair-request', ?2)",
                params![slot, NOW_MS - 50],
            )?;
            raw_conn.execute(
                "INSERT INTO v2_recovery (app, account_id, verifier, generation, state, meta, statements, webauthn, updated_at)
                 VALUES ('ward', 'alice', ?1, 2, 'active', '{\"kdf\":\"argon2id\"}', '[]', '[]', ?2)",
                params![encode_hash_hex(&rec_key.sign_public()), NOW_MS - 100],
            )?;
            raw_conn.execute(
                "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
                 VALUES (?1, 'session', 'ward', 'alice', '', 2, ?2, ?3)",
                params![rec_token_hash_hex, NOW_MS - 50, NOW_MS + 600_000],
            )?;
            raw_conn.execute(
                "INSERT INTO erased_accounts (app, account_id, erased_at)
                 VALUES ('ward', 'former-user', ?1)",
                params![NOW_MS - 1_000],
            )?;
            let rate_window = (NOW_MS / 60_000) * 60_000;
            raw_conn.execute(
                "INSERT INTO rate_limits (app, account_id, window_start, count)
                 VALUES ('ward', 'alice', ?1, 5)",
                params![rate_window],
            )?;
            raw_conn.execute(
                "INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until)
                 VALUES ('ip_device', 'ts-ip-key', ?1, 3, 0, 0)",
                params![rate_window],
            )?;
        }

        // 2. Open the TS-migrated DB with Rust `SqliteSyncStore::open` (zero errors, zero data loss).
        let store = SqliteSyncStore::open(&db_path)?;
        let alice_scope = Scope::for_authenticated_principal("ward", "alice")?;
        let former_scope = Scope::for_authenticated_principal("ward", "former-user")?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let mut cfg = ServiceConfig::new(SECRET, apps);
        cfg.single_owner = true;
        cfg.recovery_app = Some("ward".to_owned());
        cfg.enrolment_claim_secret = Some(CLAIM_SECRET.to_owned());
        let svc = SyncService::new(store, cfg);
        let auth = format!(
            "Bearer {}",
            mint_device_token(SECRET, "ward", "alice", d1.id(), NOW_S)?
        );

        // Verify v2_deployment_owner is honored and claim is locked.
        assert_eq!(
            block_on(svc.store().load_deployment_owner())?,
            Some(("ward".to_owned(), "alice".to_owned()))
        );
        let d_other = DeviceKeys::generate()?;
        let claim_resp = block_on(svc.handle_request(HttpRequest {
            method: "POST".to_owned(),
            path: "/v2/owner/claim".to_owned(),
            authorization: Some(format!("Claim {CLAIM_SECRET}")),
            client_ip: Some("198.51.100.10".to_owned()),
            body: serde_json::to_vec(&serde_json::json!({
                "app": "ward",
                "entry": RosterEntry::bootstrap("mallory", &d_other),
            }))?,
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(claim_resp.status, 409);

        // Verify v2_roster is readable.
        let roster_resp = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/roster".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(roster_resp.status, 200);
        let roster_json: serde_json::Value = serde_json::from_slice(&roster_resp.body)?;
        assert_eq!(roster_json.get("head_seq"), Some(&serde_json::json!(1)));

        // Verify v2_log + v2_devices checkpoint floor are readable.
        let log_resp = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/log".to_owned(),
            query: Some(format!("after=0&limit=10&device={}", d1.id().as_str())),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(log_resp.status, 200);
        let log_json: serde_json::Value = serde_json::from_slice(&log_resp.body)?;
        assert_eq!(log_json.get("head_seq"), Some(&serde_json::json!(1)));
        assert_eq!(log_json.get("floor"), Some(&serde_json::json!(1)));
        assert_eq!(
            log_json.pointer("/ops/0/op/item"),
            Some(&serde_json::json!("ts-item-1"))
        );

        // Verify v2_devices checkpoint body is readable.
        let cp_resp = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/sync/checkpoints".to_owned(),
            authorization: Some(auth.clone()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(cp_resp.status, 200);
        let cp_json: serde_json::Value = serde_json::from_slice(&cp_resp.body)?;
        assert_eq!(
            cp_json.pointer("/checkpoints/0/counter"),
            Some(&serde_json::json!(1))
        );

        // Verify v2_pair_slots + v2_pair_messages are readable.
        let pair_resp = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/pair/{slot}/messages"),
            authorization: Some(auth),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(pair_resp.status, 200);
        let pair_json: serde_json::Value = serde_json::from_slice(&pair_resp.body)?;
        assert_eq!(
            pair_json.pointer("/messages/0/body"),
            Some(&serde_json::json!("ts-sealed-pair-request"))
        );

        // Verify v2_recovery + v2_recovery_tokens are readable.
        let bundle_resp = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/recovery/bundle".to_owned(),
            authorization: Some(format!("Bearer {rec_token}")),
            client_ip: Some("198.51.100.10".to_owned()),
            now_ms: NOW_MS,
            ..HttpRequest::default()
        }));
        assert_eq!(bundle_resp.status, 200);
        let bundle_json: serde_json::Value = serde_json::from_slice(&bundle_resp.body)?;
        assert_eq!(bundle_json.get("generation"), Some(&serde_json::json!(2)));
        assert_eq!(
            bundle_json.pointer("/meta/kdf"),
            Some(&serde_json::json!("argon2id"))
        );

        // Verify erased_accounts, rate_limits, and v2_throttle rows were preserved and active.
        assert_eq!(
            block_on(svc.store().load_erased_at(&former_scope))?,
            Some(NOW_MS - 1_000)
        );
        let rate_window = (NOW_MS / 60_000) * 60_000;
        let snap = block_on(svc.store().load_admission_snapshot(
            &alice_scope,
            Some(d1.id()),
            true,
            rate_window,
            1,
        ))?;
        // 5 seeded + 4 authenticated requests above + 1 here = 10.
        assert_eq!(snap.rate_count, 10);
        assert_eq!(
            block_on(
                svc.store()
                    .bump_throttle("ip_device", "ts-ip-key", rate_window)
            )?,
            4
        );
        svc.store().flush()?;
        Ok(())
    }

    #[test]
    fn log_safe_point_waits_for_every_active_device(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = SqliteSyncStore::open_in_memory()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let keys = DeviceKeys::generate()?;
        store.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &keys), 0)?;
        let svc = SyncService::new(store, ServiceConfig::new("s", BTreeSet::new()));
        assert_eq!(block_on(svc.log_safe_point(&scope))?, 0);
        svc.store().seed_floor(&scope, keys.id(), 7)?;
        assert_eq!(block_on(svc.log_safe_point(&scope))?, 7);
        Ok(())
    }

    #[test]
    fn reserving_again_keeps_a_committed_file_in_sqlite(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = SqliteSyncStore::open_in_memory()?;
        crate::ledger::tests::assert_reserving_keeps_a_committed_file(store.file_ledger())?;
        Ok(())
    }

    #[test]
    fn reservation_expiry_and_tombstones_in_sqlite(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = SqliteSyncStore::open_in_memory()?;
        crate::ledger::tests::assert_reservation_keeps_expiry_and_tombstone_blocks_backfill(
            store.file_ledger(),
        )?;
        Ok(())
    }

    #[test]
    fn interrupted_ttl_upload_preserves_expiration_across_reopen_and_reconcile(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::auth::mint_device_token;
        use crate::blobs::{BlobStore as _, FsBlobStore, PutBlobResult};
        use crate::crypto::DalekVerifier;
        use crate::service::HttpRequest;
        use sha2::{Digest as _, Sha256};

        const SECRET: &str = "secret-0123456789abcdef0123456789";
        let temp = TempDbDir::new("ttl-reconcile")?;
        let db_path = temp.db_path();
        let blob_dir = temp.0.join("blobs");
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let dev = DeviceKeys::generate()?;
        let id = "000000000000000000000000000000aa";
        let key = format!("ward/alice/v2-files/{id}");
        let body = b"ephemeral-sealed-attachment".to_vec();
        let sha: [u8; 32] = Sha256::digest(&body).into();
        let t0: i64 = 1_700_000_000_000;
        let ttl_ms: i64 = 10_000_000;
        let expires_at = t0 + ttl_ms;

        let make_config = || {
            let mut apps = BTreeSet::new();
            apps.insert("ward".to_owned());
            let mut cfg = ServiceConfig::new(SECRET, apps);
            cfg.file_class_ttl_ms.insert("ephemeral".to_owned(), ttl_ms);
            cfg
        };

        // 1. Reserve with TTL class and write the blob, then stop BEFORE `commit_file`.
        {
            let store = SqliteSyncStore::open(db_path.clone())?;
            store.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &dev), t0)?;
            let blobs = FsBlobStore::open(blob_dir.clone())?;
            let cfg = make_config();
            let reservation = LedgerFile {
                app: "ward".to_owned(),
                account: "alice".to_owned(),
                id: id.to_owned(),
                size: u64::try_from(body.len())?,
                sha256: Some(data_encoding::HEXLOWER.encode(&sha)),
                committed: false,
                at: t0,
                expires_at: Some(expires_at),
            };
            assert!(block_on(store.file_ledger().reserve(
                &reservation,
                FileCaps {
                    bytes: cfg.file_cap_bytes,
                    files: cfg.file_cap_count,
                },
            ))?);
            let put = block_on(blobs.put_if_absent(
                &key,
                body.clone(),
                u64::try_from(body.len())?,
                &sha,
                t0,
            ))?;
            assert_eq!(put, PutBlobResult::Stored);
        }

        // 2. Reopen SQLite + FsBlobStore and run scheduled reconciliation after the 1-hour
        //    reservation timeout (before the file's TTL deadline).
        let store = SqliteSyncStore::open(db_path)?;
        let blobs = FsBlobStore::open(blob_dir)?;
        let svc = SyncService::with_verifier_and_blobs(store, make_config(), DalekVerifier, blobs);

        let after_stale = t0 + 3_600_001;
        block_on(svc.run_scheduled(after_stale))?;
        let committed = block_on(svc.store().file_ledger().find(&scope, id))?
            .ok_or("reconciled file missing from ledger")?;
        assert!(committed.committed);
        assert_eq!(committed.expires_at, Some(expires_at));

        let live_token = mint_device_token(SECRET, "ward", "alice", dev.id(), after_stale / 1000)?;
        let live_auth = format!("Bearer {live_token}");

        // Before deadline: file is listed.
        let list_live = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/files".to_owned(),
            authorization: Some(live_auth),
            now_ms: after_stale,
            ..HttpRequest::default()
        }));
        assert_eq!(list_live.status, 200);
        let live_json: serde_json::Value = serde_json::from_slice(&list_live.body)?;
        assert_eq!(
            live_json
                .get("files")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len),
            1
        );

        // 3. Advance past deadline: file is excluded from listings and downloads, then swept.
        let after_expiry = expires_at + 1;
        let expired_token =
            mint_device_token(SECRET, "ward", "alice", dev.id(), after_expiry / 1000)?;
        let expired_auth = format!("Bearer {expired_token}");
        let list_expired = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: "/v2/files".to_owned(),
            authorization: Some(expired_auth.clone()),
            now_ms: after_expiry,
            ..HttpRequest::default()
        }));
        assert_eq!(list_expired.status, 200);
        let expired_json: serde_json::Value = serde_json::from_slice(&list_expired.body)?;
        assert_eq!(
            expired_json
                .get("files")
                .and_then(serde_json::Value::as_array)
                .map_or(0, Vec::len),
            0
        );

        let get_expired = block_on(svc.handle_request(HttpRequest {
            method: "GET".to_owned(),
            path: format!("/v2/files/{id}"),
            authorization: Some(expired_auth),
            now_ms: after_expiry,
            ..HttpRequest::default()
        }));
        assert_eq!(get_expired.status, 404);

        block_on(svc.run_scheduled(after_expiry))?;
        assert!(block_on(svc.blobs().head(&key))?.is_none());
        assert!(block_on(svc.store().file_ledger().find(&scope, id))?.is_none());
        Ok(())
    }

    #[test]
    fn file_reservations_cap_commit_once_and_free_what_nobody_finished(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = SqliteSyncStore::open_in_memory()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let ledger = store.file_ledger();
        let caps = FileCaps {
            bytes: 100,
            files: 10,
        };
        let file = |id: &str| LedgerFile {
            app: "ward".to_owned(),
            account: "alice".to_owned(),
            id: id.to_owned(),
            size: 60,
            sha256: Some(id.to_owned()),
            committed: true,
            at: 1_000,
            expires_at: None,
        };
        assert!(block_on(ledger.reserve(&file("a"), caps))?);
        assert!(block_on(ledger.reserve(&file("a"), caps))?);
        assert!(!block_on(ledger.reserve(&file("b"), caps))?);
        assert!(block_on(ledger.page(&scope, "", 2_000, 10))?.is_empty());

        assert_eq!(block_on(ledger.due(2_000, 2_000, 10))?.len(), 1);
        block_on(ledger.remove(&scope, &["a".to_owned()]))?;
        assert!(block_on(ledger.reserve(&file("b"), caps))?);

        let expiring = LedgerFile {
            expires_at: Some(5_000),
            ..file("b")
        };
        assert!(block_on(ledger.commit(&expiring))?);
        assert!(block_on(ledger.commit(&file("b")))?);
        assert_eq!(block_on(ledger.page(&scope, "", 4_000, 10))?.len(), 1);
        assert!(block_on(ledger.page(&scope, "", 5_000, 10))?.is_empty());
        assert_eq!(block_on(ledger.due(0, 5_000, 10))?.len(), 1);
        Ok(())
    }

    #[test]
    fn a_log_of_100_000_records_reopens_and_reads_in_bounded_pages(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        const RECORDS: u64 = 100_000;
        const PAGE: usize = 500;
        let temp = TempDbDir::new("large-log")?;
        let path = temp.db_path();
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let keys = DeviceKeys::generate()?;
        {
            let store = SqliteSyncStore::open(path.clone())?;
            store.seed_roster_entry(&scope, &RosterEntry::bootstrap("alice", &keys), 0)?;
            let op = SignedOp::create(
                &keys,
                OpDraft {
                    account: "alice",
                    counter: 1,
                    collection: "c",
                    item: "i",
                    parents: Vec::new(),
                    kind: OpKind::Put,
                    key_epoch: 1,
                    roster_seq: 1,
                    ciphertext: vec![7; 512],
                },
            )?;
            let mut meta = serde_json::to_value(&op)?;
            if let Some(fields) = meta.as_object_mut() {
                fields.remove("ciphertext");
            }
            let meta = meta.to_string();
            let mut conn = store.lock_conn()?;
            let tx = conn.transaction()?;
            {
                let mut insert = tx.prepare(
                    "INSERT INTO v2_log (app, account_id, seq, op_id, link, prev_link, device, size_bytes, bytes_cum, op, ciphertext, created_at)
                     VALUES ('ward', 'alice', ?1, ?2, ?3, ?3, ?4, 512, ?1 * 512, ?5, ?6, 0)",
                )?;
                for seq in 1..=RECORDS {
                    insert.execute(params![
                        i64::try_from(seq)?,
                        format!("op-{seq}"),
                        "0".repeat(64),
                        keys.id().as_str(),
                        meta,
                        op.ciphertext
                    ])?;
                }
            }
            tx.commit()?;
        }
        let store = SqliteSyncStore::open(path)?;
        assert_eq!(block_on(store.load_log_head(&scope))?.seq, RECORDS);
        let mut after = 0;
        loop {
            let page = block_on(store.read_log_page(&scope, after, PAGE))?;
            assert!(page.len() <= PAGE);
            let Some(last) = page.last() else { break };
            after = last.seq;
        }
        assert_eq!(after, RECORDS);
        assert_eq!(block_on(store.load_log_head(&scope))?.seq, RECORDS);
        Ok(())
    }

    #[test]
    fn sqlite_refuses_newer_schema_user_version(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let temp = TempDbDir::new("newer-schema-version")?;
        let db_path = temp.db_path();
        {
            let raw = Connection::open(&db_path)?;
            raw.execute_batch("PRAGMA user_version = 99;")?;
        }
        let bytes_before = std::fs::read(&db_path)?;
        let err = match SqliteSyncStore::open(&db_path) {
            Ok(_) => return Err("expected newer schema version to be refused".into()),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(msg.contains("99"), "expected version 99 in error: {msg}");
        assert!(
            msg.contains(&SQLITE_SCHEMA_VERSION.to_string()),
            "expected supported version in error: {msg}"
        );
        // Opening a newer schema DB MUST leave the file untouched (no WAL mode switch, no sidecars).
        let bytes_after = std::fs::read(&db_path)?;
        assert_eq!(bytes_before, bytes_after);
        assert!(!db_path.with_extension("sqlite-wal").exists());
        assert!(!db_path.with_extension("sqlite-shm").exists());
        Ok(())
    }

    #[test]
    fn simultaneous_first_requests_migrate_once_and_share_one_jwt_secret(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        use crate::migrations::{
            is_unique_constraint_error, run_migrations_once, MigrationBatchExecutor,
            CREATE_MIGRATIONS_TABLE_SQL,
        };
        use std::collections::BTreeSet;
        use std::sync::{Arc, Barrier};

        struct SqliteBatchExecutor {
            conn: Mutex<Connection>,
        }

        #[async_trait(?Send)]
        impl MigrationBatchExecutor for SqliteBatchExecutor {
            async fn ensure_tracking_table(&self) -> Result<()> {
                let conn = self
                    .conn
                    .lock()
                    .map_err(|_| ServerError::Storage("lock poisoned".to_owned()))?;
                conn.execute_batch(CREATE_MIGRATIONS_TABLE_SQL)
                    .map_err(|e| ServerError::Storage(e.to_string()))
            }

            async fn adopt_wrangler_migrations(&self, now_ms: i64) -> Result<()> {
                let conn = self
                    .conn
                    .lock()
                    .map_err(|_| ServerError::Storage("lock poisoned".to_owned()))?;
                let has_wrangler: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'd1_migrations'",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                if has_wrangler > 0 {
                    conn.execute(
                        "INSERT OR IGNORE INTO _rk_migrations (id, applied_at)
                         SELECT name, ?1 FROM d1_migrations",
                        params![now_ms],
                    )
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                }
                Ok(())
            }

            async fn applied_migrations(&self) -> Result<BTreeSet<String>> {
                let conn = self
                    .conn
                    .lock()
                    .map_err(|_| ServerError::Storage("lock poisoned".to_owned()))?;
                let mut stmt = conn
                    .prepare("SELECT id FROM _rk_migrations")
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let rows = stmt
                    .query_map([], |r| r.get::<_, String>(0))
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let mut out = BTreeSet::new();
                for r in rows {
                    out.insert(r.map_err(|e| ServerError::Storage(e.to_string()))?);
                }
                Ok(out)
            }

            async fn apply_migration_batch(
                &self,
                id: &str,
                statements: &[String],
                now_ms: i64,
            ) -> Result<bool> {
                let mut conn = self
                    .conn
                    .lock()
                    .map_err(|_| ServerError::Storage("lock poisoned".to_owned()))?;
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                if let Err(err) = tx.execute(
                    "INSERT INTO _rk_migrations (id, applied_at) VALUES (?1, ?2)",
                    params![id, now_ms],
                ) {
                    let msg = err.to_string();
                    let _ = tx.rollback();
                    if is_unique_constraint_error(&msg) {
                        return Ok(false);
                    }
                    return Err(ServerError::Storage(msg));
                }
                for stmt in statements {
                    if let Err(err) = tx.execute_batch(stmt) {
                        let _ = tx.rollback();
                        return Err(ServerError::Storage(format!("migration {id}: {err}")));
                    }
                }
                tx.commit()
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                Ok(true)
            }
        }

        let migrations_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../rightkit-vault-sync-worker/migrations");
        let migration_files: Vec<(String, String)> = [
            "0001_init.sql",
            "0002_erase_and_compaction.sql",
            "0003_account_log.sql",
            "0004_pair_and_recovery.sql",
            "0005_single_owner_claim.sql",
            "0006_file_ledger.sql",
            "0007_deployment_secrets.sql",
            "0008_file_tombstones.sql",
        ]
        .iter()
        .map(
            |name| -> core::result::Result<(String, String), Box<dyn std::error::Error>> {
                let sql = std::fs::read_to_string(migrations_dir.join(name))?;
                Ok(((*name).to_owned(), sql))
            },
        )
        .collect::<core::result::Result<_, _>>()?;

        let temp = TempDbDir::new("simultaneous-first-requests")?;
        let db_path = temp.db_path();
        {
            let conn = Connection::open(&db_path)?;
            conn.busy_timeout(std::time::Duration::from_secs(5))?;
            conn.execute_batch("PRAGMA journal_mode = WAL;")?;
        }

        let barrier = Arc::new(Barrier::new(2));
        let run_first_request = |candidate: String, now_ms: i64| {
            let path = db_path.clone();
            let migs = migration_files.clone();
            let b = Arc::clone(&barrier);
            std::thread::spawn(move || -> core::result::Result<(usize, String), String> {
                let conn = Connection::open(&path).map_err(|e| e.to_string())?;
                conn.busy_timeout(std::time::Duration::from_secs(5))
                    .map_err(|e| e.to_string())?;
                let exec = SqliteBatchExecutor {
                    conn: Mutex::new(conn),
                };
                let pairs: Vec<(&str, &str)> =
                    migs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

                // Synchronize both threads right before their first-start migration + secret bootstrap.
                b.wait();
                let applied_by_me = block_on(run_migrations_once(&exec, &pairs, now_ms))
                    .map_err(|e| e.to_string())?;

                let conn = exec.conn.lock().map_err(|_| "lock poisoned".to_owned())?;
                conn.execute(
                    "INSERT INTO v2_deployment_secrets (singleton, jwt_secret, created_at)
                     VALUES (1, ?1, ?2)
                     ON CONFLICT (singleton) DO NOTHING",
                    params![candidate, now_ms],
                )
                .map_err(|e| e.to_string())?;
                let secret: String = conn
                    .query_row(
                        "SELECT jwt_secret FROM v2_deployment_secrets WHERE singleton = 1",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                Ok((applied_by_me, secret))
            })
        };

        let cand_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned();
        let cand_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned();
        let t1 = run_first_request(cand_a.clone(), 1_700_000_000_001);
        let t2 = run_first_request(cand_b.clone(), 1_700_000_000_002);

        let (applied_a, sec_a) = t1.join().map_err(|_| "thread 1 panicked")??;
        let (applied_b, sec_b) = t2.join().map_err(|_| "thread 2 panicked")??;

        // Across both simultaneous first requests, each of the 8 migrations ran strictly ONCE.
        assert_eq!(applied_a + applied_b, 8);
        // Both simultaneous first requests converged on the exact same single winning secret.
        assert_eq!(sec_a, sec_b);
        assert!(sec_a == cand_a || sec_a == cand_b);

        let verify_conn = Connection::open(&db_path)?;
        let mig_count: i64 =
            verify_conn.query_row("SELECT COUNT(*) FROM _rk_migrations", [], |r| r.get(0))?;
        assert_eq!(mig_count, 8);
        let secret_count: i64 =
            verify_conn.query_row("SELECT COUNT(*) FROM v2_deployment_secrets", [], |r| {
                r.get(0)
            })?;
        assert_eq!(secret_count, 1);

        // Verify Wrangler `d1_migrations` takeover adopts existing IDs and only runs remaining ones.
        let wrangler_temp = TempDbDir::new("wrangler-takeover")?;
        let wrangler_path = wrangler_temp.db_path();
        {
            let conn = Connection::open(&wrangler_path)?;
            conn.execute_batch(
                "CREATE TABLE d1_migrations (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT UNIQUE, applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP);",
            )?;
            for (name, sql) in migration_files.iter().take(6) {
                conn.execute_batch(sql)?;
                conn.execute(
                    "INSERT INTO d1_migrations (name) VALUES (?1)",
                    params![name],
                )?;
            }
            let exec = SqliteBatchExecutor {
                conn: Mutex::new(conn),
            };
            let pairs: Vec<(&str, &str)> = migration_files
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let newly_applied = block_on(run_migrations_once(&exec, &pairs, 1_700_000_000_010))?;
            assert_eq!(
                newly_applied, 2,
                "only 0007_deployment_secrets.sql and 0008_file_tombstones.sql should run after wrangler takeover"
            );
        }

        let store = SqliteSyncStore::open(&db_path)?;
        let loaded = block_on(store.load_or_create_jwt_secret(
            "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
            1_700_000_000_003,
        ))?;
        assert_eq!(loaded, sec_a);
        Ok(())
    }
}
