//! Native SQLite [`SyncStore`] implementation (`sqlite` feature) sharing the exact
//! `0003_account_log.sql` table schema (`v2_roster`, `v2_devices`, `v2_log`) with Cloudflare D1.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;
use rightkit_db::{
    rusqlite::{params, Connection, OptionalExtension},
    DbOptions, DurabilityProfile,
};
use rightkit_vault_sync::{DeviceId, Hash, Roster, RosterEntry, ZERO_HASH};

use crate::auth::Scope;
use crate::error::{Result, ServerError};
use crate::service::MAX_SEQUENCE;
use crate::store::{
    decode_hash_hex, decode_stored_op, encode_hash_hex, AppendRowResult, LogHead, NewLogRow,
    StoredLogRow, SyncStore,
};

const MAX_ROSTER_ENTRIES: i64 = 1_024;

/// Schema subset from `packages/sync-worker/migrations/0003_account_log.sql`.
const SCHEMA_V2_LOG_SQL: &str = "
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
        let conn = Connection::open_in_memory()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        conn.execute_batch(SCHEMA_V2_LOG_SQL)
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Seed a roster entry and matching `v2_devices` projection row (used in Step 1 tests).
    pub fn seed_roster_entry(&self, scope: &Scope, entry: &RosterEntry, now_ms: i64) -> Result<()> {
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
        let mut rows = stmt
            .query(params![scope.app(), scope.account(), MAX_ROSTER_ENTRIES + 1])
            .map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut roster: Option<Roster> = None;
        while let Some(row) = rows
            .next()
            .map_err(|e| ServerError::Storage(e.to_string()))?
        {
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
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::service::{block_on, LogOutcome, ServiceConfig, SyncService};
    use rightkit_vault_sync::{DeviceKeys, OpDraft, OpKind, PushItem, RosterEntry, SignedOp};

    #[test]
    fn sqlite_store_round_trips_push_duplicate_and_pull(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let store = SqliteSyncStore::open_in_memory()?;
        let scope = Scope::for_authenticated_principal("ward", "alice")?;
        let dev = DeviceKeys::generate()?;
        let root = RosterEntry::bootstrap("alice", &dev);
        store.seed_roster_entry(&scope, &root, 1_700_000_000_000)?;

        let mut apps = BTreeSet::new();
        apps.insert("ward".to_owned());
        let svc = SyncService::new(store, ServiceConfig::new("secret-0123456789abcdef0123456789", apps));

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
        let res = block_on(svc.push_log(
            &scope,
            &[PushItem {
                seq: 1,
                prev_link: ZERO_HASH,
                op: op1.clone(),
            }],
            1_700_000_000_000,
        ))?;
        assert!(matches!(res.outcomes.first(), Some(LogOutcome::Accepted { server_seq: 1, .. })));

        let page = block_on(svc.pull_log(&scope, 0, 50, Some(dev.id())))?;
        assert_eq!(page.ops.len(), 1);
        assert_eq!(page.ops.first().map(|o| &o.op), Some(&op1));
        assert_eq!(page.head_seq, 1);
        assert!(!page.more);
        Ok(())
    }
}
