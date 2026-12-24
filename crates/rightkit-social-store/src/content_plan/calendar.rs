//! `CalendarStore` over `briefs`, `calendar_entries` and `calendar_failure_resolutions`.

use rightkit_content_plan::calendar::{
    ApprovalWrite, BriefRow, CalendarStore, FailureResolution, StateWrite,
};
use rightkit_content_plan::protocol::{CalendarEntry, DstNote, MediaItem, Scope};
use rightkit_db::rusqlite::{params, OptionalExtension, Row};
use rightkit_social_publish::util::db_err;

use super::ContentPlanStore;
use crate::Fail;

const ENTRY_COLUMNS: &str = "venture, channel, account, entry_id, brief_id, brief_revision, platform, format, \
    caption, media_json, scheduled_at, timezone, local_time, state, paused_from, revision, approval_state, \
    approved_entry_revision, approved_by, policy_revision, rejection_reason, updated_at, first_comment, \
    settings_json";

/// One row read: the entry with the two JSON columns still as text.
type EntryRow = (CalendarEntry, String, String);

fn read_entry(r: &Row<'_>) -> rightkit_db::rusqlite::Result<EntryRow> {
    let media_json: String = r.get(9)?;
    let settings_json: String = r.get(23)?;
    let entry = CalendarEntry {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        entry_id: r.get(3)?,
        brief_id: r.get(4)?,
        brief_revision: r.get(5)?,
        platform: r.get(6)?,
        format: r.get(7)?,
        caption: r.get(8)?,
        media: Vec::new(),
        scheduled_at: r.get(10)?,
        timezone: r.get(11)?,
        local_time: r.get(12)?,
        state: r.get(13)?,
        effective_state: String::new(),
        paused_from: r.get(14)?,
        revision: r.get(15)?,
        approval_state: r.get(16)?,
        approved_entry_revision: r.get(17)?,
        approved_by: r.get(18)?,
        policy_revision: r.get(19)?,
        rejection_reason: r.get(20)?,
        updated_at: r.get(21)?,
        first_comment: r.get(22)?,
        settings: Vec::new(),
        dst: DstNote::default(),
        conflict: None,
    };
    Ok((entry, media_json, settings_json))
}

fn finish_entry((mut entry, media_json, settings_json): EntryRow) -> Result<CalendarEntry, Fail> {
    entry.media = serde_json::from_str::<Vec<MediaItem>>(&media_json).map_err(db_err)?;
    entry.settings = serde_json::from_str::<Vec<String>>(&settings_json).map_err(db_err)?;
    Ok(entry)
}

fn media_json(media: &[MediaItem]) -> Result<String, Fail> {
    serde_json::to_string(media).map_err(|e| ("internal", e.to_string()))
}

fn settings_json(settings: &[String]) -> Result<String, Fail> {
    serde_json::to_string(settings).map_err(|e| ("internal", e.to_string()))
}

