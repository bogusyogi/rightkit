//! D1 [`FileLedger`], running the same SQL as the SQLite one.

#![forbid(unsafe_code)]

use async_trait::async_trait;
use rightkit_vault_sync_server::ledger::{
    BACKFILL_SQL, CLEAR_TOMBSTONES_SQL, COMMIT_SQL, DUE_SQL, FIND_SQL, IS_BACKFILLED_SQL,
    MARK_BACKFILLED_SQL, PAGE_SQL, RELEASE_SQL, REMOVE_SQL, RESERVE_SQL, TOMBSTONE_SQL,
};
use rightkit_vault_sync_server::{
    FileCaps, FileLedger, LedgerFile, Result, Scope, ServerError, MAX_SEQUENCE,
};
use serde::Deserialize;
use wasm_bindgen::JsValue;

use crate::d1_store::{d1_changes, d1_err, d1_i64, d1_u64, D1SyncStore};

#[derive(Deserialize)]
struct Row {
    app: String,
    account_id: String,
    id: String,
    size: f64,
    sha256: Option<String>,
    state: f64,
    at: f64,
    expires_at: Option<f64>,
}

impl From<Row> for LedgerFile {
    fn from(row: Row) -> Self {
        LedgerFile {
            app: row.app,
            account: row.account_id,
            id: row.id,
            size: row.size as u64,
            sha256: row.sha256,
            committed: row.state != 0.0,
            at: row.at as i64,
            expires_at: row.expires_at.map(|at| at as i64),
        }
    }
}

#[derive(Deserialize)]
struct Backfilled {
    backfilled: f64,
}

fn text(value: &str) -> JsValue {
    JsValue::from_str(value)
}

fn optional(value: Option<&str>) -> JsValue {
    value.map_or_else(JsValue::null, JsValue::from_str)
}

impl D1SyncStore {
    async fn ledger_write(&self, sql: &str, args: &[JsValue]) -> Result<u64> {
        let result = self
            .db()
            .prepare(sql)
            .bind(args)
            .map_err(d1_err)?
            .run()
            .await
            .map_err(d1_err)?;
        Ok(d1_changes(Some(&result)))
    }

    async fn ledger_rows(&self, sql: &str, args: &[JsValue]) -> Result<Vec<LedgerFile>> {
        let result = self
            .db()
            .prepare(sql)
            .bind(args)
            .map_err(d1_err)?
            .all()
            .await
            .map_err(d1_err)?;
        let rows = result.results::<Row>().map_err(d1_err)?;
        Ok(rows.into_iter().map(LedgerFile::from).collect())
    }
}

#[async_trait(?Send)]
impl FileLedger for D1SyncStore {
    async fn is_backfilled(&self, scope: &Scope) -> Result<bool> {
        let row = self
            .db()
            .prepare(IS_BACKFILLED_SQL)
            .bind(&[text(scope.app()), text(scope.account())])
            .map_err(d1_err)?
            .first::<Backfilled>(None)
            .await
            .map_err(d1_err)?;
        Ok(row.is_some_and(|r| r.backfilled != 0.0))
    }

    async fn backfill(&self, scope: &Scope, files: &[LedgerFile], done: bool) -> Result<()> {
        let rows: Vec<(&str, u64, i64)> = files
            .iter()
            .map(|f| (f.id.as_str(), f.size, f.at))
            .collect();
        let json = serde_json::to_string(&rows).map_err(|_| ServerError::Corrupt)?;
        let app = text(scope.app());
        let acct = text(scope.account());
        let mut stmts = vec![self
            .db()
            .prepare(BACKFILL_SQL)
            .bind(&[app.clone(), acct.clone(), text(&json)])
            .map_err(d1_err)?];
        if done {
            stmts.push(
                self.db()
                    .prepare(MARK_BACKFILLED_SQL)
                    .bind(&[app.clone(), acct.clone()])
                    .map_err(d1_err)?,
            );
            stmts.push(
                self.db()
                    .prepare(CLEAR_TOMBSTONES_SQL)
                    .bind(&[app, acct])
                    .map_err(d1_err)?,
            );
        }
        self.db().batch(stmts).await.map_err(d1_err)?;
        Ok(())
    }

    async fn reserve(&self, file: &LedgerFile, caps: FileCaps) -> Result<bool> {
        let expires = match file.expires_at {
            Some(at) => d1_i64(at)?,
            None => JsValue::null(),
        };
        let changed = self
            .ledger_write(
                RESERVE_SQL,
                &[
                    text(&file.app),
                    text(&file.account),
                    text(&file.id),
                    d1_u64(file.size)?,
                    optional(file.sha256.as_deref()),
                    d1_i64(file.at)?,
                    d1_u64(caps.bytes.min(MAX_SEQUENCE))?,
                    d1_u64(caps.files.min(MAX_SEQUENCE))?,
                    expires,
                ],
            )
            .await?;
        Ok(changed > 0)
    }

    async fn commit(&self, file: &LedgerFile) -> Result<bool> {
        let expires = match file.expires_at {
            Some(at) => d1_i64(at)?,
            None => JsValue::null(),
        };
        self.ledger_write(
            COMMIT_SQL,
            &[
                text(&file.app),
                text(&file.account),
                text(&file.id),
                d1_u64(file.size)?,
                optional(file.sha256.as_deref()),
                d1_i64(file.at)?,
                expires,
            ],
        )
        .await?;
        let found = self
            .ledger_rows(
                FIND_SQL,
                &[text(&file.app), text(&file.account), text(&file.id)],
            )
            .await?;
        Ok(!found.is_empty())
    }

    async fn release(&self, file: &LedgerFile) -> Result<()> {
        self.ledger_write(
            RELEASE_SQL,
            &[
                text(&file.app),
                text(&file.account),
                text(&file.id),
                optional(file.sha256.as_deref()),
            ],
        )
        .await?;
        Ok(())
    }

    async fn remove(&self, scope: &Scope, ids: &[String]) -> Result<()> {
        let json = serde_json::to_string(ids).map_err(|_| ServerError::Corrupt)?;
        let app = text(scope.app());
        let acct = text(scope.account());
        let json_val = text(&json);
        let stmts = vec![
            self.db()
                .prepare(TOMBSTONE_SQL)
                .bind(&[app.clone(), acct.clone(), json_val.clone()])
                .map_err(d1_err)?,
            self.db()
                .prepare(REMOVE_SQL)
                .bind(&[app, acct, json_val])
                .map_err(d1_err)?,
        ];
        self.db().batch(stmts).await.map_err(d1_err)?;
        Ok(())
    }

    async fn find(&self, scope: &Scope, id: &str) -> Result<Option<LedgerFile>> {
        Ok(self
            .ledger_rows(
                FIND_SQL,
                &[text(scope.app()), text(scope.account()), text(id)],
            )
            .await?
            .pop())
    }

    async fn page(
        &self,
        scope: &Scope,
        after: &str,
        now_ms: i64,
        limit: usize,
    ) -> Result<Vec<LedgerFile>> {
        self.ledger_rows(
            PAGE_SQL,
            &[
                text(scope.app()),
                text(scope.account()),
                text(after),
                d1_i64(now_ms)?,
                d1_u64(limit as u64)?,
            ],
        )
        .await
    }

    async fn due(&self, stale_before: i64, now_ms: i64, limit: usize) -> Result<Vec<LedgerFile>> {
        self.ledger_rows(
            DUE_SQL,
            &[
                d1_i64(stale_before)?,
                d1_i64(now_ms)?,
                d1_u64(limit as u64)?,
            ],
        )
        .await
    }
}
