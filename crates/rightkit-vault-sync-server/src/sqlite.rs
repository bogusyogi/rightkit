//! Native SQLite [`SyncStore`] implementation (`sqlite` feature) sharing the exact
//! `0003_account_log.sql` table schema (`v2_roster`, `v2_devices`, `v2_log`) with Cloudflare D1.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;
use rightkit_db::{
    rusqlite::{params, Connection, OptionalExtension, TransactionBehavior},
    DbOptions, DurabilityProfile,
};
use rightkit_vault_sync::{Action, DeviceId, Hash, Roster, RosterEntry, ZERO_HASH};

use crate::auth::Scope;
use crate::error::{Result, ServerError};
use crate::service::MAX_SEQUENCE;
use crate::store::{
    decode_hash_hex, decode_stored_op, encode_hash_hex, AdmissionSnapshot, AppendRosterResult,
    AppendRowResult, CallerDeviceState, ClaimOwnerResult, DeviceRecord, DeviceSessionLookup,
    LogHead, LogSnapshot, NewLogRow, RosterAppendSnapshot, RosterHead, RosterPage, StoredLogRow,
    SyncStore, MAX_ROSTER_ENTRIES,
};

/// Schema subset from `packages/sync-worker/migrations/` (`0001`..`0005`).
const SCHEMA_V2_LOG_SQL: &str = "
CREATE TABLE IF NOT EXISTS rate_limits (
  app          TEXT    NOT NULL,
  account_id   TEXT    NOT NULL,
  window_start INTEGER NOT NULL,
  count        INTEGER NOT NULL,
  PRIMARY KEY (app, account_id, window_start)
);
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
CREATE TABLE IF NOT EXISTS v2_throttle (
  scope        TEXT    NOT NULL,
  key          TEXT    NOT NULL,
  window_start INTEGER NOT NULL,
  count        INTEGER NOT NULL DEFAULT 0,
  strikes      INTEGER NOT NULL DEFAULT 0,
  until        INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (scope, key, window_start)
);
";

/// SQLite-backed [`SyncStore`] for the native self-host carrier.
pub struct SqliteSyncStore {
    conn: Mutex<Connection>,
}

impl SqliteSyncStore {
    /// Open or create a durable SQLite database with the `0003_account_log.sql` schema.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let mut opts = DbOptions::new(path);
        opts.durability = DurabilityProfile::Full;
        opts.foreign_keys = true;
        let conn = opts
            .open_writer()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        conn.execute_batch(SCHEMA_V2_LOG_SQL)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Open an in-memory SQLite database with the `0003_account_log.sql` schema (for tests).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(|e| ServerError::Storage(e.to_string()))?;
        conn.execute_batch(SCHEMA_V2_LOG_SQL)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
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

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| ServerError::Storage("sqlite lock poisoned".to_owned()))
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

#[async_trait(?Send)]
impl SyncStore for SqliteSyncStore {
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

        let owner_inserted: Option<i64> = tx
            .query_row(
                "INSERT INTO v2_deployment_owner (singleton, app, account_id, root_device, claimed_at)
                 SELECT 1, ?1, ?2, ?3, ?4
                 WHERE NOT EXISTS (SELECT 1 FROM v2_deployment_owner WHERE singleton = 1)
                   AND NOT EXISTS (SELECT 1 FROM v2_roster)
                   AND NOT EXISTS (SELECT 1 FROM v2_devices)
                 ON CONFLICT (singleton) DO NOTHING
                 RETURNING singleton",
                params![scope.app(), scope.account(), entry.device.as_str(), now_ms],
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

        let inserted: Option<i64> = tx
            .query_row(
                "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
                 WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2)
                   AND ?5 = COALESCE((SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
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
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if inserted.is_none() {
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
        tx.execute(
            "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
             VALUES (?1, 'device', ?2, ?3, ?4, 0, ?5, ?6)",
            params![
                challenge_hex,
                scope.app(),
                scope.account(),
                device.as_str(),
                created_at,
                expires_at,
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

        let inserted = conn
            .query_row(
                "INSERT INTO v2_log (app, account_id, seq, op_id, link, prev_link, device, size_bytes, bytes_cum, op, ciphertext, created_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                        COALESCE((SELECT bytes_cum FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), 0) + ?8,
                        ?9, ?10, ?11
                 WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_log WHERE app = ?1 AND account_id = ?2)
                   AND ?6 = COALESCE((SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
                   AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?7 AND revoked_seq IS NULL)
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
                ],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| ServerError::Storage(e.to_string()))?;

        if inserted.is_some() {
            return Ok(AppendRowResult::Accepted);
        }

        // Resolve why the conditional insert did not land: duplicate op_id, revoked device, or concurrent writer.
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
        cfg.recovery_app = "ward".to_owned();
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

        let barrier = Barrier::new(2);
        let (res_a, res_b) = std::thread::scope(|s| {
            let t1 = s.spawn(|| {
                barrier.wait();
                block_on(store_a.append_roster_entry(&scope, &e2, &h2, &j2, 1_700_000_000_001))
            });
            let t2 = s.spawn(|| {
                barrier.wait();
                block_on(store_b.append_roster_entry(&scope, &e3, &h3, &j3, 1_700_000_000_001))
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
}
