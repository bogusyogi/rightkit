//! Cloudflare D1 [`SyncStore`] implementation targeting `0003_account_log.sql`
//! (`v2_roster`, `v2_devices`, `v2_log`).

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::migrations::EMBEDDED_MIGRATIONS;
use async_trait::async_trait;
use js_sys::Uint8Array;
use rightkit_vault_sync::{
    Action, DeviceId, Hash, Roster, RosterEntry, SignedCheckpoint, ZERO_HASH,
};
use rightkit_vault_sync_server::compaction::sql as compaction_sql;
use rightkit_vault_sync_server::worker_auth::{sql as auth_sql, PROOF_LEVEL_MEMORY_MS};
use rightkit_vault_sync_server::{
    decode_hash_hex, decode_stored_op, encode_hash_hex, is_unique_constraint_error,
    run_migrations_once, AdmissionSnapshot, AppendRosterResult, AppendRowResult, CallerDeviceState,
    CallerGuard, CheckpointDeviceState, CheckpointPrefetch, ClaimOwnerResult, CompactionStore,
    CompleteRecoveryEnrollInput, DeviceRecord, DeviceSessionLookup, EraseDbCounts, EraseState,
    LogHead, LogSnapshot, MigrationBatchExecutor, NewLogRow, OpenPairSlotResult, PairMessageRow,
    PairSlotRow, PendingZoneWrite, PostPairMessageInput, PostPairMessageResult, PrepareZoneResult,
    PruneReport, PutCheckpointResult, RecoveryBundleData, RecoveryChallengeConsumed, RecoveryRow,
    RecoverySessionRow, RegisterRecoveryInput, RegisterRecoveryResult, Result,
    RosterAppendSnapshot, RosterHead, RosterPage, RosterWriteGuard, Scope, ServerError,
    StoredCheckpointRow, StoredLogRow, StoredV1Record, SyncStore, ZoneCommitResult, ZoneInfo,
    ZoneSavePolicy, ZoneSavePrefetch, ZoneWriteOutcome, CREATE_MIGRATIONS_TABLE_SQL,
    MAX_ROSTER_ENTRIES, MAX_SEQUENCE,
};
use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::Deserialize;
use wasm_bindgen::JsValue;
use worker::D1Database;

static MIGRATED: AtomicBool = AtomicBool::new(false);

/// Cloudflare D1-backed [`SyncStore`].
pub struct D1SyncStore {
    db: D1Database,
}

impl D1SyncStore {
    pub fn new(db: D1Database) -> Self {
        Self { db }
    }

    pub(crate) fn db(&self) -> &D1Database {
        &self.db
    }

    /// Apply all embedded D1 migrations once via [`run_migrations_once`] on first isolate start
    /// (single-owner deployments only). Each migration runs in ONE D1 `db.batch(...)` transaction
    /// starting with `INSERT INTO _rk_migrations` so simultaneous cold starts never execute DDL twice.
    pub async fn ensure_migrated(&self, now_ms: i64) -> Result<()> {
        if MIGRATED.load(Ordering::Acquire) {
            return Ok(());
        }
        let _ = run_migrations_once(self, EMBEDDED_MIGRATIONS, now_ms).await?;
        MIGRATED.store(true, Ordering::Release);
        Ok(())
    }
}

#[async_trait(?Send)]
impl MigrationBatchExecutor for D1SyncStore {
    async fn ensure_tracking_table(&self) -> Result<()> {
        self.db
            .prepare(CREATE_MIGRATIONS_TABLE_SQL)
            .run()
            .await
            .map_err(d1_err)?;
        Ok(())
    }

    async fn adopt_wrangler_migrations(&self, now_ms: i64) -> Result<()> {
        let found: Option<CountRow> = self
            .db
            .prepare(
                "SELECT COUNT(*) AS n FROM sqlite_master WHERE type = 'table' AND name = 'd1_migrations'",
            )
            .first(None)
            .await
            .map_err(d1_err)?;
        if found.is_some_and(|r| r.n.0 > 0) {
            self.db
                .prepare(
                    "INSERT OR IGNORE INTO _rk_migrations (id, applied_at)
                     SELECT name, ?1 FROM d1_migrations",
                )
                .bind(&[d1_i64(now_ms)?])
                .map_err(d1_err)?
                .run()
                .await
                .map_err(d1_err)?;
        }
        Ok(())
    }

    async fn applied_migrations(&self) -> Result<BTreeSet<String>> {
        let rows: Vec<MigrationIdRow> = self
            .db
            .prepare("SELECT id FROM _rk_migrations")
            .all()
            .await
            .map_err(d1_err)?
            .results()
            .map_err(d1_err)?;
        Ok(rows.into_iter().map(|r| r.id).collect())
    }

    async fn apply_migration_batch(
        &self,
        id: &str,
        statements: &[String],
        now_ms: i64,
    ) -> Result<bool> {
        let mut batch = Vec::with_capacity(statements.len().saturating_add(1));
        batch.push(
            self.db
                .prepare("INSERT INTO _rk_migrations (id, applied_at) VALUES (?1, ?2)")
                .bind(&[JsValue::from_str(id), d1_i64(now_ms)?])
                .map_err(d1_err)?,
        );
        for stmt in statements {
            batch.push(self.db.prepare(stmt.as_str()));
        }
        match self.db.batch(batch).await {
            Ok(_) => Ok(true),
            Err(err) => {
                let msg = err.to_string();
                if is_unique_constraint_error(&msg) {
                    Ok(false)
                } else {
                    Err(ServerError::Storage(msg))
                }
            }
        }
    }
}

pub(crate) fn d1_err(err: worker::Error) -> ServerError {
    ServerError::Storage(err.to_string())
}

/// Bind a non-negative integer within JS's exact 53-bit integer range (D1 does not support BigInt).
pub(crate) fn d1_u64(v: u64) -> Result<JsValue> {
    if v > MAX_SEQUENCE {
        return Err(ServerError::Corrupt);
    }
    Ok(JsValue::from_f64(v as f64))
}

pub(crate) fn d1_i64(v: i64) -> Result<JsValue> {
    if v.unsigned_abs() > MAX_SEQUENCE {
        return Err(ServerError::Corrupt);
    }
    Ok(JsValue::from_f64(v as f64))
}

/// Bind nullable SQLite `BLOB`: `NULL` when empty (tombstone), native JS `Uint8Array` otherwise.
fn d1_blob(bytes: &[u8]) -> JsValue {
    if bytes.is_empty() {
        JsValue::null()
    } else {
        JsValue::from(Uint8Array::from(bytes))
    }
}

/// Bind optional SQLite `BLOB` preserving empty non-null byte slices (`Some(&[])`).
fn d1_blob_opt(bytes: Option<&[u8]>) -> JsValue {
    match bytes {
        Some(b) => JsValue::from(Uint8Array::from(b)),
        None => JsValue::null(),
    }
}

/// Deserializes a D1 integer column safely whether JS delivers an integer or an integral `f64`.
#[derive(Clone, Copy, Debug)]
struct D1U64(u64);

impl<'de> Deserialize<'de> for D1U64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> core::result::Result<Self, D::Error> {
        struct U64Visitor;
        impl Visitor<'_> for U64Visitor {
            type Value = D1U64;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a non-negative 53-bit integer from D1")
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> core::result::Result<D1U64, E> {
                if v > MAX_SEQUENCE {
                    return Err(E::custom("integer exceeds MAX_SEQUENCE"));
                }
                Ok(D1U64(v))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> core::result::Result<D1U64, E> {
                let n = u64::try_from(v).map_err(|_| E::custom("negative D1 integer"))?;
                self.visit_u64(n)
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> core::result::Result<D1U64, E> {
                if !v.is_finite() || v < 0.0 || v.fract() != 0.0 || v > MAX_SEQUENCE as f64 {
                    return Err(E::custom("non-integral or out-of-range D1 number"));
                }
                let n = format!("{v:.0}")
                    .parse::<u64>()
                    .map_err(|_| E::custom("failed to parse integral D1 number"))?;
                Ok(D1U64(n))
            }
        }
        deserializer.deserialize_any(U64Visitor)
    }
}

/// Deserializes a nullable D1 `BLOB` column whether D1 yields `null`, a JS byte `Array`, or a `Uint8Array`.
#[derive(Debug, Default)]
struct D1Blob(Option<Vec<u8>>);

impl<'de> Deserialize<'de> for D1Blob {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> core::result::Result<Self, D::Error> {
        struct BlobVisitor;
        impl<'de> Visitor<'de> for BlobVisitor {
            type Value = D1Blob;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("null, a byte array, or bytes from D1 BLOB")
            }

            fn visit_none<E: de::Error>(self) -> core::result::Result<D1Blob, E> {
                Ok(D1Blob(None))
            }

            fn visit_unit<E: de::Error>(self) -> core::result::Result<D1Blob, E> {
                Ok(D1Blob(None))
            }

            fn visit_some<D: Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> core::result::Result<D1Blob, D::Error> {
                deserializer.deserialize_any(self)
            }

            fn visit_bytes<E: de::Error>(self, v: &[u8]) -> core::result::Result<D1Blob, E> {
                Ok(D1Blob(Some(v.to_vec())))
            }

            fn visit_byte_buf<E: de::Error>(self, v: Vec<u8>) -> core::result::Result<D1Blob, E> {
                Ok(D1Blob(Some(v)))
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> core::result::Result<D1Blob, A::Error> {
                let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(byte) = seq.next_element::<u8>()? {
                    out.push(byte);
                }
                Ok(D1Blob(Some(out)))
            }
        }
        deserializer.deserialize_option(BlobVisitor)
    }
}

#[derive(Deserialize)]
struct RosterRow {
    seq: D1U64,
    entry: String,
}

#[derive(Deserialize)]
struct HeadRow {
    seq: D1U64,
    link: String,
    bytes_cum: D1U64,
}

#[derive(Deserialize)]
struct FloorRow {
    device: String,
    ck_seq: D1U64,
}

#[derive(Deserialize)]
struct LinkRow {
    link: String,
}

#[derive(Deserialize)]
struct SeqLinkRow {
    seq: D1U64,
    link: String,
}

#[derive(Deserialize)]
struct SeqOnlyRow {
    seq: D1U64,
}

#[derive(Deserialize)]
struct RevokedRow {
    revoked_seq: D1U64,
}

#[derive(Deserialize)]
struct LogPageRow {
    seq: D1U64,
    op: String,
    #[serde(default)]
    ciphertext: D1Blob,
}

#[derive(Deserialize)]
struct ErasedRow {
    erased_at: D1U64,
}

#[derive(Deserialize)]
struct CountRow {
    n: D1U64,
}

#[derive(Deserialize)]
struct OwnerRow {
    app: String,
    account_id: String,
}

#[derive(Deserialize)]
struct SecretRow {
    jwt_secret: String,
}

#[derive(Deserialize)]
struct MigrationIdRow {
    id: String,
}

#[derive(Deserialize)]
struct AdmitDeviceRow {
    known: D1U64,
    active: D1U64,
}

#[derive(Deserialize)]
struct DeviceKeyRow {
    device: String,
    sign_key: String,
    #[serde(default)]
    revoked_seq: Option<D1U64>,
    ck_seq: D1U64,
}

#[derive(Deserialize)]
struct ExistingOpRow {
    op_id: String,
    seq: D1U64,
    link: String,
}

#[derive(Deserialize)]
struct RateCountRow {
    count: D1U64,
}

#[derive(Deserialize)]
struct SingletonRow {
    singleton: D1U64,
}

#[derive(Deserialize)]
struct DeviceOnlyRow {
    device: String,
}

#[derive(Deserialize)]
struct RosterHeadRow {
    seq: D1U64,
    hash: String,
    #[serde(default)]
    log_seq: Option<D1U64>,
}

#[derive(Deserialize)]
struct HashOnlyRow {
    hash: String,
}

#[derive(Deserialize)]
struct EntryOnlyRow {
    entry: String,
}

#[derive(Deserialize)]
struct HitRow {
    hit: D1U64,
}

#[derive(Deserialize)]
struct ExpiresAtRow {
    expires_at: D1U64,
}

#[derive(Deserialize)]
struct SignKeyRow {
    sign_key: String,
}

#[derive(Deserialize)]
struct CheckpointDevRow {
    #[serde(default)]
    revoked_seq: Option<D1U64>,
    sign_key: String,
    ck_counter: D1U64,
    ck_seq: D1U64,
    #[serde(default)]
    ck_body: Option<String>,
}

#[derive(Deserialize)]
struct CkCounterOnlyRow {
    ck_counter: D1U64,
}

#[derive(Deserialize)]
struct CkAfterRow {
    ck_counter: D1U64,
    ck_seq: D1U64,
    #[serde(default)]
    ck_body: Option<String>,
    #[serde(default)]
    revoked_seq: Option<D1U64>,
}

#[derive(Deserialize)]
struct StoredCkRow {
    device: String,
    ck_seq: D1U64,
    ck_body: String,
}

#[derive(Deserialize)]
struct SlotOnlyRow {
    slot: String,
}

#[derive(Deserialize)]
struct PairSlotFullRow {
    slot: String,
    app: String,
    account_id: String,
    secret_hash: String,
    expires_at: D1U64,
    next_n: D1U64,
    has_request: D1U64,
}

