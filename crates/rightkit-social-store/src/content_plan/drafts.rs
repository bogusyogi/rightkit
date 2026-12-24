//! `DraftStore` over `manual_drafts`.

use rightkit_content_plan::draft_store::{DraftFields, DraftStore};
use rightkit_content_plan::protocol::{ManualDraft, Scope};
use rightkit_db::rusqlite::{params, OptionalExtension, Row};
use rightkit_social_publish::util::db_err;

use super::ContentPlanStore;
use crate::Fail;

/// Column list shared by every draft read.
const DRAFT_COLUMNS: &str = "venture, channel, account, draft_id, platform, kind, target, title, body, \
    disclosure_required, state, revision, posted_url, posted_at, skip_reason, source_note, created_at, updated_at";

const INSERT_DRAFT: &str = "
INSERT INTO manual_drafts (venture, channel, account, draft_id, platform, kind, target, title, body,
    disclosure_required, state, revision, posted_url, posted_at, skip_reason, source_note, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'drafted', 1, NULL, NULL, NULL, ?11, ?12, ?12)";

/// An edit always leaves the draft `drafted`, whether it was drafted or approved before.
const UPDATE_DRAFT: &str = "
UPDATE manual_drafts SET platform = ?5, kind = ?6, target = ?7, title = ?8, body = ?9,
    disclosure_required = ?10, state = 'drafted', revision = ?11, source_note = ?12, updated_at = ?13
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND draft_id = ?4 AND revision = ?14";

const APPROVE_DRAFT: &str = "
UPDATE manual_drafts SET state = 'approved', revision = ?5, updated_at = ?6
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND draft_id = ?4 AND revision = ?7 AND state = 'drafted'";

const MARK_POSTED: &str = "
UPDATE manual_drafts SET state = 'posted_by_operator', posted_url = ?5, posted_at = ?6, revision = ?7, updated_at = ?8
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND draft_id = ?4 AND revision = ?9 AND state = 'approved'";

const SKIP_DRAFT: &str = "
UPDATE manual_drafts SET state = 'skipped', skip_reason = ?5, revision = ?6, updated_at = ?7
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND draft_id = ?4 AND revision = ?8
    AND state IN ('drafted', 'approved')";

const STALE_DRAFT: &str = "
UPDATE manual_drafts SET state = 'stale', revision = ?5, updated_at = ?6
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND draft_id = ?4 AND revision = ?7
    AND state IN ('drafted', 'approved')";

fn read_draft(r: &Row<'_>) -> rightkit_db::rusqlite::Result<ManualDraft> {
    let body: String = r.get(8)?;
    let body_chars = body.chars().count() as u64;
    Ok(ManualDraft {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        draft_id: r.get(3)?,
        platform: r.get(4)?,
        kind: r.get(5)?,
        target: r.get(6)?,
        title: r.get(7)?,
        body,
        body_chars,
        disclosure_required: r.get::<_, i64>(9)? != 0,
        state: r.get(10)?,
        revision: r.get(11)?,
        posted_url: r.get(12)?,
        posted_at: r.get(13)?,
        skip_reason: r.get(14)?,
        source_note: r.get(15)?,
        created_at: r.get(16)?,
        updated_at: r.get(17)?,
    })
}

impl DraftStore for ContentPlanStore<'_> {
    fn load_draft(&self, scope: &Scope, draft_id: &str) -> Result<Option<ManualDraft>, Fail> {
        let sql = format!(
            "SELECT {DRAFT_COLUMNS} FROM manual_drafts WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND draft_id = ?4"
        );
        self.conn()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, draft_id],
                read_draft,
            )
            .optional()
            .map_err(db_err)
    }

    fn list_drafts(
        &self,
        scope: &Scope,
        state: Option<&str>,
        platform: Option<&str>,
    ) -> Result<Vec<ManualDraft>, Fail> {
        let sql = format!(
            "SELECT {DRAFT_COLUMNS} FROM manual_drafts
             WHERE venture = ?1 AND channel = ?2 AND account = ?3
               AND (?4 IS NULL OR state = ?4) AND (?5 IS NULL OR platform = ?5)
             ORDER BY updated_at DESC, draft_id ASC"
        );
        let mut stmt = self.conn().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, state, platform],
                read_draft,
            )
            .map_err(db_err)?;
        let mut drafts = Vec::new();
        for row in rows {
            drafts.push(row.map_err(db_err)?);
        }
        Ok(drafts)
    }

    fn insert_draft(
        &self,
        scope: &Scope,
        draft_id: &str,
        fields: &DraftFields<'_>,
        stamp: &str,
    ) -> Result<(), Fail> {
        self.conn()
            .execute(
                INSERT_DRAFT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    draft_id,
                    fields.platform,
                    fields.kind,
                    fields.target,
                    fields.title,
                    fields.body,
                    fields.disclosure_required as i64,
                    fields.source_note.unwrap_or(""),
                    stamp
                ],
            )
            .map(|_| ())
            .map_err(db_err)
    }

    fn update_draft(
        &self,
        scope: &Scope,
        draft_id: &str,
        fields: &DraftFields<'_>,
        revision: i64,
        stamp: &str,
        expected: i64,
    ) -> Result<u64, Fail> {
        self.conn()
            .execute(
                UPDATE_DRAFT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    draft_id,
                    fields.platform,
                    fields.kind,
                    fields.target,
                    fields.title,
                    fields.body,
                    fields.disclosure_required as i64,
                    revision,
                    fields.source_note.unwrap_or(""),
                    stamp,
                    expected
                ],
            )
            .map(|n| n as u64)
            .map_err(db_err)
    }

    fn approve_draft(
        &self,
        scope: &Scope,
        draft_id: &str,
        revision: i64,
        stamp: &str,
        expected: i64,
    ) -> Result<u64, Fail> {
        self.conn()
            .execute(
                APPROVE_DRAFT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    draft_id,
                    revision,
                    stamp,
                    expected
                ],
            )
            .map(|n| n as u64)
            .map_err(db_err)
    }

    fn mark_posted(
        &self,
        scope: &Scope,
        draft_id: &str,
        posted_url: &str,
        posted_at: &str,
        revision: i64,
        stamp: &str,
        expected: i64,
    ) -> Result<u64, Fail> {
        self.conn()
            .execute(
                MARK_POSTED,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    draft_id,
                    posted_url,
                    posted_at,
                    revision,
                    stamp,
                    expected
                ],
            )
            .map(|n| n as u64)
            .map_err(db_err)
    }

    fn skip_draft(
        &self,
        scope: &Scope,
        draft_id: &str,
        reason: &str,
        revision: i64,
        stamp: &str,
        expected: i64,
    ) -> Result<u64, Fail> {
        self.conn()
            .execute(
                SKIP_DRAFT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    draft_id,
                    reason,
                    revision,
                    stamp,
                    expected
                ],
            )
            .map(|n| n as u64)
            .map_err(db_err)
    }

    fn stale_draft(
        &self,
        scope: &Scope,
        draft_id: &str,
        revision: i64,
        stamp: &str,
        expected: i64,
    ) -> Result<u64, Fail> {
        self.conn()
            .execute(
                STALE_DRAFT,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    draft_id,
                    revision,
                    stamp,
                    expected
                ],
            )
            .map(|n| n as u64)
            .map_err(db_err)
    }
}
