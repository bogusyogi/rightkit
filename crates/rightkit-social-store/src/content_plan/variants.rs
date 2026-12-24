//! `VariantStore` over `typed_briefs` and `brief_variants`.

use rightkit_content_plan::protocol::{BriefDetail, BriefVariant, Scope, TypedBrief};
use rightkit_content_plan::variants::VariantStore;
use rightkit_db::rusqlite::{params, OptionalExtension, Row};
use rightkit_platform_rules::Catalog;
use rightkit_social_publish::util::db_err;

use super::ContentPlanStore;
use crate::Fail;

const BRIEF_COLUMNS: &str = "venture, channel, account, brief_id, brief_type, hook, body, detail, \
    revision, created_at, updated_at";

const VARIANT_COLUMNS: &str =
    "venture, channel, account, variant_id, brief_id, brief_revision, platform, \
    rule_revision, link_placement, caption, link, first_comment, bio_link, created_at";

const INSERT_BRIEF: &str = "
INSERT INTO typed_briefs (venture, channel, account, brief_id, brief_type, hook, body, detail,
    revision, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?9)";

const UPDATE_BRIEF: &str = "
UPDATE typed_briefs SET brief_type = ?5, hook = ?6, body = ?7, detail = ?8, revision = ?9, updated_at = ?10
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND brief_id = ?4 AND revision = ?11";

const INSERT_VARIANT: &str = "
INSERT INTO brief_variants (venture, channel, account, variant_id, brief_id, brief_revision, platform,
    rule_revision, link_placement, caption, link, first_comment, bio_link, created_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)";

fn invariant(msg: &str) -> Fail {
    ("db_error", format!("store invariant broken: {msg}"))
}

/// A brief row before its detail is parsed.
struct RawBrief {
    scope: Scope,
    brief_id: String,
    brief_type: String,
    hook: String,
    body: String,
    detail: String,
    revision: i64,
    created_at: String,
    updated_at: String,
}

fn read_raw_brief(r: &Row<'_>) -> rightkit_db::rusqlite::Result<RawBrief> {
    Ok(RawBrief {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        brief_id: r.get(3)?,
        brief_type: r.get(4)?,
        hook: r.get(5)?,
        body: r.get(6)?,
        detail: r.get(7)?,
        revision: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

fn into_brief(raw: RawBrief) -> Result<TypedBrief, Fail> {
    let detail: BriefDetail = serde_json::from_str(&raw.detail).map_err(|e| {
        invariant(&format!(
            "stored detail of brief {} is unreadable: {e}",
            raw.brief_id
        ))
    })?;
    Ok(TypedBrief {
        scope: raw.scope,
        brief_id: raw.brief_id,
        brief_type: raw.brief_type,
        hook: raw.hook,
        body: raw.body,
        explainer: detail.explainer,
        demo_steps: detail.demo_steps,
        revision: raw.revision,
        created_at: raw.created_at,
        updated_at: raw.updated_at,
    })
}

fn detail_json(brief: &TypedBrief) -> Result<String, Fail> {
    serde_json::to_string(&BriefDetail {
        explainer: brief.explainer.clone(),
        demo_steps: brief.demo_steps.clone(),
    })
    .map_err(|e| ("internal", e.to_string()))
}

fn read_variant(r: &Row<'_>) -> rightkit_db::rusqlite::Result<BriefVariant> {
    Ok(BriefVariant {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        variant_id: r.get(3)?,
        brief_id: r.get(4)?,
        brief_revision: r.get(5)?,
        platform: r.get(6)?,
        rule_revision: r.get(7)?,
        link_placement: r.get(8)?,
        caption: r.get(9)?,
        link: r.get(10)?,
        first_comment: r.get(11)?,
        bio_link: r.get(12)?,
        created_at: r.get(13)?,
    })
}

impl VariantStore for ContentPlanStore<'_> {
    fn catalog(&self) -> &Catalog {
        self.catalog
    }

    fn load_brief(&self, scope: &Scope, brief_id: &str) -> Result<Option<TypedBrief>, Fail> {
        let sql = format!(
            "SELECT {BRIEF_COLUMNS} FROM typed_briefs
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND brief_id = ?4"
        );
        let raw = self
            .conn()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, brief_id],
                read_raw_brief,
            )
            .optional()
            .map_err(db_err)?;
        raw.map(into_brief).transpose()
    }

    fn insert_brief(&self, brief: &TypedBrief) -> Result<(), Fail> {
        let detail = detail_json(brief)?;
        self.conn()
            .execute(
                INSERT_BRIEF,
                params![
                    brief.scope.venture,
                    brief.scope.channel,
                    brief.scope.account,
                    brief.brief_id,
                    brief.brief_type,
                    brief.hook,
                    brief.body,
                    detail,
                    brief.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn update_brief(&self, brief: &TypedBrief, expected_revision: i64) -> Result<bool, Fail> {
        let detail = detail_json(brief)?;
        let n = self
            .conn()
            .execute(
                UPDATE_BRIEF,
                params![
                    brief.scope.venture,
                    brief.scope.channel,
                    brief.scope.account,
                    brief.brief_id,
                    brief.brief_type,
                    brief.hook,
                    brief.body,
                    detail,
                    brief.revision,
                    brief.updated_at,
                    expected_revision
                ],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn list_briefs(&self, scope: &Scope) -> Result<Vec<TypedBrief>, Fail> {
        let sql = format!(
            "SELECT {BRIEF_COLUMNS} FROM typed_briefs
             WHERE venture = ?1 AND channel = ?2 AND account = ?3
             ORDER BY brief_id ASC"
        );
        let mut stmt = self.conn().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account],
                read_raw_brief,
            )
            .map_err(db_err)?;
        let mut briefs = Vec::new();
        for row in rows {
            briefs.push(into_brief(row.map_err(db_err)?)?);
        }
        Ok(briefs)
    }

    fn load_variant(&self, scope: &Scope, variant_id: &str) -> Result<Option<BriefVariant>, Fail> {
        let sql = format!(
            "SELECT {VARIANT_COLUMNS} FROM brief_variants
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND variant_id = ?4"
        );
        self.conn()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, variant_id],
                read_variant,
            )
            .optional()
            .map_err(db_err)
    }

    fn insert_variant(&self, v: &BriefVariant) -> Result<(), Fail> {
        self.conn()
            .execute(
                INSERT_VARIANT,
                params![
                    v.scope.venture,
                    v.scope.channel,
                    v.scope.account,
                    v.variant_id,
                    v.brief_id,
                    v.brief_revision,
                    v.platform,
                    v.rule_revision,
                    v.link_placement,
                    v.caption,
                    v.link,
                    v.first_comment,
                    v.bio_link,
                    v.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn list_variants(&self, scope: &Scope, brief_id: &str) -> Result<Vec<BriefVariant>, Fail> {
        let sql = format!(
            "SELECT {VARIANT_COLUMNS} FROM brief_variants
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND brief_id = ?4
             ORDER BY platform ASC, variant_id ASC"
        );
        let mut stmt = self.conn().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, brief_id],
                read_variant,
            )
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }
}
