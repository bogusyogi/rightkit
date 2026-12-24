//! Manual metric import: `MetricImportStore` over `metric_imports` and `metric_import_values` (schema v14).

use rightkit_db::rusqlite::{self, params, OptionalExtension, Row};
use rightkit_social_analytics::metric_import::{self, MetricImportStore, StoredValue};
use rightkit_social_analytics::protocol::{MetricImportRecord, Scope};
use rightkit_social_publish::util::db_err;

use super::{AnalyticsSql, ChannelDb};
use crate::Fail;

const INSERT_IMPORT: &str = "
INSERT INTO metric_imports (venture, channel, account, import_id, platform, source_note, source, request_json,
    rows_written, observations_written, created_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)";

const INSERT_VALUE: &str = "
INSERT INTO metric_import_values (venture, channel, account, import_id, row_no, job_id, platform, remote_post_id,
    metric, observed_at, value, source)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";

/// The record columns, in the order `read_import_record` reads them.
const RECORD_COLUMNS: &str =
    "import_id, platform, source_note, source, created_at, rows_written, observations_written";

/// Reads one record from the columns named by `RECORD_COLUMNS`.
fn read_import_record(r: &Row<'_>, scope: &Scope) -> rusqlite::Result<MetricImportRecord> {
    Ok(MetricImportRecord {
        scope: scope.clone(),
        import_id: r.get(0)?,
        platform: r.get(1)?,
        source_note: r.get(2)?,
        source: r.get(3)?,
        created_at: r.get(4)?,
        rows_written: r.get(5)?,
        observations_written: r.get(6)?,
    })
}

impl<H: ChannelDb + ?Sized> MetricImportStore for AnalyticsSql<'_, H> {
    fn published_jobs(&self, scope: &Scope) -> Result<Vec<metric_import::PublishedJob>, Fail> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT job_id, platform, remote_json FROM publish_jobs
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND status = 'complete'
                 ORDER BY created_at, job_id",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![scope.venture, scope.channel, scope.account], |r| {
                Ok(metric_import::PublishedJob {
                    job_id: r.get(0)?,
                    platform: r.get(1)?,
                    remote_json: r.get(2)?,
                })
            })
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn load_import(
        &self,
        scope: &Scope,
        import_id: &str,
    ) -> Result<Option<(String, MetricImportRecord)>, Fail> {
        let sql = format!(
            "SELECT {RECORD_COLUMNS}, request_json FROM metric_imports
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND import_id = ?4"
        );
        self.conn()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, import_id],
                |r| {
                    let request: String = r.get(7)?;
                    Ok((request, read_import_record(r, scope)?))
                },
            )
            .optional()
            .map_err(db_err)
    }

    fn list_imports(&self, scope: &Scope) -> Result<Vec<MetricImportRecord>, Fail> {
        let sql = format!(
            "SELECT {RECORD_COLUMNS} FROM metric_imports
             WHERE venture = ?1 AND channel = ?2 AND account = ?3
             ORDER BY created_at, import_id"
        );
        let mut stmt = self.conn().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params![scope.venture, scope.channel, scope.account], |r| {
                read_import_record(r, scope)
            })
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn insert_import(&self, record: &MetricImportRecord, request: &str) -> Result<(), Fail> {
        self.conn()
            .execute(
                INSERT_IMPORT,
                params![
                    record.scope.venture,
                    record.scope.channel,
                    record.scope.account,
                    record.import_id,
                    record.platform,
                    record.source_note,
                    record.source,
                    request,
                    record.rows_written,
                    record.observations_written,
                    record.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn insert_value(
        &self,
        record: &MetricImportRecord,
        value: &StoredValue<'_>,
    ) -> Result<(), Fail> {
        self.conn()
            .execute(
                INSERT_VALUE,
                params![
                    record.scope.venture,
                    record.scope.channel,
                    record.scope.account,
                    record.import_id,
                    value.row_no,
                    value.job_id,
                    record.platform,
                    value.remote_post_id,
                    value.metric,
                    value.observed_at,
                    value.value,
                    record.source
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }
}
