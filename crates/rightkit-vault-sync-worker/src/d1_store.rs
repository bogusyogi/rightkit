//! Cloudflare D1 [`SyncStore`] implementation targeting `0003_account_log.sql`
//! (`v2_roster`, `v2_devices`, `v2_log`).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;

use async_trait::async_trait;
use js_sys::Uint8Array;
use rightkit_vault_sync::{Action, DeviceId, Hash, Roster, RosterEntry, ZERO_HASH};
use rightkit_vault_sync_server::{
    decode_hash_hex, decode_stored_op, encode_hash_hex, AdmissionSnapshot, AppendRosterResult,
    AppendRowResult, CallerDeviceState, ClaimOwnerResult, DeviceRecord, DeviceSessionLookup,
    LogHead, LogSnapshot, NewLogRow, Result, RosterAppendSnapshot, RosterHead, RosterPage, Scope,
    ServerError, StoredLogRow, SyncStore, MAX_ROSTER_ENTRIES, MAX_SEQUENCE,
};
use serde::de::{self, Deserializer, SeqAccess, Visitor};
use serde::Deserialize;
use wasm_bindgen::JsValue;
use worker::D1Database;

/// Cloudflare D1-backed [`SyncStore`].
pub struct D1SyncStore {
    db: D1Database,
}

impl D1SyncStore {
    pub fn new(db: D1Database) -> Self {
        Self { db }
    }
}

fn d1_err(err: worker::Error) -> ServerError {
    ServerError::Storage(err.to_string())
}

/// Bind a non-negative integer within JS's exact 53-bit integer range (D1 does not support BigInt).
fn d1_u64(v: u64) -> Result<JsValue> {
    if v > MAX_SEQUENCE {
        return Err(ServerError::Corrupt);
    }
    Ok(JsValue::from_f64(v as f64))
}

fn d1_i64(v: i64) -> Result<JsValue> {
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

#[async_trait(?Send)]
impl SyncStore for D1SyncStore {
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

        let mut stmts = Vec::with_capacity(if check_owner { 4 } else { 3 });
        stmts.push(erased_stmt);
        stmts.push(rate_stmt);
        stmts.push(devices_stmt);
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

        let owner = if check_owner {
            let owner_rows: Vec<OwnerRow> = results
                .get(3)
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

        let owner_stmt = self
            .db
            .prepare(
                "INSERT INTO v2_deployment_owner (singleton, app, account_id, root_device, claimed_at)
                 SELECT 1, ?1, ?2, ?3, ?4
                 WHERE NOT EXISTS (SELECT 1 FROM v2_deployment_owner WHERE singleton = 1)
                   AND NOT EXISTS (SELECT 1 FROM v2_roster)
                   AND NOT EXISTS (SELECT 1 FROM v2_devices)
                 ON CONFLICT (singleton) DO NOTHING
                 RETURNING singleton",
            )
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(entry.device.as_str()),
                d1_i64(now_ms)?,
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
        let enc_key_hex = encode_hash_hex(&entry.enc_key);
        let reuse_stmt = self
            .db
            .prepare(
                "SELECT 1 AS hit FROM v2_roster
                 WHERE app = ?1 AND account_id = ?2 AND action = 'Enroll'
                   AND (json_extract(entry, '$.sign_key') IN (?3, ?4)
                        OR json_extract(entry, '$.enc_key') IN (?3, ?4))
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

        let roster_stmt = self
            .db
            .prepare(
                "INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
                 WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2)
                   AND ?5 = COALESCE((SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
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
            ])
            .map_err(d1_err)?;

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

        let check = self
            .db
            .prepare("SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3")
            .bind(&[
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                d1_u64(entry.seq)?,
            ])
            .map_err(d1_err)?;
        let existing: Option<HashOnlyRow> = check.first(None).await.map_err(d1_err)?;
        if existing.as_ref().is_some_and(|r| r.hash == hash_hex) {
            return Ok(AppendRosterResult::AlreadyPresent {
                head_seq: entry.seq,
                head_hash: *hash,
            });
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
        let insert_stmt = self
            .db
            .prepare(
                "INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at)
                 VALUES (?1, 'device', ?2, ?3, ?4, 0, ?5, ?6)",
            )
            .bind(&[
                JsValue::from_str(challenge_hex),
                JsValue::from_str(scope.app()),
                JsValue::from_str(scope.account()),
                JsValue::from_str(device.as_str()),
                d1_i64(created_at)?,
                d1_i64(expires_at)?,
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

        Ok(LogSnapshot {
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
            ])
            .map_err(d1_err)?;

        let inserted: Option<SeqOnlyRow> = stmt.first(None).await.map_err(d1_err)?;
        if inserted.is_some_and(|r| r.seq.0 == row.seq) {
            return Ok(AppendRowResult::Accepted);
        }

        // Resolve why the conditional insert did not land: duplicate op_id, revoked device, or concurrent writer.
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
}
