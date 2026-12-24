//! Platform insights: `AnalyticsStore` over `analytics_pulls`, `metric_observations` (schema v6 and v28),
//! `publish_job_lineage` (v29) and the stored values of manual imports. The base URL rule and the one HTTP GET
//! are the host's ([`InsightsHost`]).

use rightkit_db::rusqlite::{self, params, OptionalExtension, Row};
use rightkit_social_analytics::analytics::{AnalyticsStore, NewObservation, PublishedRow, Reading};
use rightkit_social_analytics::protocol::{
    AnalyticsLineage, AnalyticsObservation, AnalyticsPull, Scope,
};
use rightkit_social_publish::http::Reply;
use rightkit_social_publish::util::db_err;

use super::{AnalyticsSql, InsightsHost};
use crate::Fail;

/// The only source an api pull stores.
const SOURCE: &str = "api";

const INSERT_PULL: &str = "
INSERT INTO analytics_pulls (pull_id, venture, channel, account, window_name, observed_at, started_at, finished_at,
    state, stop_code, posts_total, posts_observed, posts_skipped, posts_not_read, observations_written, outcomes_json)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)";

const INSERT_OBSERVATION: &str = "
INSERT INTO metric_observations (venture, channel, account, job_id, platform, remote_post_id, published_at, metric,
    state, value, observed_at, window_name, source, pull_id)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)";

/// Every observation in scope as one set: the api rows of `metric_observations` and the stored values of
/// committed imports (`metric_import_values`, joined to `metric_imports` and `publish_jobs`). A manual row
/// has no pull and no window (the export names none), so `pull_id` and `window_name` are NULL, `source` is
/// `manual_export` and `import_id` is set. The job and metric filters apply to both halves.
const OBSERVATIONS: &str = "WITH obs AS (
    SELECT job_id, platform, remote_post_id, published_at, metric, state, value, observed_at, window_name, source,
        pull_id, NULL AS import_id, NULL AS imported_at, NULL AS row_no
    FROM metric_observations
    WHERE venture = ?1 AND channel = ?2 AND account = ?3
      AND (?4 IS NULL OR job_id = ?4) AND (?5 IS NULL OR metric = ?5)
    UNION ALL
    SELECT v.job_id, v.platform, v.remote_post_id, j.updated_at, v.metric, 'value', v.value, v.observed_at, NULL,
        'manual_export', NULL, v.import_id, i.created_at, v.row_no
    FROM metric_import_values v
    JOIN metric_imports i ON i.venture = v.venture AND i.channel = v.channel AND i.account = v.account
        AND i.import_id = v.import_id
    JOIN publish_jobs j ON j.job_id = v.job_id
    WHERE v.venture = ?1 AND v.channel = ?2 AND v.account = ?3
      AND (?4 IS NULL OR v.job_id = ?4) AND (?5 IS NULL OR v.metric = ?5)
)";

/// `analytics.list` order: observed_at, job, metric, then an api row before a manual row at the same instant,
/// then the manual import's creation instant, import id and data row.
const LIST_ORDER: &str =
    "SELECT job_id, platform, remote_post_id, published_at, metric, state, value, observed_at,
    window_name, source, pull_id, import_id FROM obs
    ORDER BY observed_at, job_id, metric, import_id IS NOT NULL, imported_at, import_id, row_no";

/// `analytics.latest` choice: per job, metric and window, the row with the greatest observed_at. Two manual
/// rows at that instant (from two imports, or from two data rows of one import) are ordered by the import's
/// creation instant, import id and data row, and the greatest one wins. Api rows are unique per instant and
/// window, and no api row shares a window with a manual row, so an api row never competes with a manual row.
const LATEST_ORDER: &str =
    "SELECT o.job_id, o.platform, o.remote_post_id, o.published_at, o.metric, o.state, o.value,
    o.observed_at, o.window_name, o.source, o.pull_id, o.import_id FROM obs o
    WHERE NOT EXISTS (SELECT 1 FROM obs m
          WHERE m.job_id = o.job_id AND m.metric = o.metric AND m.window_name IS o.window_name
            AND (m.observed_at > o.observed_at
              OR (m.observed_at = o.observed_at AND (m.imported_at > o.imported_at
                  OR (m.imported_at = o.imported_at AND (m.import_id > o.import_id
                      OR (m.import_id = o.import_id AND m.row_no > o.row_no)))))))
    ORDER BY o.job_id, o.metric, o.window_name, o.import_id";

/// A pull row without its outcomes, which are JSON text.
fn read_pull_row(r: &Row<'_>) -> rusqlite::Result<(AnalyticsPull, String)> {
    let pull = AnalyticsPull {
        pull_id: r.get(0)?,
        scope: Scope {
            venture: r.get(1)?,
            channel: r.get(2)?,
            account: r.get(3)?,
        },
        window: r.get(4)?,
        observed_at: r.get(5)?,
        started_at: r.get(6)?,
        finished_at: r.get(7)?,
        state: r.get(8)?,
        stop_code: r.get(9)?,
        posts_total: r.get(10)?,
        posts_observed: r.get(11)?,
        posts_skipped: r.get(12)?,
        posts_not_read: r.get(13)?,
        observations_written: r.get(14)?,
        outcomes: Vec::new(),
    };
    let outcomes_json: String = r.get(15)?;
    Ok((pull, outcomes_json))
}

