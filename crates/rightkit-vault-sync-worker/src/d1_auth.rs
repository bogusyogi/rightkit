//! D1 [`AuthStore`] and [`CompactionStore`]: the same statements the SQLite backend runs.

use std::collections::BTreeSet;

use async_trait::async_trait;
use rightkit_vault_sync::DeviceId;
use rightkit_vault_sync_server::compaction::sql as compaction_sql;
use rightkit_vault_sync_server::worker_auth::sql as auth_sql;
use rightkit_vault_sync_server::{
    decode_hash_hex, decode_stored_op, encode_hash_hex, AuthStore, CompactionStore, LogMeta,
    Result, Scope, ServerError, WorkerAuthRecord,
};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use wasm_bindgen::JsValue;

use crate::d1_store::{d1_err, d1_i64, d1_u64, D1SyncStore};

#[derive(Deserialize)]
struct AuthRow {
    public_key: String,
    salt: String,
    kdf: String,
}

/// D1 returns integers as JS numbers; every value read here is within the exact range.
#[derive(Deserialize)]
struct NumberRow {
    #[serde(alias = "n", alias = "expires_at", alias = "blocked_until")]
    value: f64,
}

#[derive(Deserialize)]
struct MetaRow {
    seq: f64,
    op: String,
    has_body: f64,
}

#[derive(Deserialize)]
struct HeaderRow {
    header: String,
}

#[derive(Deserialize)]
struct ReaderRow {
    device: String,
}

fn text(value: &str) -> JsValue {
    JsValue::from_str(value)
}

impl D1SyncStore {
    async fn first<T: DeserializeOwned>(
        &self,
        statement: &str,
        values: &[JsValue],
    ) -> Result<Option<T>> {
        self.db()
            .prepare(statement)
            .bind(values)
            .map_err(d1_err)?
            .first(None)
            .await
            .map_err(d1_err)
    }

    async fn all<T: DeserializeOwned>(
        &self,
        statement: &str,
        values: &[JsValue],
    ) -> Result<Vec<T>> {
        self.db()
            .prepare(statement)
            .bind(values)
            .map_err(d1_err)?
            .all()
            .await
            .map_err(d1_err)?
            .results()
            .map_err(d1_err)
    }

    async fn run(&self, statement: &str, values: &[JsValue]) -> Result<()> {
        self.db()
            .prepare(statement)
            .bind(values)
            .map_err(d1_err)?
            .run()
            .await
            .map_err(d1_err)?;
        Ok(())
    }
}

#[async_trait(?Send)]
impl AuthStore for D1SyncStore {
    async fn load_worker_auth(&self, scope: &Scope) -> Result<Option<WorkerAuthRecord>> {
        let row: Option<AuthRow> = self
            .first(
                auth_sql::LOAD_AUTH,
                &[text(scope.app()), text(scope.account())],
            )
            .await?;
        row.map(|row| {
            Ok(WorkerAuthRecord {
                public_key: decode_hash_hex(&row.public_key)?,
                salt_hex: row.salt,
                kdf_json: row.kdf,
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
        let mut values = vec![
            text(scope.app()),
            text(scope.account()),
            text(&encode_hash_hex(&record.public_key)),
            text(&record.salt_hex),
            text(&record.kdf_json),
            d1_i64(now_ms)?,
        ];
        let statement = match expected {
            None => auth_sql::INSERT_AUTH,
            Some(old) => {
                values.push(text(&encode_hash_hex(old)));
                auth_sql::REPLACE_AUTH
            }
        };
        let written: Option<NumberRow> = self.first(statement, &values).await?;
        Ok(written.is_some())
    }

    async fn insert_once(&self, id: &str, expires_at_ms: i64) -> Result<bool> {
        let written: Option<NumberRow> = self
            .first(auth_sql::INSERT_ONCE, &[text(id), d1_i64(expires_at_ms)?])
            .await?;
        Ok(written.is_some())
    }

    async fn take_once(&self, id: &str, now_ms: i64) -> Result<Option<i64>> {
        let taken: Option<NumberRow> = self
            .first(auth_sql::TAKE_ONCE, &[text(id), d1_i64(now_ms)?])
            .await?;
        Ok(taken.map(|row| row.value as i64))
    }

    async fn count_proof_attempt(&self, key: &str, now_ms: i64) -> Result<i64> {
        let row: Option<NumberRow> = self
            .first(auth_sql::COUNT_ATTEMPT, &[text(key), d1_i64(now_ms)?])
            .await?;
        row.map(|row| row.value as i64).ok_or(ServerError::Corrupt)
    }

    async fn clear_proof_attempts(&self, key: &str) -> Result<()> {
        self.run(auth_sql::CLEAR_ATTEMPTS, &[text(key)]).await
    }

    async fn load_vault_header(&self, scope: &Scope) -> Result<Option<String>> {
        let row: Option<HeaderRow> = self
            .first(
                auth_sql::LOAD_HEADER,
                &[text(scope.app()), text(scope.account())],
            )
            .await?;
        Ok(row.map(|row| row.header))
    }

    async fn put_vault_header(&self, scope: &Scope, header: &str, now_ms: i64) -> Result<()> {
        self.run(
            auth_sql::PUT_HEADER,
            &[
                text(scope.app()),
                text(scope.account()),
                text(header),
                d1_i64(now_ms)?,
            ],
        )
        .await
    }
}

#[async_trait(?Send)]
impl CompactionStore for D1SyncStore {
    async fn record_log_reader(&self, scope: &Scope, device: &DeviceId) -> Result<()> {
        self.run(
            compaction_sql::INSERT_READER,
            &[
                text(scope.app()),
                text(scope.account()),
                text(device.as_str()),
            ],
        )
        .await
    }

    async fn load_log_readers(&self, scope: &Scope) -> Result<BTreeSet<DeviceId>> {
        let rows: Vec<ReaderRow> = self
            .all(
                compaction_sql::LOAD_READERS,
                &[text(scope.app()), text(scope.account())],
            )
            .await?;
        rows.iter()
            .map(|row| DeviceId::parse(&row.device).map_err(|_| ServerError::Corrupt))
            .collect()
    }

    async fn load_log_meta(
        &self,
        scope: &Scope,
        after: u64,
        through: u64,
        limit: usize,
    ) -> Result<Vec<LogMeta>> {
        let rows: Vec<MetaRow> = self
            .all(
                compaction_sql::LOAD_META,
                &[
                    text(scope.app()),
                    text(scope.account()),
                    d1_u64(after)?,
                    d1_u64(through)?,
                    d1_u64(u64::try_from(limit).map_err(|_| ServerError::Corrupt)?)?,
                ],
            )
            .await?;
        rows.into_iter()
            .map(|row| {
                Ok(LogMeta {
                    seq: row.seq as u64,
                    op: decode_stored_op(&row.op, None)?,
                    has_body: row.has_body != 0.0,
                })
            })
            .collect()
    }

    async fn compact_log_rows(&self, scope: &Scope, seqs: &[u64]) -> Result<()> {
        let list = serde_json::to_string(seqs).map_err(|e| ServerError::Encoding(e.to_string()))?;
        self.run(
            compaction_sql::COMPACT_ROWS,
            &[text(scope.app()), text(scope.account()), text(&list)],
        )
        .await
    }

    async fn load_freed_bytes(&self, scope: &Scope) -> Result<u64> {
        let row: Option<NumberRow> = self
            .first(
                compaction_sql::FREED_BYTES,
                &[text(scope.app()), text(scope.account())],
            )
            .await?;
        Ok(row.map_or(0, |row| row.value as u64))
    }
}
