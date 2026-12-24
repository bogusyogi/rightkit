//! `ContentStore` of `rightkit-content-records` over `content_records`, `content_variants`,
//! `content_occurrences` and `content_primary_metrics` (schema v8 and v30), and the publish job and metric
//! observations its experiment reads.

use rightkit_content_records::protocol::{ContentOccurrence, ContentRecord, ContentVariant};
use rightkit_content_records::{ContentStore, Observation};
use rightkit_db::rusqlite::{self, params, OptionalExtension, Row};
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{db_err, internal, WriteTxn};

use crate::tables::{StoreSql, Tables};
use crate::Fail;

const RECORD_COLUMNS: &str = "content_id, title, media, base_caption, evergreen, cooldown_days, \
    expires_at, state, withdrawal_reason, revision, created_at, updated_at";

const VARIANT_COLUMNS: &str = "variant_id, content_id, kind, text, created_at";

const OCCURRENCE_COLUMNS: &str = "occurrence_id, content_id, platform, calendar_entry_id, \
    caption_variant_id, cta_variant_id, scheduled_at, state, published_at, created_at, updated_at";

/// A new record is always `active` at revision 1, with one instant for `created_at` and `updated_at`.
const INSERT_RECORD: &str = "
INSERT INTO content_records (venture, channel, account, content_id, title, media, base_caption,
    evergreen, cooldown_days, expires_at, state, withdrawal_reason, revision, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'active', NULL, 1, ?11, ?11)";

const UPDATE_RECORD: &str = "
UPDATE content_records SET title = ?5, media = ?6, base_caption = ?7, evergreen = ?8,
    cooldown_days = ?9, expires_at = ?10, revision = ?11, updated_at = ?12
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND content_id = ?4 AND revision = ?13 AND state = 'active'";

const WITHDRAW_RECORD: &str = "
UPDATE content_records SET state = 'withdrawn', withdrawal_reason = ?5, revision = ?6, updated_at = ?7
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND content_id = ?4 AND revision = ?8 AND state = 'active'";

const BUMP_RECORD: &str = "
UPDATE content_records SET revision = ?5, updated_at = ?6
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND content_id = ?4 AND revision = ?7 AND state = 'active'";

const CANCEL_PLANNED_FOR_RECORD: &str = "
UPDATE content_occurrences SET state = 'cancelled', updated_at = ?5
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND content_id = ?4 AND state = 'planned'";

const INSERT_VARIANT: &str = "
INSERT INTO content_variants (venture, channel, account, variant_id, content_id, kind, text, created_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";

const INSERT_OCCURRENCE: &str = "
INSERT INTO content_occurrences (venture, channel, account, occurrence_id, content_id, platform,
    calendar_entry_id, caption_variant_id, cta_variant_id, scheduled_at, state, published_at, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'planned', NULL, ?11, ?11)";

const CANCEL_OCCURRENCE: &str = "
UPDATE content_occurrences SET state = 'cancelled', updated_at = ?5
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND occurrence_id = ?4 AND state = 'planned'";

const PUBLISH_OCCURRENCE: &str = "
UPDATE content_occurrences SET state = 'published', published_at = ?5, updated_at = ?6
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND occurrence_id = ?4 AND state = 'planned'";

/// A stored record with its media still as JSON text, parsed by [`finish_record`].
struct Stored {
    record: ContentRecord,
    media_json: String,
}

fn read_stored(scope: &Scope, r: &Row<'_>) -> rusqlite::Result<Stored> {
    let media_json: String = r.get(2)?;
    Ok(Stored {
        record: ContentRecord {
            scope: scope.clone(),
            content_id: r.get(0)?,
            title: r.get(1)?,
            media: Vec::new(),
            base_caption: r.get(3)?,
            evergreen: r.get::<_, i64>(4)? != 0,
            cooldown_days: r.get(5)?,
            expires_at: r.get(6)?,
            state: r.get(7)?,
            withdrawal_reason: r.get(8)?,
            revision: r.get(9)?,
            created_at: r.get(10)?,
            updated_at: r.get(11)?,
        },
        media_json,
    })
}

/// Parses the stored media. The state stays as stored: the rules derive `expired`.
fn finish_record(mut stored: Stored) -> Result<ContentRecord, Fail> {
    stored.record.media = serde_json::from_str(&stored.media_json).map_err(|e| {
        internal(format!(
            "stored media for {} is not valid: {e}",
            stored.record.content_id
        ))
    })?;
    Ok(stored.record)
}

fn read_variant(scope: &Scope, r: &Row<'_>) -> rusqlite::Result<ContentVariant> {
    Ok(ContentVariant {
        scope: scope.clone(),
        variant_id: r.get(0)?,
        content_id: r.get(1)?,
        kind: r.get(2)?,
        text: r.get(3)?,
        created_at: r.get(4)?,
    })
}

fn read_occurrence(scope: &Scope, r: &Row<'_>) -> rusqlite::Result<ContentOccurrence> {
    Ok(ContentOccurrence {
        scope: scope.clone(),
        occurrence_id: r.get(0)?,
        content_id: r.get(1)?,
        platform: r.get(2)?,
        calendar_entry_id: r.get(3)?,
        caption_variant_id: r.get(4)?,
        cta_variant_id: r.get(5)?,
        scheduled_at: r.get(6)?,
        state: r.get(7)?,
        published_at: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

impl<H: StoreSql + ?Sized> Tables<'_, H> {
    fn stored_record(&self, scope: &Scope, content_id: &str) -> Result<Option<Stored>, Fail> {
        let sql = format!(
            "SELECT {RECORD_COLUMNS} FROM content_records
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND content_id = ?4"
        );
        self.0
            .sql()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, content_id],
                |r| read_stored(scope, r),
            )
            .optional()
            .map_err(db_err)
    }

    /// The occurrences a statement with the parameters (venture, channel, account, `key`) selects.
    fn occurrences_by(
        &self,
        sql: &str,
        scope: &Scope,
        key: &str,
    ) -> Result<Vec<ContentOccurrence>, Fail> {
        let mut stmt = self.0.sql().prepare(sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, key],
                |r| read_occurrence(scope, r),
            )
            .map_err(db_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_err)
    }
}