fn read_observation(r: &Row<'_>) -> rusqlite::Result<AnalyticsObservation> {
    Ok(AnalyticsObservation {
        job_id: r.get(0)?,
        platform: r.get(1)?,
        remote_post_id: r.get(2)?,
        published_at: r.get(3)?,
        metric: r.get(4)?,
        state: r.get(5)?,
        value: r.get(6)?,
        observed_at: r.get(7)?,
        window: r.get(8)?,
        source: r.get(9)?,
        pull_id: r.get(10)?,
        import_id: r.get(11)?,
        variant_id: None,
        render_hash: None,
        time_map: None,
        access: None,
        unavailable_reason: None,
    })
}

impl<H: InsightsHost + ?Sized> AnalyticsStore for AnalyticsSql<'_, H> {
    fn base_url(&self, platform: &str, given: Option<&str>) -> Result<String, Fail> {
        self.host.base_url(platform, given)
    }

    fn http_get(&self, url: &str, token: &str) -> Reply {
        self.host.http_get(url, token)
    }

    fn published_rows(&self, scope: &Scope) -> Result<Vec<PublishedRow>, Fail> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT job_id, platform, remote_account, remote_json, updated_at FROM publish_jobs
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND status = 'complete'
                 ORDER BY created_at, job_id",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![scope.venture, scope.channel, scope.account], |r| {
                Ok(PublishedRow {
                    job_id: r.get(0)?,
                    platform: r.get(1)?,
                    remote_account: r.get(2)?,
                    remote_json: r.get(3)?,
                    updated_at: r.get(4)?,
                })
            })
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn load_pull(&self, pull_id: &str) -> Result<Option<AnalyticsPull>, Fail> {
        let row = self
            .conn()
            .query_row(
                "SELECT pull_id, venture, channel, account, window_name, observed_at, started_at, finished_at, state,
                    stop_code, posts_total, posts_observed, posts_skipped, posts_not_read, observations_written, outcomes_json
                 FROM analytics_pulls WHERE pull_id = ?1",
                params![pull_id],
                read_pull_row,
            )
            .optional()
            .map_err(db_err)?;
        match row {
            None => Ok(None),
            Some((mut pull, outcomes_json)) => {
                pull.outcomes = serde_json::from_str(&outcomes_json).map_err(db_err)?;
                Ok(Some(pull))
            }
        }
    }

    fn insert_pull(&self, pull: &AnalyticsPull) -> Result<(), Fail> {
        let outcomes_json =
            serde_json::to_string(&pull.outcomes).map_err(|e| ("internal", e.to_string()))?;
        self.conn()
            .execute(
                INSERT_PULL,
                params![
                    pull.pull_id,
                    pull.scope.venture,
                    pull.scope.channel,
                    pull.scope.account,
                    pull.window,
                    pull.observed_at,
                    pull.started_at,
                    pull.finished_at,
                    pull.state,
                    pull.stop_code,
                    pull.posts_total,
                    pull.posts_observed,
                    pull.posts_skipped,
                    pull.posts_not_read,
                    pull.observations_written,
                    outcomes_json
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn insert_observation(
        &self,
        scope: &Scope,
        pull: &AnalyticsPull,
        row: &NewObservation,
    ) -> Result<(), Fail> {
        let (state, value) = match &row.reading {
            Reading::Value(v) => ("value", Some(v.as_str())),
            Reading::Unavailable => ("unavailable", None),
        };
        self.conn()
            .execute(
                INSERT_OBSERVATION,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    row.job_id,
                    row.platform,
                    row.remote_post_id,
                    row.published_at,
                    row.metric,
                    state,
                    value,
                    pull.observed_at,
                    pull.window,
                    SOURCE,
                    pull.pull_id
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn observations(
        &self,
        scope: &Scope,
        job_id: Option<&str>,
        metric: Option<&str>,
        latest: bool,
    ) -> Result<Vec<AnalyticsObservation>, Fail> {
        let sql = if latest {
            format!("{OBSERVATIONS} {LATEST_ORDER}")
        } else {
            format!("{OBSERVATIONS} {LIST_ORDER}")
        };
        let mut stmt = self.conn().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, job_id, metric],
                read_observation,
            )
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn load_lineage(&self, scope: &Scope, job_id: &str) -> Result<Option<AnalyticsLineage>, Fail> {
        self.conn()
            .query_row(
                "SELECT job_id, variant_id, render_hash, time_map, created_at FROM publish_job_lineage
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND job_id = ?4",
                params![scope.venture, scope.channel, scope.account, job_id],
                |r| {
                    Ok(AnalyticsLineage {
                        scope: scope.clone(),
                        job_id: r.get(0)?,
                        variant_id: r.get(1)?,
                        render_hash: r.get(2)?,
                        time_map: r.get(3)?,
                        created_at: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(db_err)
    }

    fn job_in_scope(&self, scope: &Scope, job_id: &str) -> Result<bool, Fail> {
        let n: i64 = self
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM publish_jobs
                 WHERE job_id = ?1 AND venture = ?2 AND channel = ?3 AND account = ?4",
                params![job_id, scope.venture, scope.channel, scope.account],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(n > 0)
    }

    fn insert_lineage(&self, lineage: &AnalyticsLineage) -> Result<(), Fail> {
        self.conn()
            .execute(
                "INSERT INTO publish_job_lineage (venture, channel, account, job_id, variant_id, render_hash, time_map, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    lineage.scope.venture,
                    lineage.scope.channel,
                    lineage.scope.account,
                    lineage.job_id,
                    lineage.variant_id,
                    lineage.render_hash,
                    lineage.time_map,
                    lineage.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }
}
