//! Cloudflare D1 [`SyncStore`] implementation targeting `0003_account_log.sql`
//! (`v2_roster`, `v2_devices`, `v2_log`).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;

use async_trait::async_trait;
use js_sys::Uint8Array;
use rightkit_vault_sync::{DeviceId, Hash, Roster, RosterEntry, ZERO_HASH};
use rightkit_vault_sync_server::{
    decode_hash_hex, decode_stored_op, encode_hash_hex, AppendRowResult, LogHead, NewLogRow,
    Result, Scope, ServerError, StoredLogRow, SyncStore, MAX_ROSTER_ENTRIES, MAX_SEQUENCE,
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