#[derive(Deserialize)]
struct PairMsgRow {
    n: D1U64,
    sender: String,
    kind: String,
    body: String,
}

#[derive(Deserialize)]
struct StrikesRow {
    strikes: D1U64,
}

#[derive(Deserialize)]
struct WebAuthnOnlyRow {
    webauthn: String,
}

#[derive(Deserialize)]
struct RecoveryD1Row {
    verifier: String,
    generation: D1U64,
    state: String,
    meta: String,
    statements: String,
    webauthn: String,
}

#[derive(Deserialize)]
struct SessionD1Row {
    account_id: String,
    generation: D1U64,
}

#[derive(Deserialize)]
struct GenerationOnlyRow {
    generation: D1U64,
}

#[derive(Deserialize)]
struct ZoneOnlyRow {
    zone: String,
}

#[derive(Deserialize)]
struct ZoneInfoRow {
    last_seq: D1U64,
    floor_seq: D1U64,
}

#[derive(Deserialize)]
struct V1RecordD1Row {
    name: String,
    #[serde(rename = "type")]
    record_type: String,
    seq: D1U64,
    version: D1U64,
    updated_at: D1U64,
    #[serde(default)]
    deleted_at: Option<D1U64>,
    #[serde(default)]
    enc: D1Blob,
    #[serde(default)]
    r2_key: Option<String>,
    size_bytes: D1U64,
    #[serde(default)]
    compacted_at: Option<D1U64>,
}

#[derive(Deserialize)]
struct VersionSeqRow {
    version: D1U64,
    seq: D1U64,
}

fn d1_to_i64(v: D1U64) -> Result<i64> {
    i64::try_from(v.0).map_err(|_| ServerError::Corrupt)
}

fn v1_record_from_d1(row: V1RecordD1Row) -> Result<StoredV1Record> {
    Ok(StoredV1Record {
        name: row.name,
        record_type: row.record_type,
        seq: row.seq.0,
        version: row.version.0,
        updated_at: d1_to_i64(row.updated_at)?,
        deleted_at: row.deleted_at.map(d1_to_i64).transpose()?,
        enc: row.enc.0,
        r2_key: row.r2_key,
        size_bytes: row.size_bytes.0,
        compacted_at: row.compacted_at.map(d1_to_i64).transpose()?,
    })
}

fn pair_slot_from_d1(row: PairSlotFullRow) -> Result<PairSlotRow> {
    Ok(PairSlotRow {
        slot: row.slot,
        app: row.app,
        account_id: row.account_id,
        secret_hash: decode_hash_hex(&row.secret_hash)?,
        expires_at: d1_to_i64(row.expires_at)?,
        next_n: row.next_n.0,
        has_request: row.has_request.0 != 0,
    })
}

fn recovery_from_d1(row: RecoveryD1Row) -> Result<RecoveryRow> {
    Ok(RecoveryRow {
        verifier: decode_hash_hex(&row.verifier)?,
        generation: row.generation.0,
        state: row.state,
        meta: row.meta,
        statements: row.statements,
        webauthn: row.webauthn,
    })
}

#[async_trait(?Send)]
impl SyncStore for D1SyncStore {
    fn file_ledger(&self) -> &dyn rightkit_vault_sync_server::FileLedger {
        self
    }

    async fn load_roster(&self, scope: &Scope) -> Result<Option<Roster>> {
        let limit = u64::try_from(MAX_ROSTER_ENTRIES.saturating_add(1))
            .map_err(|_| ServerError::Corrupt)?;
        let stmt = self
            .db
            .prepare(
                "SELECT seq, entry FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq ASC LIMIT ?3",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(limit)?,
            ])
            .map_err(d1_err)?;
        let res = stmt.all().await.map_err(d1_err)?;
        let rows: Vec<RosterRow> = res.results().map_err(d1_err)?;
        if rows.len() > MAX_ROSTER_ENTRIES {
            return Err(ServerError::Corrupt);
        }