impl<H: WriteTxn + StoreSql + ?Sized> ContentStore for Tables<'_, H> {
    fn record(&self, scope: &Scope, content_id: &str) -> Result<Option<ContentRecord>, Fail> {
        self.stored_record(scope, content_id)?
            .map(finish_record)
            .transpose()
    }

    fn record_exists(&self, scope: &Scope, content_id: &str) -> Result<bool, Fail> {
        Ok(self.stored_record(scope, content_id)?.is_some())
    }

    fn records_of(&self, scope: &Scope) -> Result<Vec<ContentRecord>, Fail> {
        let sql = format!(
            "SELECT {RECORD_COLUMNS} FROM content_records
         WHERE venture = ?1 AND channel = ?2 AND account = ?3
         ORDER BY content_id ASC"
        );
        let mut stmt = self.0.sql().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(params![scope.venture, scope.channel, scope.account], |r| {
                read_stored(scope, r)
            })
            .map_err(db_err)?;
        let mut records = Vec::new();
        for row in rows {
            records.push(finish_record(row.map_err(db_err)?)?);
        }
        Ok(records)
    }

    fn insert_record(&self, record: &ContentRecord) -> Result<(), Fail> {
        let media_json = serde_json::to_string(&record.media).map_err(internal)?;
        let scope = &record.scope;
        self.0
            .sql()
            .execute(
                INSERT_RECORD,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    record.content_id,
                    record.title,
                    media_json,
                    record.base_caption,
                    record.evergreen as i64,
                    record.cooldown_days,
                    record.expires_at,
                    record.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn put_record(&self, record: &ContentRecord, expected_revision: i64) -> Result<bool, Fail> {
        let media_json = serde_json::to_string(&record.media).map_err(internal)?;
        let scope = &record.scope;
        let n = self
            .0
            .sql()
            .execute(
                UPDATE_RECORD,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    record.content_id,
                    record.title,
                    media_json,
                    record.base_caption,
                    record.evergreen as i64,
                    record.cooldown_days,
                    record.expires_at,
                    record.revision,
                    record.updated_at,
                    expected_revision
                ],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn withdraw_record(
        &self,
        record: &ContentRecord,
        expected_revision: i64,
    ) -> Result<bool, Fail> {
        let scope = &record.scope;
        let n = self
            .0
            .sql()
            .execute(
                WITHDRAW_RECORD,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    record.content_id,
                    record.withdrawal_reason,
                    record.revision,
                    record.updated_at,
                    expected_revision
                ],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn bump_record(&self, record: &ContentRecord, expected_revision: i64) -> Result<bool, Fail> {
        let scope = &record.scope;
        let n = self
            .0
            .sql()
            .execute(
                BUMP_RECORD,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    record.content_id,
                    record.revision,
                    record.updated_at,
                    expected_revision
                ],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn cancel_planned_for_record(
        &self,
        scope: &Scope,
        content_id: &str,
        stamp: &str,
    ) -> Result<(), Fail> {
        self.0
            .sql()
            .execute(
                CANCEL_PLANNED_FOR_RECORD,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    content_id,
                    stamp
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn variant(&self, scope: &Scope, variant_id: &str) -> Result<Option<ContentVariant>, Fail> {
        let sql = format!(
            "SELECT {VARIANT_COLUMNS} FROM content_variants
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND variant_id = ?4"
        );
        self.0
            .sql()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, variant_id],
                |r| read_variant(scope, r),
            )
            .optional()
            .map_err(db_err)
    }

    fn variants_of(&self, scope: &Scope, content_id: &str) -> Result<Vec<ContentVariant>, Fail> {
        let sql = format!(
            "SELECT {VARIANT_COLUMNS} FROM content_variants
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND content_id = ?4
         ORDER BY kind ASC, created_at ASC, variant_id ASC"
        );
        let mut stmt = self.0.sql().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, content_id],
                |r| read_variant(scope, r),
            )
            .map_err(db_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_err)
    }

    fn insert_variant(&self, variant: &ContentVariant) -> Result<(), Fail> {
        let scope = &variant.scope;
        self.0
            .sql()
            .execute(
                INSERT_VARIANT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    variant.variant_id,
                    variant.content_id,
                    variant.kind,
                    variant.text,
                    variant.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn occurrence(
        &self,
        scope: &Scope,
        occurrence_id: &str,
    ) -> Result<Option<ContentOccurrence>, Fail> {
        let sql = format!(
            "SELECT {OCCURRENCE_COLUMNS} FROM content_occurrences
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND occurrence_id = ?4"
        );
        self.0
            .sql()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, occurrence_id],
                |r| read_occurrence(scope, r),
            )
            .optional()
            .map_err(db_err)
    }

    fn occurrences_of(
        &self,
        scope: &Scope,
        content_id: &str,
    ) -> Result<Vec<ContentOccurrence>, Fail> {
        let sql = format!(
            "SELECT {OCCURRENCE_COLUMNS} FROM content_occurrences
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND content_id = ?4
         ORDER BY scheduled_at ASC, occurrence_id ASC"
        );
        self.occurrences_by(&sql, scope, content_id)
    }

    /// Every state: the publish question has to see cancelled occurrences.
    fn occurrences_for_entry(
        &self,
        scope: &Scope,
        calendar_entry_id: &str,
    ) -> Result<Vec<ContentOccurrence>, Fail> {
        let sql = format!(
            "SELECT {OCCURRENCE_COLUMNS} FROM content_occurrences
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND calendar_entry_id = ?4
         ORDER BY scheduled_at ASC, occurrence_id ASC"
        );
        self.occurrences_by(&sql, scope, calendar_entry_id)
    }

    fn insert_occurrence(&self, occurrence: &ContentOccurrence) -> Result<(), Fail> {
        let scope = &occurrence.scope;
        self.0
            .sql()
            .execute(
                INSERT_OCCURRENCE,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    occurrence.occurrence_id,
                    occurrence.content_id,
                    occurrence.platform,
                    occurrence.calendar_entry_id,
                    occurrence.caption_variant_id,
                    occurrence.cta_variant_id,
                    occurrence.scheduled_at,
                    occurrence.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn cancel_occurrence(
        &self,
        scope: &Scope,
        occurrence_id: &str,
        stamp: &str,
    ) -> Result<bool, Fail> {
        let n = self
            .0
            .sql()
            .execute(
                CANCEL_OCCURRENCE,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    occurrence_id,
                    stamp
                ],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn mark_occurrence_published(
        &self,
        scope: &Scope,
        occurrence_id: &str,
        published_at: &str,
        stamp: &str,
    ) -> Result<bool, Fail> {
        let n = self
            .0
            .sql()
            .execute(
                PUBLISH_OCCURRENCE,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    occurrence_id,
                    published_at,
                    stamp
                ],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn declared_metric(
        &self,
        scope: &Scope,
        content_id: &str,
    ) -> Result<Option<(String, String)>, Fail> {
        self.0
            .sql()
            .query_row(
                "SELECT metric, declared_at FROM content_primary_metrics
         WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND content_id = ?4",
                params![scope.venture, scope.channel, scope.account, content_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)
    }

    fn insert_declared_metric(
        &self,
        scope: &Scope,
        content_id: &str,
        metric: &str,
        stamp: &str,
    ) -> Result<(), Fail> {
        self.0
            .sql()
            .execute(
                "INSERT INTO content_primary_metrics (venture, channel, account, content_id, metric, window_name, declared_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'lifetime', ?6)",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    content_id,
                    metric,
                    stamp
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn latest_complete_job(
        &self,
        scope: &Scope,
        calendar_entry_id: &str,
    ) -> Result<Option<(String, String)>, Fail> {
        self.0
            .sql()
            .query_row(
                "SELECT job_id, updated_at FROM publish_jobs
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND entry_id = ?4 AND status = 'complete'
             ORDER BY updated_at DESC, job_id DESC LIMIT 1",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    calendar_entry_id
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)
    }

    fn lifetime_observations(
        &self,
        scope: &Scope,
        job_id: &str,
        metric: &str,
    ) -> Result<Vec<Observation>, Fail> {
        let mut stmt = self
            .0
            .sql()
            .prepare(
                "SELECT state, value, observed_at FROM metric_observations
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND job_id = ?4 AND metric = ?5
               AND window_name = 'lifetime'",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, job_id, metric],
                |r| {
                    Ok(Observation {
                        state: r.get(0)?,
                        value: r.get(1)?,
                        observed_at: r.get(2)?,
                    })
                },
            )
            .map_err(db_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_err)
    }
}