impl CalendarStore for ContentPlanStore<'_> {
    fn brief(
        &self,
        scope: &Scope,
        brief_id: &str,
        revision: Option<i64>,
    ) -> Result<Option<BriefRow>, Fail> {
        self.conn()
            .query_row(
                "SELECT revision, brief_type, title, payload_json, created_at FROM briefs
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND brief_id = ?4 AND (?5 IS NULL OR revision = ?5)
                 ORDER BY revision DESC LIMIT 1",
                params![scope.venture, scope.channel, scope.account, brief_id, revision],
                |r| {
                    Ok(BriefRow {
                        revision: r.get(0)?,
                        brief_type: r.get(1)?,
                        title: r.get(2)?,
                        payload_json: r.get(3)?,
                        created_at: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(db_err)
    }

    fn insert_brief(&self, scope: &Scope, brief_id: &str, brief: &BriefRow) -> Result<(), Fail> {
        self.conn()
            .execute(
                "INSERT INTO briefs (venture, channel, account, brief_id, revision, brief_type, title, payload_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    brief_id,
                    brief.revision,
                    brief.brief_type,
                    brief.title,
                    brief.payload_json,
                    brief.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn load_entry(&self, scope: &Scope, entry_id: &str) -> Result<Option<CalendarEntry>, Fail> {
        let sql = format!(
            "SELECT {ENTRY_COLUMNS} FROM calendar_entries WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND entry_id = ?4"
        );
        let row = self
            .conn()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, entry_id],
                read_entry,
            )
            .optional()
            .map_err(db_err)?;
        row.map(finish_entry).transpose()
    }

    fn insert_entry(&self, e: &CalendarEntry) -> Result<(), Fail> {
        let media = media_json(&e.media)?;
        let settings = settings_json(&e.settings)?;
        self.conn()
            .execute(
                "INSERT INTO calendar_entries (venture, channel, account, entry_id, brief_id, brief_revision, platform,
                    format, caption, media_json, scheduled_at, timezone, local_time, state, paused_from, revision,
                    approval_state, approved_entry_revision, approved_by, policy_revision, rejection_reason, updated_at,
                    first_comment, settings_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, NULL, 1,
                    'none', NULL, NULL, NULL, NULL, ?15, ?16, ?17)",
                params![
                    e.scope.venture,
                    e.scope.channel,
                    e.scope.account,
                    e.entry_id,
                    e.brief_id,
                    e.brief_revision,
                    e.platform,
                    e.format,
                    e.caption,
                    media,
                    e.scheduled_at,
                    e.timezone,
                    e.local_time,
                    e.state,
                    e.updated_at,
                    e.first_comment,
                    settings
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn update_entry(&self, e: &CalendarEntry, expected_revision: i64) -> Result<bool, Fail> {
        let media = media_json(&e.media)?;
        let settings = settings_json(&e.settings)?;
        let n = self
            .conn()
            .execute(
                "UPDATE calendar_entries SET brief_id = ?4, brief_revision = ?5, platform = ?6, format = ?7,
                    caption = ?8, media_json = ?9, scheduled_at = ?10, timezone = ?11, local_time = ?12,
                    state = ?13, paused_from = ?14, revision = ?15, approval_state = ?16, updated_at = ?17,
                    first_comment = ?20, settings_json = ?21
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND entry_id = ?18 AND revision = ?19",
                params![
                    e.scope.venture,
                    e.scope.channel,
                    e.scope.account,
                    e.brief_id,
                    e.brief_revision,
                    e.platform,
                    e.format,
                    e.caption,
                    media,
                    e.scheduled_at,
                    e.timezone,
                    e.local_time,
                    e.state,
                    e.paused_from,
                    e.revision,
                    e.approval_state,
                    e.updated_at,
                    e.entry_id,
                    expected_revision,
                    e.first_comment,
                    settings
                ],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn write_approval(&self, w: &ApprovalWrite<'_>) -> Result<(), Fail> {
        self.conn()
            .execute(
                "UPDATE calendar_entries SET approval_state = ?4, approved_entry_revision = ?5, approved_by = ?6,
                    policy_revision = ?7, rejection_reason = ?8, updated_at = ?9
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND entry_id = ?10 AND revision = ?11",
                params![
                    w.scope.venture,
                    w.scope.channel,
                    w.scope.account,
                    w.approval_state,
                    w.approved_entry_revision,
                    w.approved_by,
                    w.policy_revision,
                    w.rejection_reason,
                    w.updated_at,
                    w.entry_id,
                    w.expected_revision
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn write_state(&self, w: &StateWrite<'_>) -> Result<bool, Fail> {
        let n = self
            .conn()
            .execute(
                "UPDATE calendar_entries SET state = ?4, paused_from = ?5, revision = ?6, updated_at = ?7
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND entry_id = ?8 AND revision = ?9",
                params![
                    w.scope.venture,
                    w.scope.channel,
                    w.scope.account,
                    w.state,
                    w.paused_from,
                    w.new_revision,
                    w.updated_at,
                    w.entry_id,
                    w.expected_revision
                ],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn list_entries(
        &self,
        scope: &Scope,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<Vec<CalendarEntry>, Fail> {
        let sql = format!(
            "SELECT {ENTRY_COLUMNS} FROM calendar_entries
             WHERE venture = ?1 AND channel = ?2 AND account = ?3
               AND (?4 IS NULL OR scheduled_at >= ?4) AND (?5 IS NULL OR scheduled_at < ?5)
             ORDER BY scheduled_at, entry_id"
        );
        let mut stmt = self.conn().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, from, to],
                read_entry,
            )
            .map_err(db_err)?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(finish_entry(row.map_err(db_err)?)?);
        }
        Ok(entries)
    }

    fn spacing_candidates(
        &self,
        entry: &CalendarEntry,
        lower: &str,
        upper: &str,
    ) -> Result<Vec<(String, String)>, Fail> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT entry_id, scheduled_at FROM calendar_entries
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND platform = ?4 AND entry_id <> ?5
                   AND state IN ('draft', 'media_pending', 'ready', 'scheduled')
                   AND scheduled_at > ?6 AND scheduled_at < ?7
                 ORDER BY scheduled_at, entry_id",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![
                    entry.scope.venture,
                    entry.scope.channel,
                    entry.scope.account,
                    entry.platform,
                    entry.entry_id,
                    lower,
                    upper
                ],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn put_resolution(&self, r: &FailureResolution<'_>) -> Result<(), Fail> {
        self.conn()
            .execute(
                "INSERT OR REPLACE INTO calendar_failure_resolutions
                    (venture, channel, account, entry_id, entry_revision, entry_updated_at, resolved_by, note, resolved_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    r.scope.venture,
                    r.scope.channel,
                    r.scope.account,
                    r.entry_id,
                    r.entry_revision,
                    r.entry_updated_at,
                    r.resolved_by,
                    r.note,
                    r.resolved_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }
}