        let mut roster: Option<Roster> = None;
        for row in rows {
            let entry: RosterEntry = serde_json::from_str(&row.entry)
                .map_err(|e| ServerError::Encoding(e.to_string()))?;
            if entry.seq != row.seq.0 {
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
        let erased_stmt = self
            .db
            .prepare("SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;

        let rate_stmt = self
            .db
            .prepare(
                "INSERT INTO rate_limits (app, account_id, window_start, count)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (app, account_id, window_start) DO UPDATE SET count = count + excluded.count
                 RETURNING count",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_i64(rate_window_start)?,
                d1_u64(rate_cost)?,
            ])
            .map_err(d1_err)?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let dev_param = caller_device.map_or("", DeviceId::as_str);
        let devices_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS known,
                        COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0) AS active
                 FROM v2_devices WHERE app = ?1 AND account_id = ?2",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(dev_param),
            ])
            .map_err(d1_err)?;

        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let pending_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS n FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
            )
            .bind(&[JsValue::from_str(&acct_key)])
            .map_err(d1_err)?;

        let mut stmts = Vec::with_capacity(if check_owner { 5 } else { 4 });
        stmts.push(erased_stmt);
        stmts.push(rate_stmt);
        stmts.push(devices_stmt);
        stmts.push(pending_stmt);
        if check_owner {
            stmts
                .push(self.db.prepare(
                    "SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1",
                ));
        }

        let results = self.db.batch(stmts).await.map_err(d1_err)?;

        let erased_rows: Vec<ErasedRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let erased_at = erased_rows
            .into_iter()
            .next()
            .map(|r| i64::try_from(r.erased_at.0).map_err(|_| ServerError::Corrupt))
            .transpose()?;

        let rate_rows: Vec<RateCountRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let rate_count = rate_rows
            .into_iter()
            .next()
            .map_or(rate_cost, |r| r.count.0);

        let dev_rows: Vec<AdmitDeviceRow> = results
            .get(2)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let (known, active) = dev_rows
            .into_iter()
            .next()
            .map_or((0, 0), |r| (r.known.0, r.active.0));

        let pending_rows: Vec<CountRow> = results
            .get(3)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let erase_pending = pending_rows.into_iter().next().is_some_and(|r| r.n.0 > 0);

        let owner = if check_owner {
            let owner_rows: Vec<OwnerRow> = results
                .get(4)
                .ok_or(ServerError::Corrupt)?
                .results()
                .map_err(d1_err)?;
            owner_rows.into_iter().next().map(|r| (r.app, r.account_id))
        } else {
            None
        };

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
        let stmt = self
            .db
            .prepare(
                "INSERT INTO v2_throttle (scope, key, window_start, count) VALUES (?1, ?2, ?3, 1)
                 ON CONFLICT (scope, key, window_start) DO UPDATE SET count = count + 1
                 RETURNING count",
            )
            .bind(&[
                JsValue::from_str(scope_name),
                JsValue::from_str(key),
                d1_i64(window_start)?,
            ])
            .map_err(d1_err)?;
        let found: Option<RateCountRow> = stmt.first(None).await.map_err(d1_err)?;
        Ok(found.map_or(1, |r| r.count.0))
    }

    async fn claim_owner(
        &self,
        scope: &Scope,
        entry: &RosterEntry,
        hash: &Hash,
        entry_json: &str,
        now_ms: i64,
    ) -> Result<ClaimOwnerResult> {
        let hash_hex = encode_hash_hex(hash);
        let zero_hex = encode_hash_hex(&ZERO_HASH);
        let sign_key_hex = encode_hash_hex(&entry.sign_key);

        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let owner_stmt = self
            .db
            .prepare(
                "INSERT INTO v2_deployment_owner (singleton, app, account_id, root_device, claimed_at)
                 SELECT 1, ?1, ?2, ?3, ?4
                 WHERE NOT EXISTS (SELECT 1 FROM v2_deployment_owner WHERE singleton = 1)
                   AND NOT EXISTS (SELECT 1 FROM v2_roster)
                   AND NOT EXISTS (SELECT 1 FROM v2_devices)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?5 AND window_start = 0)
                 ON CONFLICT (singleton) DO NOTHING
                 RETURNING singleton",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(entry.device.as_str()),
                d1_i64(now_ms)?,
                JsValue::from_str(&acct_key),
            ])
            .map_err(d1_err)?;

        let roster_stmt = self
            .db
            .prepare(
                "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                 SELECT ?1, ?2, 1, ?4, ?5, 'Enroll', ?3, ?3, 0, ?6, ?7
                 WHERE EXISTS (
                     SELECT 1 FROM v2_deployment_owner
                     WHERE singleton = 1 AND app = ?1 AND account_id = ?2 AND root_device = ?3
                 )
                   AND NOT EXISTS (SELECT 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = 1)
                 ON CONFLICT DO NOTHING
                 RETURNING seq",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(entry.device.as_str()),
                JsValue::from_str(&hash_hex),
                JsValue::from_str(&zero_hex),
                JsValue::from_str(entry_json),
                d1_i64(now_ms)?,
            ])
            .map_err(d1_err)?;

        let device_stmt = self
            .db
            .prepare(
                "INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq)
                 SELECT ?1, ?2, ?3, ?5, 1
                 WHERE EXISTS (
                     SELECT 1 FROM v2_roster
                     WHERE app = ?1 AND account_id = ?2 AND seq = 1 AND hash = ?4
                 )
                 ON CONFLICT (app, account_id, device) DO NOTHING
                 RETURNING device",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(entry.device.as_str()),
                JsValue::from_str(&hash_hex),
                JsValue::from_str(&sign_key_hex),
            ])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![owner_stmt, roster_stmt, device_stmt])
            .await
            .map_err(d1_err)?;

        let owner_rows: Vec<SingletonRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let roster_rows: Vec<SeqOnlyRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let device_rows: Vec<DeviceOnlyRow> = results
            .get(2)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;

        let owner_landed = owner_rows.iter().any(|r| r.singleton.0 == 1);
        let roster_landed = roster_rows.iter().any(|r| r.seq.0 == 1);
        let device_landed = device_rows
            .iter()
            .any(|r| r.device == entry.device.as_str());

        if !owner_landed || !roster_landed || !device_landed {
            if owner_landed {
                let cleanup = self
                    .db
                    .prepare(
                        "DELETE FROM v2_deployment_owner
                         WHERE singleton = 1 AND app = ?1 AND account_id = ?2 AND root_device = ?3",
                    )
                    .bind(&[
                        JsValue::from_str(scope.app()),
                        JsValue::from_str(scope.account()),
                        JsValue::from_str(entry.device.as_str()),
                    ])
                    .map_err(d1_err)?;
                let _ = cleanup.run().await;
            }
            return Ok(ClaimOwnerResult::AlreadyClaimed);
        }
        Ok(ClaimOwnerResult::Claimed)
    }

    async fn list_roster_page(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<RosterPage> {
        let fetch_limit =
            u64::try_from(limit.saturating_add(1)).map_err(|_| ServerError::Corrupt)?;
        let head_stmt = self
            .db
            .prepare(
                "SELECT seq, hash FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let rows_stmt = self
            .db
            .prepare(
                "SELECT entry FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 AND seq > ?3 ORDER BY seq ASC LIMIT ?4",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(after)?,
                d1_u64(fetch_limit)?,
            ])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![head_stmt, rows_stmt])
            .await
            .map_err(d1_err)?;
        let head_rows: Vec<RosterHeadRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let (head_seq, head_hash) = match head_rows.into_iter().next() {
            Some(row) => {
                let max_entries =
                    u64::try_from(MAX_ROSTER_ENTRIES).map_err(|_| ServerError::Corrupt)?;
                if row.seq.0 > max_entries {
                    return Err(ServerError::Corrupt);
                }
                (row.seq.0, decode_hash_hex(&row.hash)?)
            }
            None => (0, ZERO_HASH),
        };

        let raw_rows: Vec<EntryOnlyRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let more = raw_rows.len() > limit;
        let mut entries = Vec::with_capacity(raw_rows.len().min(limit));
        for row in raw_rows.into_iter().take(limit) {
            let val: serde_json::Value = serde_json::from_str(&row.entry)
                .map_err(|e| ServerError::Encoding(e.to_string()))?;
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
        let head_stmt = self
            .db
            .prepare(
                "SELECT seq, hash, log_seq FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;

        let at_seq_stmt = self
            .db
            .prepare("SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(entry.seq)?,
            ])
            .map_err(d1_err)?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let dev_stmt = self
            .db
            .prepare(
                "SELECT device, sign_key, revoked_seq, ck_seq FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND (device = ?3 OR device = ?4)",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(entry.signer.as_str()),
                JsValue::from_str(entry.device.as_str()),
            ])
            .map_err(d1_err)?;

        let log_stmt = self
            .db
            .prepare("SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(entry.log_seq)?,
            ])
            .map_err(d1_err)?;

        let active_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS n FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND revoked_seq IS NULL",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;

        let sign_key_hex = encode_hash_hex(&entry.sign_key);
        // As the stored entry's JSON writes it.
        let enc_key_hex = serde_json::to_value(&entry.enc_key)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or(ServerError::Corrupt)?;
        let reuse_stmt = self
            .db
            .prepare(
                "SELECT 1 AS hit FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 AND action = 'Enroll'
                   AND (json_extract(entry, '$.sign_key') = ?3
                        OR json_extract(entry, '$.enc_key') = ?4)
                 LIMIT 1",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(&sign_key_hex),
                JsValue::from_str(&enc_key_hex),
            ])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![
                head_stmt,
                at_seq_stmt,
                dev_stmt,
                log_stmt,
                active_stmt,
                reuse_stmt,
            ])
            .await
            .map_err(d1_err)?;

        let head_rows: Vec<RosterHeadRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let head = match head_rows.into_iter().next() {
            Some(row) => RosterHead {
                seq: row.seq.0,
                hash: decode_hash_hex(&row.hash)?,
                log_seq: row.log_seq.map_or(0, |v| v.0),
            },
            None => RosterHead::default(),
        };

        let at_seq_rows: Vec<HashOnlyRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let hash_at_seq = at_seq_rows
            .into_iter()
            .next()
            .map(|r| decode_hash_hex(&r.hash))
            .transpose()?;

        let dev_rows: Vec<DeviceKeyRow> = results
            .get(2)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let mut devices = BTreeMap::new();
        for row in dev_rows {
            let dev = DeviceId::parse(&row.device).map_err(|_| ServerError::Corrupt)?;
            devices.insert(
                dev,
                DeviceRecord {
                    sign_key: decode_hash_hex(&row.sign_key)?,
                    revoked: row.revoked_seq.is_some(),
                    ck_seq: row.ck_seq.0,
                },
            );
        }

        let log_rows: Vec<LinkRow> = results
            .get(3)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let log_link_at_seq = match log_rows.into_iter().next() {
            Some(row) => Some(decode_hash_hex(&row.link)?),
            None if entry.log_seq == 0 => Some(ZERO_HASH),
            None => None,
        };

        let active_rows: Vec<CountRow> = results
            .get(4)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let active_device_count = active_rows.into_iter().next().map_or(0, |r| r.n.0);

        let reuse_rows: Vec<HitRow> = results
            .get(5)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let key_reused = reuse_rows.iter().any(|r| r.hit.0 > 0);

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
        let hash_hex = encode_hash_hex(hash);
        let prev_hex = encode_hash_hex(&entry.prev_hash);
        let zero_hex = encode_hash_hex(&ZERO_HASH);
        let action_str = match entry.action {
            Action::Enroll => "Enroll",
            Action::Revoke => "Revoke",
        };
        let acct_key = format!("{}|{}", scope.app(), scope.account());

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let roster_stmt = match write_guard {
            RosterWriteGuard::Caller(caller) => {
                let dev_js = caller
                    .device
                    .map_or(JsValue::NULL, |d| JsValue::from_str(d.as_str()));
                self.db
                    .prepare(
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
                    )
                    .bind(&[
                        JsValue::from_str(scope.app()),
                        JsValue::from_str(scope.account()),
                        d1_u64(entry.seq)?,
                        JsValue::from_str(&hash_hex),
                        JsValue::from_str(&prev_hex),
                        JsValue::from_str(action_str),
                        JsValue::from_str(entry.device.as_str()),
                        JsValue::from_str(entry.signer.as_str()),
                        d1_u64(entry.log_seq)?,
                        JsValue::from_str(entry_json),
                        d1_i64(now_ms)?,
                        JsValue::from_str(&zero_hex),
                        d1_i64(caller.erase_cutoff_ms)?,
                        JsValue::from_str(&acct_key),
                        dev_js,
                    ])
                    .map_err(d1_err)?
            }
            RosterWriteGuard::Recovery { generation } => self
                .db
                .prepare(
                    "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
                     WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2)
                       AND ?5 = COALESCE((SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
                       AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?13 AND window_start = 0)
                       AND EXISTS (SELECT 1 FROM v2_recovery WHERE app = ?1 AND account_id = ?2 AND generation = ?14 AND state = 'claimed')
                     ON CONFLICT DO NOTHING
                     RETURNING seq",
                )
                .bind(&[
                    JsValue::from_str(scope.app()),
                    JsValue::from_str(scope.account()),
                    d1_u64(entry.seq)?,
                    JsValue::from_str(&hash_hex),
                    JsValue::from_str(&prev_hex),
                    JsValue::from_str(action_str),
                    JsValue::from_str(entry.device.as_str()),
                    JsValue::from_str(entry.signer.as_str()),
                    d1_u64(entry.log_seq)?,
                    JsValue::from_str(entry_json),
                    d1_i64(now_ms)?,
                    JsValue::from_str(&zero_hex),
                    JsValue::from_str(&acct_key),
                    d1_u64(generation)?,
                ])
                .map_err(d1_err)?,
        };

        let device_stmt = match entry.action {
            Action::Enroll => {
                let sign_key_hex = encode_hash_hex(&entry.sign_key);
                self.db
                    .prepare(
                        "INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq)
                         SELECT ?1, ?2, ?5, ?6, ?3
                         WHERE EXISTS (
                             SELECT 1 FROM v2_roster
                             WHERE app = ?1 AND account_id = ?2 AND seq = ?3 AND hash = ?4
                         )
                         ON CONFLICT (app, account_id, device) DO NOTHING",
                    )
                    .bind(&[
                        JsValue::from_str(scope.app()),
                        JsValue::from_str(scope.account()),
                        d1_u64(entry.seq)?,
                        JsValue::from_str(&hash_hex),
                        JsValue::from_str(entry.device.as_str()),
                        JsValue::from_str(&sign_key_hex),
                    ])
                    .map_err(d1_err)?
            }
            Action::Revoke => self
                .db
                .prepare(
                    "UPDATE v2_devices SET revoked_seq = ?3, revoked_at = ?5
                     WHERE app = ?1 AND account_id = ?2 AND device = ?6 AND revoked_seq IS NULL
                       AND EXISTS (
                           SELECT 1 FROM v2_roster
                           WHERE app = ?1 AND account_id = ?2 AND seq = ?3 AND hash = ?4
                       )",
                )
                .bind(&[
                    JsValue::from_str(scope.app()),
                    JsValue::from_str(scope.account()),
                    d1_u64(entry.seq)?,
                    JsValue::from_str(&hash_hex),
                    d1_i64(now_ms)?,
                    JsValue::from_str(entry.device.as_str()),
                ])
                .map_err(d1_err)?,
        };

        let results = self
            .db
            .batch(vec![roster_stmt, device_stmt])
            .await
            .map_err(d1_err)?;
        let inserted: Vec<SeqOnlyRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if inserted.iter().any(|r| r.seq.0 == entry.seq) {
            return Ok(AppendRosterResult::Appended);
        }

        let check_stmt = self
            .db
            .prepare("SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(entry.seq)?,
            ])
            .map_err(d1_err)?;
        let pending_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS n FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
            )
            .bind(&[JsValue::from_str(&acct_key)])
            .map_err(d1_err)?;

        match write_guard {
            RosterWriteGuard::Caller(caller) => {
                let dev_param = caller.device.map_or("", DeviceId::as_str);
                let erased_stmt = self
                    .db
                    .prepare(
                        "SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2",
                    )
                    .bind(&[
                        JsValue::from_str(scope.app()),
                        JsValue::from_str(scope.account()),
                    ])
                    .map_err(d1_err)?;
                let devs_stmt = self
                    .db
                    .prepare(
                        "SELECT COUNT(*) AS known,
                                COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0) AS active
                         FROM v2_devices WHERE app = ?1 AND account_id = ?2",
                    )
                    .bind(&[
                        JsValue::from_str(scope.app()),
                        JsValue::from_str(scope.account()),
                        JsValue::from_str(dev_param),
                    ])
                    .map_err(d1_err)?;
                let diag = self
                    .db
                    .batch(vec![erased_stmt, pending_stmt, devs_stmt, check_stmt])
                    .await
                    .map_err(d1_err)?;
                let erased_rows: Vec<ErasedRow> = diag
                    .first()
                    .ok_or(ServerError::Corrupt)?
                    .results()
                    .map_err(d1_err)?;
                if erased_rows
                    .into_iter()
                    .next()
                    .and_then(|r| i64::try_from(r.erased_at.0).ok())
                    .is_some_and(|t| t >= caller.erase_cutoff_ms)
                {
                    return Ok(AppendRosterResult::TokenRevoked);
                }
                let pending_rows: Vec<CountRow> = diag
                    .get(1)
                    .ok_or(ServerError::Corrupt)?
                    .results()
                    .map_err(d1_err)?;
                if pending_rows.into_iter().next().is_some_and(|r| r.n.0 > 0) {
                    return Ok(AppendRosterResult::EraseInProgress);
                }
                let dev_rows: Vec<AdmitDeviceRow> = diag
                    .get(2)
                    .ok_or(ServerError::Corrupt)?
                    .results()
                    .map_err(d1_err)?;
                let (known, active) = dev_rows
                    .into_iter()
                    .next()
                    .map_or((0, 0), |r| (r.known.0, r.active.0));
                if caller.device.is_some() && active == 0 {
                    return Ok(AppendRosterResult::DeviceRevoked);
                }
                if caller.device.is_none() && known > 0 {
                    return Ok(AppendRosterResult::DeviceTokenNeeded);
                }
                let existing_rows: Vec<HashOnlyRow> = diag
                    .get(3)
                    .ok_or(ServerError::Corrupt)?
                    .results()
                    .map_err(d1_err)?;
                if existing_rows
                    .into_iter()
                    .next()
                    .is_some_and(|r| r.hash == hash_hex)
                {
                    return Ok(AppendRosterResult::AlreadyPresent {
                        head_seq: entry.seq,
                        head_hash: *hash,
                    });
                }
            }
            RosterWriteGuard::Recovery { generation } => {
                let claimed_stmt = self
                    .db
                    .prepare(
                        "SELECT COUNT(*) AS n FROM v2_recovery
                         WHERE app = ?1 AND account_id = ?2 AND generation = ?3 AND state = 'claimed'",
                    )
                    .bind(&[
                        JsValue::from_str(scope.app()),
                        JsValue::from_str(scope.account()),
                        d1_u64(generation)?,
                    ])
                    .map_err(d1_err)?;
                let diag = self
                    .db
                    .batch(vec![pending_stmt, claimed_stmt, check_stmt])
                    .await
                    .map_err(d1_err)?;
                let pending_rows: Vec<CountRow> = diag
                    .first()
                    .ok_or(ServerError::Corrupt)?
                    .results()
                    .map_err(d1_err)?;
                if pending_rows.into_iter().next().is_some_and(|r| r.n.0 > 0) {
                    return Ok(AppendRosterResult::EraseInProgress);
                }
                let claimed_rows: Vec<CountRow> = diag
                    .get(1)
                    .ok_or(ServerError::Corrupt)?
                    .results()
                    .map_err(d1_err)?;
                if !claimed_rows.into_iter().next().is_some_and(|r| r.n.0 > 0) {
                    return Ok(AppendRosterResult::RecoveryNotClaimed);
                }
                let existing_rows: Vec<HashOnlyRow> = diag
                    .get(2)
                    .ok_or(ServerError::Corrupt)?
                    .results()
                    .map_err(d1_err)?;
                if existing_rows
                    .into_iter()
                    .next()
                    .is_some_and(|r| r.hash == hash_hex)
                {
                    return Ok(AppendRosterResult::AlreadyPresent {
                        head_seq: entry.seq,
                        head_hash: *hash,
                    });
                }
            }
        }
        Ok(AppendRosterResult::SeqTaken)
    }

    async fn store_device_challenge(
        &self,
        scope: &Scope,
        challenge_hex: &str,
        device: &DeviceId,
        created_at: i64,
        expires_at: i64,
    ) -> Result<()> {
        let purge_stmt = self
            .db
            .prepare("DELETE FROM v2_recovery_tokens WHERE kind = 'device' AND expires_at <= ?1")
            .bind(&[d1_i64(created_at)?])
            .map_err(d1_err)?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let insert_stmt = self
            .db
            .prepare(
                "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
                 SELECT ?1, 'device', ?2, ?3, ?4, 0, ?5, ?6
                 WHERE NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?7 AND window_start = 0)",
            )
            .bind(&[
                JsValue::from_str(challenge_hex),
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(device.as_str()),
                d1_i64(created_at)?,
                d1_i64(expires_at)?,
                JsValue::from_str(&acct_key),
            ])
            .map_err(d1_err)?;
        self.db
            .batch(vec![purge_stmt, insert_stmt])
            .await
            .map_err(d1_err)?;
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
        let del_stmt = self
            .db
            .prepare(
                "DELETE FROM v2_recovery_tokens
                 WHERE id = ?1 AND kind = 'device' AND app = ?2 AND account_id = ?3
                   AND lookup = ?4 AND expires_at > ?5
                 RETURNING expires_at",
            )
            .bind(&[
                JsValue::from_str(challenge_hex),
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(device.as_str()),
                d1_i64(now_ms)?,
            ])
            .map_err(d1_err)?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let key_stmt = self
            .db
            .prepare(
                "SELECT sign_key FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NULL",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(device.as_str()),
            ])
            .map_err(d1_err)?;

        let mut stmts = Vec::with_capacity(if check_owner { 3 } else { 2 });
        stmts.push(del_stmt);
        stmts.push(key_stmt);
        if check_owner {
            stmts
                .push(self.db.prepare(
                    "SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1",
                ));
        }

        let results = self.db.batch(stmts).await.map_err(d1_err)?;
        let exp_rows: Vec<ExpiresAtRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let expires_at = exp_rows
            .into_iter()
            .next()
            .map(|r| i64::try_from(r.expires_at.0).map_err(|_| ServerError::Corrupt))
            .transpose()?;

        let key_rows: Vec<SignKeyRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let active_sign_key = key_rows
            .into_iter()
            .next()
            .map(|r| decode_hash_hex(&r.sign_key))
            .transpose()?;

        let owner = if check_owner {
            let owner_rows: Vec<OwnerRow> = results
                .get(2)
                .ok_or(ServerError::Corrupt)?
                .results()
                .map_err(d1_err)?;
            owner_rows.into_iter().next().map(|r| (r.app, r.account_id))
        } else {
            None
        };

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
        let head_stmt = self
            .db
            .prepare(
                "SELECT seq, link, bytes_cum FROM v2_log
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;

        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let limit = u64::try_from(MAX_ROSTER_ENTRIES.saturating_add(1))
            .map_err(|_| ServerError::Corrupt)?;
        let dev_stmt = self
            .db
            .prepare(
                "SELECT device, sign_key, revoked_seq, ck_seq FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 LIMIT ?3",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(limit)?,
            ])
            .map_err(d1_err)?;

        let has_candidates = !candidate_op_ids.is_empty();
        let mut stmts = Vec::with_capacity(if has_candidates { 3 } else { 2 });
        stmts.push(head_stmt);
        stmts.push(dev_stmt);
        if has_candidates {
            let ids_json = serde_json::to_string(candidate_op_ids)
                .map_err(|e| ServerError::Encoding(e.to_string()))?;
            let dup_stmt = self
                .db
                .prepare(
                    "SELECT op_id, seq, link FROM v2_log
                     WHERE app = ?1 AND account_id = ?2
                       AND op_id IN (SELECT value FROM json_each(?3))",
                )
                .bind(&[
                    JsValue::from_str(scope.app()),
                    JsValue::from_str(scope.account()),
                    JsValue::from_str(&ids_json),
                ])
                .map_err(d1_err)?;
            stmts.push(dup_stmt);
        }

        let results = self.db.batch(stmts).await.map_err(d1_err)?;

        let head_rows: Vec<HeadRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let head = match head_rows.into_iter().next() {
            Some(row) => LogHead {
                seq: row.seq.0,
                link: decode_hash_hex(&row.link)?,
                bytes_cum: row.bytes_cum.0,
            },
            None => LogHead::default(),
        };

        let dev_rows: Vec<DeviceKeyRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if dev_rows.len() > MAX_ROSTER_ENTRIES {
            return Err(ServerError::Corrupt);
        }
        let mut devices = BTreeMap::new();
        for row in dev_rows {
            let dev = DeviceId::parse(&row.device).map_err(|_| ServerError::Corrupt)?;
            let sign_key = decode_hash_hex(&row.sign_key)?;
            devices.insert(
                dev,
                DeviceRecord {
                    sign_key,
                    revoked: row.revoked_seq.is_some(),
                    ck_seq: row.ck_seq.0,
                },
            );
        }

        let mut existing_ops = BTreeMap::new();
        if has_candidates {
            let dup_rows: Vec<ExistingOpRow> = results
                .get(2)
                .ok_or(ServerError::Corrupt)?
                .results()
                .map_err(d1_err)?;
            for row in dup_rows {
                existing_ops.insert(row.op_id, (row.seq.0, decode_hash_hex(&row.link)?));
            }
        }

        let freed_bytes = self.load_freed_bytes(scope).await?;

        Ok(LogSnapshot {
            freed_bytes,
            compaction_tried: false,
            appended: false,
            defer_rest: false,
            head,
            devices,
            existing_ops,
        })
    }

    async fn load_log_head(&self, scope: &Scope) -> Result<LogHead> {
        let stmt = self
            .db
            .prepare(
                "SELECT seq, link, bytes_cum FROM v2_log
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let found: Option<HeadRow> = stmt.first(None).await.map_err(d1_err)?;
        match found {
            Some(row) => Ok(LogHead {
                seq: row.seq.0,
                link: decode_hash_hex(&row.link)?,
                bytes_cum: row.bytes_cum.0,
            }),
            None => Ok(LogHead::default()),
        }
    }

    async fn load_floors(&self, scope: &Scope) -> Result<BTreeMap<DeviceId, u64>> {
        let stmt = self
            .db
            .prepare("SELECT device, ck_seq FROM v2_devices WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let res = stmt.all().await.map_err(d1_err)?;
        let rows: Vec<FloorRow> = res.results().map_err(d1_err)?;
        let mut floors = BTreeMap::new();
        for row in rows {
            let dev = DeviceId::parse(&row.device).map_err(|_| ServerError::Corrupt)?;
            floors.insert(dev, row.ck_seq.0);
        }
        Ok(floors)
    }

    async fn load_link_at(&self, scope: &Scope, seq: u64) -> Result<Option<Hash>> {
        if seq == 0 {
            return Ok(Some(ZERO_HASH));
        }
        let stmt = self
            .db
            .prepare("SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(seq)?,
            ])
            .map_err(d1_err)?;
        let found: Option<LinkRow> = stmt.first(None).await.map_err(d1_err)?;
        found.map(|r| decode_hash_hex(&r.link)).transpose()
    }

    async fn find_op_by_id(&self, scope: &Scope, op_id: &str) -> Result<Option<(u64, Hash)>> {
        let stmt = self
            .db
            .prepare(
                "SELECT seq, link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND op_id = ?3",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(op_id),
            ])
            .map_err(d1_err)?;
        let found: Option<SeqLinkRow> = stmt.first(None).await.map_err(d1_err)?;
        match found {
            Some(row) => Ok(Some((row.seq.0, decode_hash_hex(&row.link)?))),
            None => Ok(None),
        }
    }

    async fn append_log_row(&self, scope: &Scope, row: &NewLogRow) -> Result<AppendRowResult> {
        let zero_hex = encode_hash_hex(&ZERO_HASH);
        let link_hex = encode_hash_hex(&row.link);
        let prev_hex = encode_hash_hex(&row.prev_link);

        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let stmt = self
            .db
            .prepare(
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
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(row.seq)?,
                JsValue::from_str(&row.op_id),
                JsValue::from_str(&link_hex),
                JsValue::from_str(&prev_hex),
                JsValue::from_str(row.device.as_str()),
                d1_u64(row.size_bytes)?,
                JsValue::from_str(&row.op_meta_json),
                d1_blob(&row.ciphertext),
                d1_i64(row.created_at)?,
                JsValue::from_str(&zero_hex),
                d1_i64(row.erase_cutoff_ms)?,
                JsValue::from_str(&acct_key),
            ])
            .map_err(d1_err)?;

        let inserted: Option<SeqOnlyRow> = stmt.first(None).await.map_err(d1_err)?;
        if inserted.is_some_and(|r| r.seq.0 == row.seq) {
            return Ok(AppendRowResult::Accepted);
        }

        // Resolve why the conditional insert did not land: erase, duplicate op_id, revoked device, or concurrent writer.
        let erase_state = self.load_erase_state(scope).await?;
        if erase_state
            .erased_at
            .is_some_and(|t| t >= row.erase_cutoff_ms)
        {
            return Ok(AppendRowResult::TokenRevoked);
        }
        if erase_state.erase_pending {
            return Ok(AppendRowResult::EraseInProgress);
        }
        if let Some((server_seq, link)) = self.find_op_by_id(scope, &row.op_id).await? {
            return Ok(AppendRowResult::Duplicate { server_seq, link });
        }

        let rev_stmt = self
            .db
            .prepare(
                "SELECT revoked_seq FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NOT NULL",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(row.device.as_str()),
            ])
            .map_err(d1_err)?;
        let revoked: Option<RevokedRow> = rev_stmt.first(None).await.map_err(d1_err)?;
        if revoked.is_some_and(|r| r.revoked_seq.0 > 0) {
            return Ok(AppendRowResult::DeviceRevoked);
        }

        let head = self.load_log_head(scope).await?;
        Ok(AppendRowResult::ChainMismatch { head })
    }

    async fn read_log_page(
        &self,
        scope: &Scope,
        after: u64,
        limit: usize,
    ) -> Result<Vec<StoredLogRow>> {
        let limit_u64 = u64::try_from(limit).map_err(|_| ServerError::Corrupt)?;
        let stmt = self
            .db
            .prepare(
                "SELECT seq, op, ciphertext FROM v2_log
                 WHERE app = ?1 AND account_id = ?2 AND seq > ?3 ORDER BY seq ASC LIMIT ?4",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(after)?,
                d1_u64(limit_u64)?,
            ])
            .map_err(d1_err)?;
        let res = stmt.all().await.map_err(d1_err)?;
        let rows: Vec<LogPageRow> = res.results().map_err(d1_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let op = decode_stored_op(&row.op, row.ciphertext.0)?;
            out.push(StoredLogRow { seq: row.seq.0, op });
        }
        Ok(out)
    }

    async fn load_erased_at(&self, scope: &Scope) -> Result<Option<i64>> {
        let stmt = self
            .db
            .prepare("SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let found: Option<ErasedRow> = stmt.first(None).await.map_err(d1_err)?;
        found
            .map(|r| i64::try_from(r.erased_at.0).map_err(|_| ServerError::Corrupt))
            .transpose()
    }

    async fn has_any_device(&self, scope: &Scope) -> Result<bool> {
        let stmt = self
            .db
            .prepare("SELECT COUNT(*) AS n FROM v2_devices WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let found: Option<CountRow> = stmt.first(None).await.map_err(d1_err)?;
        Ok(found.is_some_and(|r| r.n.0 > 0))
    }

    async fn load_deployment_owner(&self) -> Result<Option<(String, String)>> {
        let stmt = self
            .db
            .prepare("SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1");
        let found: Option<OwnerRow> = stmt.first(None).await.map_err(d1_err)?;
        Ok(found.map(|r| (r.app, r.account_id)))
    }

    async fn load_or_create_jwt_secret(&self, candidate: &str, now_ms: i64) -> Result<String> {
        if candidate.len() < 32 {
            return Err(ServerError::Encoding(
                "candidate SYNC_JWT_SECRET must be at least 32 characters".to_owned(),
            ));
        }
        let read_stmt = self
            .db
            .prepare("SELECT jwt_secret FROM v2_deployment_secrets WHERE singleton = 1");
        if let Some(found) = read_stmt.first::<SecretRow>(None).await.map_err(d1_err)? {
            return Ok(found.jwt_secret);
        }
        self.db
            .prepare(
                "INSERT INTO v2_deployment_secrets (singleton, jwt_secret, created_at)
                 VALUES (1, ?1, ?2)
                 ON CONFLICT (singleton) DO NOTHING",
            )
            .bind(&[JsValue::from_str(candidate), d1_i64(now_ms)?])
            .map_err(d1_err)?
            .run()
            .await
            .map_err(d1_err)?;
        let winner: Option<SecretRow> = self
            .db
            .prepare("SELECT jwt_secret FROM v2_deployment_secrets WHERE singleton = 1")
            .first(None)
            .await
            .map_err(d1_err)?;
        winner.map(|r| r.jwt_secret).ok_or_else(|| {
            ServerError::Storage("failed to persist deployment JWT secret".to_owned())
        })
    }

    async fn load_checkpoint_prefetch(
        &self,
        scope: &Scope,
        cp: &SignedCheckpoint,
    ) -> Result<CheckpointPrefetch> {
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let dev_stmt = self
            .db
            .prepare(
                "SELECT revoked_seq, sign_key, ck_counter, ck_seq, ck_body FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(cp.device.as_str()),
            ])
            .map_err(d1_err)?;

        let head_stmt = self
            .db
            .prepare(
                "SELECT COALESCE(MAX(seq), 0) AS n FROM v2_log
                 WHERE app = ?1 AND account_id = ?2",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;

        let link_stmt = self
            .db
            .prepare("SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(cp.server_seq)?,
            ])
            .map_err(d1_err)?;

        let roster_stmt = self
            .db
            .prepare("SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(cp.roster_seq)?,
            ])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![dev_stmt, head_stmt, link_stmt, roster_stmt])
            .await
            .map_err(d1_err)?;

        let dev_rows: Vec<CheckpointDevRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let device = match dev_rows.into_iter().next() {
            Some(row) => Some(CheckpointDeviceState {
                revoked: row.revoked_seq.is_some(),
                sign_key: decode_hash_hex(&row.sign_key)?,
                ck_counter: row.ck_counter.0,
                ck_seq: row.ck_seq.0,
                ck_body: row.ck_body,
            }),
            None => None,
        };

        let head_rows: Vec<CountRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let log_head_seq = head_rows.into_iter().next().map_or(0, |r| r.n.0);

        let log_link_at_seq = if cp.server_seq == 0 {
            Some(ZERO_HASH)
        } else {
            let link_rows: Vec<LinkRow> = results
                .get(2)
                .ok_or(ServerError::Corrupt)?
                .results()
                .map_err(d1_err)?;
            link_rows
                .into_iter()
                .next()
                .map(|r| decode_hash_hex(&r.link))
                .transpose()?
        };

        let roster_hash_at_seq = if cp.roster_seq == 0 {
            Some(ZERO_HASH)
        } else {
            let roster_rows: Vec<HashOnlyRow> = results
                .get(3)
                .ok_or(ServerError::Corrupt)?
                .results()
                .map_err(d1_err)?;
            roster_rows
                .into_iter()
                .next()
                .map(|r| decode_hash_hex(&r.hash))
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
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let upd = self
            .db
            .prepare(
                "UPDATE v2_devices SET ck_counter = ?4, ck_seq = ?5, ck_body = ?6, ck_at = ?7
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3
                   AND revoked_seq IS NULL AND ck_counter < ?4 AND ck_seq <= ?5
                   AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?8)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?9 AND window_start = 0)
                 RETURNING ck_counter",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(cp.device.as_str()),
                d1_u64(cp.counter)?,
                d1_u64(cp.server_seq)?,
                JsValue::from_str(body_json),
                d1_i64(now_ms)?,
                d1_i64(erase_cutoff_ms)?,
                JsValue::from_str(&acct_key),
            ])
            .map_err(d1_err)?;
        let updated: Option<CkCounterOnlyRow> = upd.first(None).await.map_err(d1_err)?;
        if updated.is_some_and(|r| r.ck_counter.0 == cp.counter) {
            return Ok(PutCheckpointResult::Updated);
        }

        let erase_state = self.load_erase_state(scope).await?;
        if erase_state.erased_at.is_some_and(|t| t >= erase_cutoff_ms) {
            return Ok(PutCheckpointResult::TokenRevoked);
        }
        if erase_state.erase_pending {
            return Ok(PutCheckpointResult::EraseInProgress);
        }

        let check = self
            .db
            .prepare(
                "SELECT ck_counter, ck_seq, ck_body, revoked_seq FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND device = ?3",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(cp.device.as_str()),
            ])
            .map_err(d1_err)?;
        let after: Option<CkAfterRow> = check.first(None).await.map_err(d1_err)?;
        if let Some(row) = after {
            if row.revoked_seq.is_none() && row.ck_counter.0 == cp.counter {
                if let Some(body) = row.ck_body {
                    if serde_json::from_str::<SignedCheckpoint>(&body)
                        .ok()
                        .is_some_and(|stored| stored.signature == cp.signature)
                    {
                        return Ok(PutCheckpointResult::Idempotent {
                            floor: row.ck_seq.0,
                        });
                    }
                }
            }
        }
        Ok(PutCheckpointResult::Stale)
    }

    async fn list_checkpoints(&self, scope: &Scope) -> Result<Vec<StoredCheckpointRow>> {
        let stmt = self
            .db
            .prepare(
                "SELECT device, ck_seq, ck_body FROM v2_devices
                 WHERE app = ?1 AND account_id = ?2 AND ck_counter > 0 AND ck_body IS NOT NULL
                 ORDER BY device",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let res = stmt.all().await.map_err(d1_err)?;
        let rows: Vec<StoredCkRow> = res.results().map_err(d1_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let ck_body: serde_json::Value = serde_json::from_str(&row.ck_body)
                .map_err(|e| ServerError::Encoding(e.to_string()))?;
            out.push(StoredCheckpointRow {
                device: row.device,
                ck_seq: row.ck_seq.0,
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
        let secret_hex = encode_hash_hex(secret_hash);
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let dev_js = caller
            .device
            .map_or(JsValue::NULL, |d| JsValue::from_str(d.as_str()));
        let del_msgs = self
            .db
            .prepare(
                "DELETE FROM v2_pair_messages
                 WHERE slot IN (SELECT slot FROM v2_pair_slots WHERE expires_at <= ?1)",
            )
            .bind(&[d1_i64(now_ms)?])
            .map_err(d1_err)?;
        let del_slots = self
            .db
            .prepare("DELETE FROM v2_pair_slots WHERE expires_at <= ?1")
            .bind(&[d1_i64(now_ms)?])
            .map_err(d1_err)?;
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let ins = self
            .db
            .prepare(
                "INSERT INTO v2_pair_slots (slot, app, account_id, secret_hash, created_at, expires_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6
                 WHERE NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?2 AND account_id = ?3 AND erased_at >= ?7)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?8 AND window_start = 0)
                   AND ((?9 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?2 AND account_id = ?3 AND device = ?9 AND revoked_seq IS NULL))
                     OR (?9 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?2 AND account_id = ?3)))
                 ON CONFLICT (slot) DO NOTHING RETURNING slot",
            )
            .bind(&[
                JsValue::from_str(slot),
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(&secret_hex),
                d1_i64(now_ms)?,
                d1_i64(expires_at)?,
                d1_i64(caller.erase_cutoff_ms)?,
                JsValue::from_str(&acct_key),
                dev_js,
            ])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![del_msgs, del_slots, ins])
            .await
            .map_err(d1_err)?;
        let inserted: Vec<SlotOnlyRow> = results
            .get(2)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if inserted.iter().any(|r| r.slot == slot) {
            return Ok(OpenPairSlotResult::Opened { expires_at });
        }

        let dev_param = caller.device.map_or("", DeviceId::as_str);
        let erased_stmt = self
            .db
            .prepare("SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let pending_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS n FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
            )
            .bind(&[JsValue::from_str(&acct_key)])
            .map_err(d1_err)?;
        let devs_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS known,
                        COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0) AS active
                 FROM v2_devices WHERE app = ?1 AND account_id = ?2",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(dev_param),
            ])
            .map_err(d1_err)?;
        let slot_stmt = self
            .db
            .prepare(
                "SELECT slot, app, account_id, secret_hash, expires_at, next_n, has_request
                 FROM v2_pair_slots WHERE slot = ?1",
            )
            .bind(&[JsValue::from_str(slot)])
            .map_err(d1_err)?;

        let diag = self
            .db
            .batch(vec![erased_stmt, pending_stmt, devs_stmt, slot_stmt])
            .await
            .map_err(d1_err)?;
        let erased_rows: Vec<ErasedRow> = diag
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if erased_rows
            .into_iter()
            .next()
            .and_then(|r| i64::try_from(r.erased_at.0).ok())
            .is_some_and(|t| t >= caller.erase_cutoff_ms)
        {
            return Ok(OpenPairSlotResult::TokenRevoked);
        }
        let pending_rows: Vec<CountRow> = diag
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if pending_rows.into_iter().next().is_some_and(|r| r.n.0 > 0) {
            return Ok(OpenPairSlotResult::EraseInProgress);
        }
        let dev_rows: Vec<AdmitDeviceRow> = diag
            .get(2)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let (known, active) = dev_rows
            .into_iter()
            .next()
            .map_or((0, 0), |r| (r.known.0, r.active.0));
        if caller.device.is_some() && active == 0 {
            return Ok(OpenPairSlotResult::DeviceRevoked);
        }
        if caller.device.is_none() && known > 0 {
            return Ok(OpenPairSlotResult::DeviceTokenNeeded);
        }
        let slot_rows: Vec<PairSlotFullRow> = diag
            .get(3)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if let Some(existing) = slot_rows
            .into_iter()
            .next()
            .map(pair_slot_from_d1)
            .transpose()?
        {
            if existing.app == scope.app()
                && existing.account_id == scope.account()
                && existing.secret_hash == *secret_hash
            {
                return Ok(OpenPairSlotResult::AlreadyOpenSame {
                    expires_at: existing.expires_at,
                });
            }
        }
        Ok(OpenPairSlotResult::Taken)
    }

    async fn get_pair_slot(&self, slot: &str) -> Result<Option<PairSlotRow>> {
        let stmt = self
            .db
            .prepare(
                "SELECT slot, app, account_id, secret_hash, expires_at, next_n, has_request
                 FROM v2_pair_slots WHERE slot = ?1",
            )
            .bind(&[JsValue::from_str(slot)])
            .map_err(d1_err)?;
        let found: Option<PairSlotFullRow> = stmt.first(None).await.map_err(d1_err)?;
        found.map(pair_slot_from_d1).transpose()
    }

    async fn post_pair_message(
        &self,
        input: PostPairMessageInput<'_>,
    ) -> Result<PostPairMessageResult> {
        let cutoff_js = match input.approver_erase_cutoff_ms {
            Some(c) => d1_i64(c)?,
            None => JsValue::NULL,
        };
        let ins = self
            .db
            .prepare(
                "INSERT INTO v2_pair_messages (slot, n, sender, kind, body, created_at)
                 SELECT s.slot, s.next_n, ?2, ?3, ?4, ?5 FROM v2_pair_slots s
                 WHERE s.slot = ?1 AND s.expires_at > ?5 AND s.next_n <= ?6
                   AND (?3 <> 'request' OR s.has_request = 0)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = s.app || '|' || s.account_id AND window_start = 0)
                   AND (?7 IS NULL OR NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = s.app AND account_id = s.account_id AND erased_at >= ?7))
                 RETURNING n",
            )
            .bind(&[
                JsValue::from_str(input.slot),
                JsValue::from_str(input.role),
                JsValue::from_str(input.kind),
                JsValue::from_str(input.body),
                d1_i64(input.now_ms)?,
                d1_u64(input.max_messages)?,
                cutoff_js,
            ])
            .map_err(d1_err)?;
        let upd = self
            .db
            .prepare(
                "UPDATE v2_pair_slots
                 SET next_n = next_n + 1,
                     has_request = CASE WHEN ?2 = 'request' THEN 1 ELSE has_request END
                 WHERE slot = ?1
                   AND EXISTS (SELECT 1 FROM v2_pair_messages m WHERE m.slot = ?1 AND m.n = v2_pair_slots.next_n)",
            )
            .bind(&[
                JsValue::from_str(input.slot),
                JsValue::from_str(input.kind),
            ])
            .map_err(d1_err)?;

        let results = self.db.batch(vec![ins, upd]).await.map_err(d1_err)?;
        let inserted: Vec<CountRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if let Some(row) = inserted.into_iter().next() {
            return Ok(PostPairMessageResult::Posted { n: row.n.0 });
        }

        let slot_row = self.get_pair_slot(input.slot).await?;
        if let Some(ref r) = slot_row {
            if let Ok(slot_scope) = Scope::for_authenticated_principal(&r.app, &r.account_id) {
                let erase_state = self.load_erase_state(&slot_scope).await?;
                if let Some(cutoff) = input.approver_erase_cutoff_ms {
                    if erase_state.erased_at.is_some_and(|t| t >= cutoff) {
                        return Ok(PostPairMessageResult::TokenRevoked);
                    }
                }
                if erase_state.erase_pending {
                    return Ok(PostPairMessageResult::EraseInProgress);
                }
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
        let slot_stmt = self
            .db
            .prepare(
                "SELECT slot, app, account_id, secret_hash, expires_at, next_n, has_request
                 FROM v2_pair_slots WHERE slot = ?1",
            )
            .bind(&[JsValue::from_str(slot)])
            .map_err(d1_err)?;
        let msgs_stmt = self
            .db
            .prepare(
                "SELECT n, sender, kind, body FROM v2_pair_messages
                 WHERE slot = ?1 AND n > ?2 ORDER BY n ASC LIMIT ?3",
            )
            .bind(&[JsValue::from_str(slot), d1_u64(after)?, d1_u64(limit)?])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![slot_stmt, msgs_stmt])
            .await
            .map_err(d1_err)?;
        let slot_rows: Vec<PairSlotFullRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let slot_row = slot_rows
            .into_iter()
            .next()
            .map(pair_slot_from_d1)
            .transpose()?;

        let msg_rows: Vec<PairMsgRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let msgs = msg_rows
            .into_iter()
            .map(|r| PairMessageRow {
                n: r.n.0,
                sender: r.sender,
                kind: r.kind,
                body: r.body,
            })
            .collect();
        Ok((slot_row, msgs))
    }

    async fn shorten_pair_slot_expiry(&self, slot: &str, new_expires_at: i64) -> Result<()> {
        let stmt = self
            .db
            .prepare("UPDATE v2_pair_slots SET expires_at = ?2 WHERE slot = ?1 AND expires_at > ?2")
            .bind(&[JsValue::from_str(slot), d1_i64(new_expires_at)?])
            .map_err(d1_err)?;
        stmt.run().await.map_err(d1_err)?;
        Ok(())
    }

    async fn delete_pair_slot(&self, slot: &str) -> Result<()> {
        let del_msgs = self
            .db
            .prepare("DELETE FROM v2_pair_messages WHERE slot = ?1")
            .bind(&[JsValue::from_str(slot)])
            .map_err(d1_err)?;
        let del_slot = self
            .db
            .prepare("DELETE FROM v2_pair_slots WHERE slot = ?1")
            .bind(&[JsValue::from_str(slot)])
            .map_err(d1_err)?;
        self.db
            .batch(vec![del_msgs, del_slot])
            .await
            .map_err(d1_err)?;
        Ok(())
    }

    async fn record_recovery_failure(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
        let key = format!("{}|{}", scope.app(), scope.account());
        let stmt = self
            .db
            .prepare(
                "INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until)
                 VALUES ('rec_lock', ?1, 0, ?2, 1, 0)
                 ON CONFLICT (scope, key, window_start)
                 DO UPDATE SET count = excluded.count, strikes = v2_throttle.strikes + 1, until = 0
                 RETURNING strikes",
            )
            .bind(&[JsValue::from_str(&key), d1_i64(now_ms)?])
            .map_err(d1_err)?;
        let found: Option<StrikesRow> = stmt.first(None).await.map_err(d1_err)?;
        Ok(found.map_or(1, |r| r.strikes.0))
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
        let purge = self
            .db
            .prepare("DELETE FROM v2_recovery_tokens WHERE kind = ?1 AND expires_at <= ?2")
            .bind(&[JsValue::from_str(kind), d1_i64(created_at)?])
            .map_err(d1_err)?;
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let ins = self
            .db
            .prepare(
                "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, 0, ?6, ?7
                 WHERE NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?8 AND window_start = 0)",
            )
            .bind(&[
                JsValue::from_str(challenge_hex),
                JsValue::from_str(kind),
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(lookup),
                d1_i64(created_at)?,
                d1_i64(expires_at)?,
                JsValue::from_str(&acct_key),
            ])
            .map_err(d1_err)?;
        let webauthn_stmt = self
            .db
            .prepare("SELECT webauthn FROM v2_recovery WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![purge, ins, webauthn_stmt])
            .await
            .map_err(d1_err)?;
        let rows: Vec<WebAuthnOnlyRow> = results
            .get(2)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        Ok(rows.into_iter().next().map(|r| r.webauthn))
    }

    async fn consume_recovery_challenge(
        &self,
        scope: &Scope,
        kind: &str,
        challenge_hex: &str,
        lookup: &str,
        now_ms: i64,
    ) -> Result<Option<RecoveryChallengeConsumed>> {
        let del = self
            .db
            .prepare(
                "DELETE FROM v2_recovery_tokens
                 WHERE id = ?1 AND kind = ?2 AND app = ?3 AND account_id = ?4
                   AND lookup = ?5 AND expires_at > ?6
                 RETURNING expires_at",
            )
            .bind(&[
                JsValue::from_str(challenge_hex),
                JsValue::from_str(kind),
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(lookup),
                d1_i64(now_ms)?,
            ])
            .map_err(d1_err)?;
        let row_stmt = self
            .db
            .prepare(
                "SELECT verifier, generation, state, meta, statements, webauthn
                 FROM v2_recovery WHERE app = ?1 AND account_id = ?2",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;

        let results = self.db.batch(vec![del, row_stmt]).await.map_err(d1_err)?;
        let exp_rows: Vec<ExpiresAtRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let rec_rows: Vec<RecoveryD1Row> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        match (exp_rows.into_iter().next(), rec_rows.into_iter().next()) {
            (Some(exp), Some(row)) if row.state == "active" => {
                Ok(Some(RecoveryChallengeConsumed {
                    expires_at: d1_to_i64(exp.expires_at)?,
                    row: recovery_from_d1(row)?,
                }))
            }
            _ => Ok(None),
        }
    }

    async fn update_recovery_webauthn(&self, scope: &Scope, webauthn_json: &str) -> Result<()> {
        let stmt = self
            .db
            .prepare("UPDATE v2_recovery SET webauthn = ?3 WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(webauthn_json),
            ])
            .map_err(d1_err)?;
        stmt.run().await.map_err(d1_err)?;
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
        let key = format!("{}|{}", scope.app(), scope.account());
        let purge = self
            .db
            .prepare("DELETE FROM v2_recovery_tokens WHERE kind = 'session' AND expires_at <= ?1")
            .bind(&[d1_i64(now_ms)?])
            .map_err(d1_err)?;
        let ins = self
            .db
            .prepare(
                "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
                 SELECT ?1, 'session', ?2, ?3, '', ?4, ?5, ?6
                 WHERE NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?7 AND window_start = 0)
                   AND EXISTS (SELECT 1 FROM v2_recovery WHERE app = ?2 AND account_id = ?3 AND generation = ?4 AND state = 'active')
                 RETURNING generation",
            )
            .bind(&[
                JsValue::from_str(token_hash_hex),
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(generation)?,
                d1_i64(now_ms)?,
                d1_i64(expires_at)?,
                JsValue::from_str(&key),
            ])
            .map_err(d1_err)?;
        let clear = self
            .db
            .prepare(
                "DELETE FROM v2_throttle
                 WHERE scope = 'rec_lock' AND key = ?1
                   AND EXISTS (SELECT 1 FROM v2_recovery_tokens WHERE id = ?2 AND kind = 'session')",
            )
            .bind(&[JsValue::from_str(&key), JsValue::from_str(token_hash_hex)])
            .map_err(d1_err)?;
        let results = self
            .db
            .batch(vec![purge, ins, clear])
            .await
            .map_err(d1_err)?;
        let rows: Vec<GenerationOnlyRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        Ok(!rows.is_empty())
    }

    async fn lookup_recovery_session(
        &self,
        app: &str,
        token_hash_hex: &str,
        now_ms: i64,
    ) -> Result<Option<RecoverySessionRow>> {
        let stmt = self
            .db
            .prepare(
                "SELECT account_id, generation FROM v2_recovery_tokens
                 WHERE id = ?1 AND kind = 'session' AND app = ?2 AND expires_at > ?3",
            )
            .bind(&[
                JsValue::from_str(token_hash_hex),
                JsValue::from_str(app),
                d1_i64(now_ms)?,
            ])
            .map_err(d1_err)?;
        let found: Option<SessionD1Row> = stmt.first(None).await.map_err(d1_err)?;
        Ok(found.map(|r| RecoverySessionRow {
            account_id: r.account_id,
            generation: r.generation.0,
        }))
    }

    async fn load_recovery_bundle(&self, scope: &Scope) -> Result<RecoveryBundleData> {
        let limit = u64::try_from(MAX_ROSTER_ENTRIES).map_err(|_| ServerError::Corrupt)?;
        let row_stmt = self
            .db
            .prepare(
                "SELECT verifier, generation, state, meta, statements, webauthn
                 FROM v2_recovery WHERE app = ?1 AND account_id = ?2",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let roster_stmt = self
            .db
            .prepare(
                "SELECT entry FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 ORDER BY seq ASC LIMIT ?3",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(limit)?,
            ])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![row_stmt, roster_stmt])
            .await
            .map_err(d1_err)?;
        let rec_rows: Vec<RecoveryD1Row> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let row = rec_rows
            .into_iter()
            .next()
            .map(recovery_from_d1)
            .transpose()?;
        let roster_rows: Vec<EntryOnlyRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        Ok(RecoveryBundleData {
            row,
            roster_entries: roster_rows.into_iter().map(|r| r.entry).collect(),
        })
    }

    async fn load_recovery_row(&self, scope: &Scope) -> Result<Option<RecoveryRow>> {
        let stmt = self
            .db
            .prepare(
                "SELECT verifier, generation, state, meta, statements, webauthn
                 FROM v2_recovery WHERE app = ?1 AND account_id = ?2",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let found: Option<RecoveryD1Row> = stmt.first(None).await.map_err(d1_err)?;
        found.map(recovery_from_d1).transpose()
    }

    async fn claim_recovery_enroll(
        &self,
        scope: &Scope,
        generation: u64,
        now_ms: i64,
    ) -> Result<bool> {
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let stmt = self
            .db
            .prepare(
                "UPDATE v2_recovery SET state = 'claimed', claimed_at = ?3
                 WHERE app = ?1 AND account_id = ?2 AND generation = ?4 AND state = 'active'
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?5 AND window_start = 0)
                 RETURNING generation",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_i64(now_ms)?,
                d1_u64(generation)?,
                JsValue::from_str(&acct_key),
            ])
            .map_err(d1_err)?;
        let found: Option<GenerationOnlyRow> = stmt.first(None).await.map_err(d1_err)?;
        Ok(found.is_some_and(|r| r.generation.0 == generation))
    }

    async fn release_recovery_enroll(
        &self,
        scope: &Scope,
        generation: u64,
        claimed_at: i64,
    ) -> Result<()> {
        let stmt = self
            .db
            .prepare(
                "UPDATE v2_recovery SET state = 'active', claimed_at = NULL
                 WHERE app = ?1 AND account_id = ?2 AND generation = ?3
                   AND state = 'claimed' AND claimed_at = ?4",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(generation)?,
                d1_i64(claimed_at)?,
            ])
            .map_err(d1_err)?;
        stmt.run().await.map_err(d1_err)?;
        Ok(())
    }

    async fn complete_recovery_enroll(
        &self,
        scope: &Scope,
        input: CompleteRecoveryEnrollInput<'_>,
    ) -> Result<u64> {
        let verifier_hex = encode_hash_hex(input.new_verifier);
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let upd = self
            .db
            .prepare(
                "UPDATE v2_recovery
                 SET verifier = ?3, generation = generation + 1, state = 'active',
                     claimed_at = NULL, statements = ?4, updated_at = ?5
                 WHERE app = ?1 AND account_id = ?2 AND generation = ?6 AND state = 'claimed'
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?7 AND window_start = 0)
                 RETURNING generation",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(&verifier_hex),
                JsValue::from_str(input.statements_json),
                d1_i64(input.now_ms)?,
                d1_u64(input.generation)?,
                JsValue::from_str(&acct_key),
            ])
            .map_err(d1_err)?;
        let del = self
            .db
            .prepare("DELETE FROM v2_recovery_tokens WHERE id = ?1")
            .bind(&[JsValue::from_str(input.session_token_hash)])
            .map_err(d1_err)?;
        let results = self.db.batch(vec![upd, del]).await.map_err(d1_err)?;
        let rows: Vec<GenerationOnlyRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        Ok(rows
            .into_iter()
            .next()
            .map_or(input.generation.saturating_add(1), |r| r.generation.0))
    }

    async fn register_recovery(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        input: RegisterRecoveryInput<'_>,
    ) -> Result<RegisterRecoveryResult> {
        let verifier_hex = encode_hash_hex(input.verifier);
        let replace_flag: u64 = if input.replace_webauthn { 1 } else { 0 };
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let dev_js = caller
            .device
            .map_or(JsValue::NULL, |d| JsValue::from_str(d.as_str()));
        // `v2_devices` is trusted only because every row is written alongside a verified
        // `v2_roster` entry in the same atomic transaction.
        let upsert = self
            .db
            .prepare(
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
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(&verifier_hex),
                d1_u64(input.generation)?,
                JsValue::from_str(input.meta_json),
                JsValue::from_str(input.webauthn_json),
                d1_i64(input.now_ms)?,
                d1_u64(replace_flag)?,
                d1_i64(caller.erase_cutoff_ms)?,
                JsValue::from_str(&acct_key),
                dev_js,
                d1_u64(input.max_step)?,
            ])
            .map_err(d1_err)?;
        let landed: Option<GenerationOnlyRow> = upsert.first(None).await.map_err(d1_err)?;
        if let Some(r) = landed {
            return Ok(RegisterRecoveryResult::Registered {
                generation: r.generation.0,
            });
        }

        let dev_param = caller.device.map_or("", DeviceId::as_str);
        let erased_stmt = self
            .db
            .prepare("SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let pending_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS n FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
            )
            .bind(&[JsValue::from_str(&acct_key)])
            .map_err(d1_err)?;
        let devs_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS known,
                        COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0) AS active
                 FROM v2_devices WHERE app = ?1 AND account_id = ?2",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(dev_param),
            ])
            .map_err(d1_err)?;
        let held_stmt = self
            .db
            .prepare("SELECT generation FROM v2_recovery WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let diag = self
            .db
            .batch(vec![erased_stmt, pending_stmt, devs_stmt, held_stmt])
            .await
            .map_err(d1_err)?;

        let erased_rows: Vec<ErasedRow> = diag
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if erased_rows
            .into_iter()
            .next()
            .and_then(|r| i64::try_from(r.erased_at.0).ok())
            .is_some_and(|t| t >= caller.erase_cutoff_ms)
        {
            return Ok(RegisterRecoveryResult::TokenRevoked);
        }
        let pending_rows: Vec<CountRow> = diag
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if pending_rows.into_iter().next().is_some_and(|r| r.n.0 > 0) {
            return Ok(RegisterRecoveryResult::EraseInProgress);
        }
        let dev_rows: Vec<AdmitDeviceRow> = diag
            .get(2)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let (known, active) = dev_rows
            .into_iter()
            .next()
            .map_or((0, 0), |r| (r.known.0, r.active.0));
        if caller.device.is_some() && active == 0 {
            return Ok(RegisterRecoveryResult::DeviceRevoked);
        }
        if caller.device.is_none() && known > 0 {
            return Ok(RegisterRecoveryResult::DeviceTokenNeeded);
        }
        let held_rows: Vec<GenerationOnlyRow> = diag
            .get(3)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let held_gen = held_rows.into_iter().next().map_or(0, |r| r.generation.0);
        if input.generation > held_gen.saturating_add(input.max_step) {
            return Ok(RegisterRecoveryResult::GenerationTooHigh);
        }
        Ok(RegisterRecoveryResult::GenerationRegressed)
    }

    async fn load_erase_state(&self, scope: &Scope) -> Result<EraseState> {
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let erased_stmt = self
            .db
            .prepare("SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let pending_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS n FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
            )
            .bind(&[JsValue::from_str(&acct_key)])
            .map_err(d1_err)?;
        let results = self
            .db
            .batch(vec![erased_stmt, pending_stmt])
            .await
            .map_err(d1_err)?;
        let erased_rows: Vec<ErasedRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let erased_at = erased_rows
            .into_iter()
            .next()
            .map(|r| i64::try_from(r.erased_at.0).map_err(|_| ServerError::Corrupt))
            .transpose()?;
        let pending_rows: Vec<CountRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        Ok(EraseState {
            erased_at,
            erase_pending: pending_rows.into_iter().next().is_some_and(|r| r.n.0 > 0),
        })
    }

    async fn mark_account_erased(&self, scope: &Scope, now_ms: i64) -> Result<u64> {
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let mark_stmt = self
            .db
            .prepare(
                "INSERT INTO erased_accounts (app, account_id, erased_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (app, account_id) DO UPDATE SET erased_at = MAX(erased_at, excluded.erased_at)",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_i64(now_ms)?,
            ])
            .map_err(d1_err)?;
        let pending_stmt = self
            .db
            .prepare(
                "INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until)
                 VALUES ('erase_pending', ?1, 0, ?2, 1, 0)
                 ON CONFLICT (scope, key, window_start)
                 DO UPDATE SET count = MAX(count, excluded.count), strikes = v2_throttle.strikes + 1
                 RETURNING strikes",
            )
            .bind(&[JsValue::from_str(&acct_key), d1_i64(now_ms)?])
            .map_err(d1_err)?;
        let results = self
            .db
            .batch(vec![mark_stmt, pending_stmt])
            .await
            .map_err(d1_err)?;
        let rows: Vec<StrikesRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        Ok(rows.into_iter().next().map_or(1, |r| r.strikes.0))
    }

    async fn delete_account_rows(&self, scope: &Scope) -> Result<EraseDbCounts> {
        let app = JsValue::from_str(scope.app());
        let acct = JsValue::from_str(scope.account());
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let acct_prefix = format!("{acct_key}|");

        let bind_scope = |sql: &str| {
            self.db
                .prepare(sql)
                .bind(&[app.clone(), acct.clone()])
                .map_err(d1_err)
        };

        // Policy invariant: `v2_deployment_owner` is intentionally NOT deleted on API erase.
        let stmts = vec![
            bind_scope("DELETE FROM v2_files WHERE app = ?1 AND account_id = ?2")?,
            bind_scope("DELETE FROM v2_file_usage WHERE app = ?1 AND account_id = ?2")?,
            bind_scope("DELETE FROM records WHERE app = ?1 AND account_id = ?2")?,
            bind_scope("DELETE FROM zones WHERE app = ?1 AND account_id = ?2")?,
            bind_scope("DELETE FROM rate_limits WHERE app = ?1 AND account_id = ?2")?,
            bind_scope("DELETE FROM v2_log WHERE app = ?1 AND account_id = ?2")?,
            bind_scope("DELETE FROM v2_roster WHERE app = ?1 AND account_id = ?2")?,
            bind_scope("DELETE FROM v2_devices WHERE app = ?1 AND account_id = ?2")?,
            bind_scope(
                "DELETE FROM v2_pair_messages
                 WHERE slot IN (SELECT slot FROM v2_pair_slots WHERE app = ?1 AND account_id = ?2)",
            )?,
            bind_scope("DELETE FROM v2_pair_slots WHERE app = ?1 AND account_id = ?2")?,
            bind_scope(auth_sql::ERASE_AUTH)?,
            bind_scope(auth_sql::ERASE_HEADER)?,
            bind_scope(compaction_sql::ERASE_READERS)?,
            bind_scope("DELETE FROM v2_recovery WHERE app = ?1 AND account_id = ?2")?,
            bind_scope("DELETE FROM v2_recovery_tokens WHERE app = ?1 AND account_id = ?2")?,
            self.db
                .prepare(
                    "DELETE FROM v2_throttle
                     WHERE scope <> 'erase_pending'
                       AND (key = ?1 OR substr(key, 1, length(?2)) = ?2)",
                )
                .bind(&[
                    JsValue::from_str(&acct_key),
                    JsValue::from_str(&acct_prefix),
                ])
                .map_err(d1_err)?,
            bind_scope("DELETE FROM v2_file_tombstones WHERE app = ?1 AND account_id = ?2")?,
        ];

        let results = self.db.batch(stmts).await.map_err(d1_err)?;
        Ok(EraseDbCounts {
            records: d1_changes(results.get(2)),
            zones: d1_changes(results.get(3)),
            log_ops: d1_changes(results.get(5)),
        })
    }

    async fn clear_erase_pending(&self, scope: &Scope, erase_gen: u64) -> Result<()> {
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let stmt = self
            .db
            .prepare(
                "DELETE FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0 AND strikes = ?2",
            )
            .bind(&[JsValue::from_str(&acct_key), d1_u64(erase_gen)?])
            .map_err(d1_err)?;
        stmt.run().await.map_err(d1_err)?;
        Ok(())
    }

    async fn prune_housekeeping(
        &self,
        now_ms: i64,
        erase_marker_ttl_ms: i64,
    ) -> Result<PruneReport> {
        let hour_cutoff = now_ms.saturating_sub(3_600_000);
        let day_cutoff = now_ms.saturating_sub(86_400_000);
        let erase_cutoff = now_ms.saturating_sub(erase_marker_ttl_ms);

        let stmts = vec![
            self.db
                .prepare("DELETE FROM rate_limits WHERE window_start < ?1")
                .bind(&[d1_i64(hour_cutoff)?])
                .map_err(d1_err)?,
            self.db
                .prepare("DELETE FROM erased_accounts WHERE erased_at < ?1")
                .bind(&[d1_i64(erase_cutoff)?])
                .map_err(d1_err)?,
            self.db
                .prepare(
                    "DELETE FROM v2_pair_messages
                     WHERE slot IN (SELECT slot FROM v2_pair_slots WHERE expires_at < ?1)",
                )
                .bind(&[d1_i64(now_ms)?])
                .map_err(d1_err)?,
            self.db
                .prepare("DELETE FROM v2_pair_slots WHERE expires_at < ?1")
                .bind(&[d1_i64(now_ms)?])
                .map_err(d1_err)?,
            self.db
                .prepare("DELETE FROM v2_recovery_tokens WHERE expires_at < ?1")
                .bind(&[d1_i64(now_ms)?])
                .map_err(d1_err)?,
            self.db
                .prepare(
                    "DELETE FROM v2_throttle
                     WHERE (scope NOT IN ('rec_lock', 'erase_pending') AND window_start < ?1)
                        OR (scope = 'rec_lock' AND count < ?2 AND until < ?1)",
                )
                .bind(&[d1_i64(hour_cutoff)?, d1_i64(day_cutoff)?])
                .map_err(d1_err)?,
            self.db
                .prepare(auth_sql::PRUNE_ONCE)
                .bind(&[d1_i64(now_ms)?])
                .map_err(d1_err)?,
            self.db
                .prepare(auth_sql::PRUNE_ATTEMPTS)
                .bind(&[d1_i64(now_ms.saturating_sub(PROOF_LEVEL_MEMORY_MS))?])
                .map_err(d1_err)?,
        ];

        let results = self.db.batch(stmts).await.map_err(d1_err)?;
        Ok(PruneReport {
            rate_windows: d1_changes(results.first()),
            erase_markers: d1_changes(results.get(1)),
            pair_slots: d1_changes(results.get(3)),
            recovery_tokens: d1_changes(results.get(4)),
            throttle_rows: d1_changes(results.get(5)),
        })
    }

    async fn charge_rate_limit(&self, scope: &Scope, window_start: i64, cost: u64) -> Result<u64> {
        let stmt = self
            .db
            .prepare(
                "INSERT INTO rate_limits (app, account_id, window_start, count)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (app, account_id, window_start) DO UPDATE SET count = count + ?4
                 RETURNING count",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_i64(window_start)?,
                d1_u64(cost)?,
            ])
            .map_err(d1_err)?;
        let rows: Vec<RateCountRow> = stmt
            .all()
            .await
            .map_err(d1_err)?
            .results()
            .map_err(d1_err)?;
        Ok(rows.into_iter().next().map_or(cost, |r| r.count.0))
    }

    async fn prepare_zone(
        &self,
        scope: &Scope,
        caller: CallerGuard<'_>,
        zone: &str,
        max_zones: u64,
        now_ms: i64,
    ) -> Result<PrepareZoneResult> {
        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let dev_js = caller
            .device
            .map_or(JsValue::NULL, |d| JsValue::from_str(d.as_str()));
        let dev_param = caller.device.map_or("", DeviceId::as_str);

        let insert_stmt = self
            .db
            .prepare(
                "INSERT INTO zones (app, account_id, zone, last_seq, floor_seq, created_at)
                 SELECT ?1, ?2, ?3, 0, 0, ?4
                 WHERE (SELECT COUNT(*) FROM zones WHERE app = ?1 AND account_id = ?2) < ?5
                   AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?6)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?7 AND window_start = 0)
                   AND ((?8 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?8 AND revoked_seq IS NULL))
                     OR (?8 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2)))
                 ON CONFLICT (app, account_id, zone) DO NOTHING
                 RETURNING zone",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(zone),
                d1_i64(now_ms)?,
                d1_u64(max_zones)?,
                d1_i64(caller.erase_cutoff_ms)?,
                JsValue::from_str(&acct_key),
                dev_js,
            ])
            .map_err(d1_err)?;

        let exists_stmt = self
            .db
            .prepare("SELECT zone FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(zone),
            ])
            .map_err(d1_err)?;

        let erased_stmt = self
            .db
            .prepare("SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;

        let pending_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS n FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
            )
            .bind(&[JsValue::from_str(&acct_key)])
            .map_err(d1_err)?;

        let devs_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS known,
                        COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0) AS active
                 FROM v2_devices WHERE app = ?1 AND account_id = ?2",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(dev_param),
            ])
            .map_err(d1_err)?;

        let count_stmt = self
            .db
            .prepare("SELECT COUNT(*) AS n FROM zones WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![
                insert_stmt,
                exists_stmt,
                erased_stmt,
                pending_stmt,
                devs_stmt,
                count_stmt,
            ])
            .await
            .map_err(d1_err)?;

        let created: Vec<ZoneOnlyRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if created.iter().any(|r| r.zone == zone) {
            return Ok(PrepareZoneResult::Created);
        }

        let erased_rows: Vec<ErasedRow> = results
            .get(2)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if erased_rows
            .into_iter()
            .next()
            .and_then(|r| i64::try_from(r.erased_at.0).ok())
            .is_some_and(|t| t >= caller.erase_cutoff_ms)
        {
            return Ok(PrepareZoneResult::TokenRevoked);
        }

        let pending_rows: Vec<CountRow> = results
            .get(3)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if pending_rows.into_iter().next().is_some_and(|r| r.n.0 > 0) {
            return Ok(PrepareZoneResult::EraseInProgress);
        }

        let dev_rows: Vec<AdmitDeviceRow> = results
            .get(4)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let (known, active) = dev_rows
            .into_iter()
            .next()
            .map_or((0, 0), |r| (r.known.0, r.active.0));
        match caller.device {
            Some(_) if active == 0 => return Ok(PrepareZoneResult::DeviceRevoked),
            None if known > 0 => return Ok(PrepareZoneResult::DeviceTokenNeeded),
            _ => {}
        }

        let existing: Vec<ZoneOnlyRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if existing.iter().any(|r| r.zone == zone) {
            return Ok(PrepareZoneResult::AlreadyExists);
        }

        let zone_count_rows: Vec<CountRow> = results
            .get(5)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let count = zone_count_rows.into_iter().next().map_or(0, |r| r.n.0);
        if count >= max_zones {
            Ok(PrepareZoneResult::ZoneLimit)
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
        let zone_stmt = self
            .db
            .prepare(
                "SELECT last_seq, floor_seq FROM zones
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(zone),
            ])
            .map_err(d1_err)?;

        let rec_stmt = self
            .db
            .prepare(
                "SELECT name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, compacted_at
                 FROM records
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3 AND seq > ?4
                 ORDER BY seq ASC
                 LIMIT ?5",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(zone),
                d1_u64(since)?,
                d1_u64(u64::try_from(limit).map_err(|_| ServerError::Corrupt)?)?,
            ])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![zone_stmt, rec_stmt])
            .await
            .map_err(d1_err)?;
        let zone_rows: Vec<ZoneInfoRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let Some(z) = zone_rows.into_iter().next() else {
            return Ok(None);
        };
        let rec_rows: Vec<V1RecordD1Row> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let mut out = Vec::with_capacity(rec_rows.len());
        for row in rec_rows {
            out.push(v1_record_from_d1(row)?);
        }
        Ok(Some((
            ZoneInfo {
                last_seq: z.last_seq.0,
                floor_seq: z.floor_seq.0,
            },
            out,
        )))
    }

    async fn fetch_zone_record(
        &self,
        scope: &Scope,
        zone: &str,
        name: &str,
    ) -> Result<Option<(ZoneInfo, Option<StoredV1Record>)>> {
        let zone_stmt = self
            .db
            .prepare(
                "SELECT last_seq, floor_seq FROM zones
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(zone),
            ])
            .map_err(d1_err)?;

        let rec_stmt = self
            .db
            .prepare(
                "SELECT name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, compacted_at
                 FROM records
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3 AND name = ?4",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(zone),
                JsValue::from_str(name),
            ])
            .map_err(d1_err)?;

        let results = self
            .db
            .batch(vec![zone_stmt, rec_stmt])
            .await
            .map_err(d1_err)?;
        let zone_rows: Vec<ZoneInfoRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let Some(z) = zone_rows.into_iter().next() else {
            return Ok(None);
        };
        let rec_rows: Vec<V1RecordD1Row> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let record = rec_rows
            .into_iter()
            .next()
            .map(v1_record_from_d1)
            .transpose()?;
        Ok(Some((
            ZoneInfo {
                last_seq: z.last_seq.0,
                floor_seq: z.floor_seq.0,
            },
            record,
        )))
    }

    async fn load_zone_save_prefetch(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<ZoneSavePrefetch> {
        let zone_stmt = self
            .db
            .prepare(
                "SELECT last_seq, floor_seq FROM zones
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(zone),
            ])
            .map_err(d1_err)?;

        let used_stmt = self
            .db
            .prepare(
                "SELECT COALESCE(SUM(size_bytes), 0) AS n FROM records
                 WHERE app = ?1 AND account_id = ?2",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;

        let mut stmts = vec![zone_stmt, used_stmt];
        if !names.is_empty() {
            let names_json =
                serde_json::to_string(names).map_err(|e| ServerError::Storage(e.to_string()))?;
            let existing_stmt = self
                .db
                .prepare(
                    "SELECT name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, compacted_at
                     FROM records
                     WHERE app = ?1 AND account_id = ?2 AND zone = ?3
                       AND name IN (SELECT value FROM json_each(?4))",
                )
                .bind(&[
                    JsValue::from_str(scope.app()),
                    JsValue::from_str(scope.account()),
                    JsValue::from_str(zone),
                    JsValue::from_str(&names_json),
                ])
                .map_err(d1_err)?;
            stmts.push(existing_stmt);
        }

        let results = self.db.batch(stmts).await.map_err(d1_err)?;
        let zone_rows: Vec<ZoneInfoRow> = results
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let zone_info = zone_rows.into_iter().next().map(|z| ZoneInfo {
            last_seq: z.last_seq.0,
            floor_seq: z.floor_seq.0,
        });

        let used_rows: Vec<CountRow> = results
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let used_bytes = used_rows.into_iter().next().map_or(0, |r| r.n.0);

        let mut existing = BTreeMap::new();
        if let Some(res) = results.get(2) {
            let rows: Vec<V1RecordD1Row> = res.results().map_err(d1_err)?;
            for row in rows {
                let rec = v1_record_from_d1(row)?;
                existing.insert(rec.name.clone(), rec);
            }
        }

        Ok(ZoneSavePrefetch {
            zone: zone_info,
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
        if writes.is_empty() {
            return Ok(ZoneCommitResult::Committed(Vec::new()));
        }

        let acct_key = format!("{}|{}", scope.app(), scope.account());
        let dev_js = caller
            .device
            .map_or(JsValue::NULL, |d| JsValue::from_str(d.as_str()));
        let dev_param = caller.device.map_or("", DeviceId::as_str);

        let mut stmts = Vec::with_capacity(writes.len().saturating_add(1));
        for (idx, w) in writes.iter().enumerate() {
            let offset = u64::try_from(idx.saturating_add(1)).map_err(|_| ServerError::Corrupt)?;
            let deleted_js = match w.deleted_at {
                Some(ts) => d1_i64(ts)?,
                None => JsValue::NULL,
            };
            let r2_js = match w.r2_key.as_deref() {
                Some(k) => JsValue::from_str(k),
                None => JsValue::NULL,
            };
            let enc_js = d1_blob_opt(w.enc.as_deref());

            let stmt = match (w.policy, w.expected_version) {
                (ZoneSavePolicy::Overwrite, _) => self
                    .db
                    .prepare(
                        "INSERT INTO records (app, account_id, zone, name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, created_at, compacted_at)
                         SELECT ?1, ?2, ?3, ?4, ?5,
                                (SELECT last_seq + ?14 FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3),
                                1, ?6, ?7, ?8, ?9, ?10, ?15, NULL
                         WHERE EXISTS (SELECT 1 FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3)
                           AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?11)
                           AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?12 AND window_start = 0)
                           AND ((?13 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?13 AND revoked_seq IS NULL))
                             OR (?13 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2)))
                         ON CONFLICT (app, account_id, zone, name) DO UPDATE SET
                           type = excluded.type,
                           seq = excluded.seq,
                           version = records.version + 1,
                           updated_at = excluded.updated_at,
                           deleted_at = excluded.deleted_at,
                           enc = excluded.enc,
                           r2_key = excluded.r2_key,
                           size_bytes = excluded.size_bytes,
                           compacted_at = NULL
                         RETURNING version, seq",
                    )
                    .bind(&[
                        JsValue::from_str(scope.app()),
                        JsValue::from_str(scope.account()),
                        JsValue::from_str(zone),
                        JsValue::from_str(&w.name),
                        JsValue::from_str(&w.record_type),
                        d1_i64(w.updated_at)?,
                        deleted_js,
                        enc_js,
                        r2_js,
                        d1_u64(w.size_bytes)?,
                        d1_i64(caller.erase_cutoff_ms)?,
                        JsValue::from_str(&acct_key),
                        dev_js.clone(),
                        d1_u64(offset)?,
                        d1_i64(now_ms)?,
                    ])
                    .map_err(d1_err)?,
                (ZoneSavePolicy::IfServerUnchanged, None) => self
                    .db
                    .prepare(
                        "INSERT INTO records (app, account_id, zone, name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, created_at, compacted_at)
                         SELECT ?1, ?2, ?3, ?4, ?5,
                                (SELECT last_seq + ?14 FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3),
                                1, ?6, ?7, ?8, ?9, ?10, ?15, NULL
                         WHERE EXISTS (SELECT 1 FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3)
                           AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?11)
                           AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?12 AND window_start = 0)
                           AND ((?13 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?13 AND revoked_seq IS NULL))
                             OR (?13 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2)))
                         ON CONFLICT (app, account_id, zone, name) DO NOTHING
                         RETURNING version, seq",
                    )
                    .bind(&[
                        JsValue::from_str(scope.app()),
                        JsValue::from_str(scope.account()),
                        JsValue::from_str(zone),
                        JsValue::from_str(&w.name),
                        JsValue::from_str(&w.record_type),
                        d1_i64(w.updated_at)?,
                        deleted_js,
                        enc_js,
                        r2_js,
                        d1_u64(w.size_bytes)?,
                        d1_i64(caller.erase_cutoff_ms)?,
                        JsValue::from_str(&acct_key),
                        dev_js.clone(),
                        d1_u64(offset)?,
                        d1_i64(now_ms)?,
                    ])
                    .map_err(d1_err)?,
                (ZoneSavePolicy::IfServerUnchanged, Some(expected)) => self
                    .db
                    .prepare(
                        "UPDATE records
                         SET type = ?5,
                             seq = (SELECT last_seq + ?14 FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3),
                             version = version + 1,
                             updated_at = ?6,
                             deleted_at = ?7,
                             enc = ?8,
                             r2_key = ?9,
                             size_bytes = ?10,
                             compacted_at = NULL
                         WHERE app = ?1 AND account_id = ?2 AND zone = ?3 AND name = ?4 AND version = ?15
                           AND EXISTS (SELECT 1 FROM zones WHERE app = ?1 AND account_id = ?2 AND zone = ?3)
                           AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?11)
                           AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?12 AND window_start = 0)
                           AND ((?13 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?13 AND revoked_seq IS NULL))
                             OR (?13 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2)))
                         RETURNING version, seq",
                    )
                    .bind(&[
                        JsValue::from_str(scope.app()),
                        JsValue::from_str(scope.account()),
                        JsValue::from_str(zone),
                        JsValue::from_str(&w.name),
                        JsValue::from_str(&w.record_type),
                        d1_i64(w.updated_at)?,
                        deleted_js,
                        enc_js,
                        r2_js,
                        d1_u64(w.size_bytes)?,
                        d1_i64(caller.erase_cutoff_ms)?,
                        JsValue::from_str(&acct_key),
                        dev_js.clone(),
                        d1_u64(offset)?,
                        d1_u64(expected)?,
                    ])
                    .map_err(d1_err)?,
            };
            stmts.push(stmt);
        }

        let total_n = u64::try_from(writes.len()).map_err(|_| ServerError::Corrupt)?;
        let bump_stmt = self
            .db
            .prepare(
                "UPDATE zones SET last_seq = last_seq + ?4
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3
                   AND NOT EXISTS (SELECT 1 FROM erased_accounts WHERE app = ?1 AND account_id = ?2 AND erased_at >= ?5)
                   AND NOT EXISTS (SELECT 1 FROM v2_throttle WHERE scope = 'erase_pending' AND key = ?6 AND window_start = 0)
                   AND ((?7 IS NOT NULL AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?7 AND revoked_seq IS NULL))
                     OR (?7 IS NULL AND NOT EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2)))",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(zone),
                d1_u64(total_n)?,
                d1_i64(caller.erase_cutoff_ms)?,
                JsValue::from_str(&acct_key),
                dev_js,
            ])
            .map_err(d1_err)?;
        stmts.push(bump_stmt);

        let results = self.db.batch(stmts).await.map_err(d1_err)?;
        if d1_changes(results.get(writes.len())) > 0 {
            let mut outcomes = Vec::with_capacity(writes.len());
            for i in 0..writes.len() {
                let rows: Vec<VersionSeqRow> = results
                    .get(i)
                    .ok_or(ServerError::Corrupt)?
                    .results()
                    .map_err(d1_err)?;
                match rows.into_iter().next() {
                    Some(row) => outcomes.push(ZoneWriteOutcome::Saved {
                        version: row.version.0,
                        seq: row.seq.0,
                    }),
                    None => outcomes.push(ZoneWriteOutcome::Lost),
                }
            }
            return Ok(ZoneCommitResult::Committed(outcomes));
        }

        // Guard failed or zone missing: diagnose in one batch (zero rows were written).
        let erased_stmt = self
            .db
            .prepare("SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
            ])
            .map_err(d1_err)?;
        let pending_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS n FROM v2_throttle
                 WHERE scope = 'erase_pending' AND key = ?1 AND window_start = 0",
            )
            .bind(&[JsValue::from_str(&acct_key)])
            .map_err(d1_err)?;
        let devs_stmt = self
            .db
            .prepare(
                "SELECT COUNT(*) AS known,
                        COALESCE(SUM(CASE WHEN device = ?3 AND revoked_seq IS NULL THEN 1 ELSE 0 END), 0) AS active
                 FROM v2_devices WHERE app = ?1 AND account_id = ?2",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(dev_param),
            ])
            .map_err(d1_err)?;
        let diag = self
            .db
            .batch(vec![erased_stmt, pending_stmt, devs_stmt])
            .await
            .map_err(d1_err)?;

        let erased_rows: Vec<ErasedRow> = diag
            .first()
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if erased_rows
            .into_iter()
            .next()
            .and_then(|r| i64::try_from(r.erased_at.0).ok())
            .is_some_and(|t| t >= caller.erase_cutoff_ms)
        {
            return Ok(ZoneCommitResult::TokenRevoked);
        }
        let pending_rows: Vec<CountRow> = diag
            .get(1)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        if pending_rows.into_iter().next().is_some_and(|r| r.n.0 > 0) {
            return Ok(ZoneCommitResult::EraseInProgress);
        }
        let dev_rows: Vec<AdmitDeviceRow> = diag
            .get(2)
            .ok_or(ServerError::Corrupt)?
            .results()
            .map_err(d1_err)?;
        let (known, active) = dev_rows
            .into_iter()
            .next()
            .map_or((0, 0), |r| (r.known.0, r.active.0));
        match caller.device {
            Some(_) if active == 0 => Ok(ZoneCommitResult::DeviceRevoked),
            None if known > 0 => Ok(ZoneCommitResult::DeviceTokenNeeded),
            _ => Ok(ZoneCommitResult::ZoneMissing),
        }
    }

    async fn load_zone_records_by_names(
        &self,
        scope: &Scope,
        zone: &str,
        names: &[String],
    ) -> Result<BTreeMap<String, StoredV1Record>> {
        if names.is_empty() {
            return Ok(BTreeMap::new());
        }
        let names_json =
            serde_json::to_string(names).map_err(|e| ServerError::Storage(e.to_string()))?;
        let stmt = self
            .db
            .prepare(
                "SELECT name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, compacted_at
                 FROM records
                 WHERE app = ?1 AND account_id = ?2 AND zone = ?3
                   AND name IN (SELECT value FROM json_each(?4))",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(zone),
                JsValue::from_str(&names_json),
            ])
            .map_err(d1_err)?;
        let rows: Vec<V1RecordD1Row> = stmt
            .all()
            .await
            .map_err(d1_err)?
            .results()
            .map_err(d1_err)?;
        let mut out = BTreeMap::new();
        for row in rows {
            let rec = v1_record_from_d1(row)?;
            out.insert(rec.name.clone(), rec);
        }
        Ok(out)
    }
}

pub(crate) fn d1_changes(res: Option<&worker::D1Result>) -> u64 {
    res.and_then(|r| r.meta().ok().flatten())
        .and_then(|m| m.changes)
        .and_then(|c| u64::try_from(c).ok())
        .unwrap_or(0)
}
