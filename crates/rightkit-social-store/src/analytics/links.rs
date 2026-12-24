//! Tracked links: `LinksStore` over `campaigns`, `tracked_links` and `link_visits` (schema v7). The visit reads
//! and writes are in [`super::visits`].

use rightkit_db::rusqlite::{self, params, OptionalExtension, Row};
use rightkit_social_analytics::links::LinksStore;
use rightkit_social_analytics::protocol::{
    AttributionRow, Campaign, LinkVisit, Scope, TrackedLink,
};
use rightkit_social_publish::util::db_err;

use super::{visits, AnalyticsSql, LinksHost};
use crate::Fail;

const CAMPAIGN_COLUMNS: &str =
    "venture, channel, account, campaign_id, name, utm_campaign, revision, created_at, updated_at";

const LINK_COLUMNS: &str = "venture, channel, account, link_id, campaign_id, variant_id, platform, \
    destination, calendar_entry_id, utm_source, utm_medium, utm_campaign, utm_content, final_url, created_at";

const INSERT_CAMPAIGN: &str = "
INSERT INTO campaigns (venture, channel, account, campaign_id, name, utm_campaign, revision, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7, ?7)";

const UPDATE_CAMPAIGN: &str = "
UPDATE campaigns SET name = ?5, utm_campaign = ?6, revision = ?7, updated_at = ?8
WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND campaign_id = ?4 AND revision = ?9";

const INSERT_LINK: &str = "
INSERT INTO tracked_links (venture, channel, account, link_id, campaign_id, variant_id, platform, destination,
    calendar_entry_id, utm_source, utm_medium, utm_campaign, utm_content, final_url, created_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)";

fn read_campaign(r: &Row<'_>) -> rusqlite::Result<Campaign> {
    Ok(Campaign {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        campaign_id: r.get(3)?,
        name: r.get(4)?,
        utm_campaign: r.get(5)?,
        revision: r.get(6)?,
        created_at: r.get(7)?,
        updated_at: r.get(8)?,
    })
}

fn read_link(r: &Row<'_>) -> rusqlite::Result<TrackedLink> {
    Ok(TrackedLink {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        link_id: r.get(3)?,
        campaign_id: r.get(4)?,
        variant_id: r.get(5)?,
        platform: r.get(6)?,
        destination: r.get(7)?,
        calendar_entry_id: r.get(8)?,
        utm_source: r.get(9)?,
        utm_medium: r.get(10)?,
        utm_campaign: r.get(11)?,
        utm_content: r.get(12)?,
        final_url: r.get(13)?,
        created_at: r.get(14)?,
    })
}

impl<H: LinksHost + ?Sized> LinksStore for AnalyticsSql<'_, H> {
    fn draft_only_platforms(&self) -> &[&str] {
        self.host.draft_only_platforms()
    }

    fn entry_known(&self, scope: &Scope, entry_id: &str) -> Result<bool, Fail> {
        let known: i64 = self
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM calendar_entries
                 WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND entry_id = ?4",
                params![scope.venture, scope.channel, scope.account, entry_id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        Ok(known > 0)
    }

    fn load_campaign(&self, scope: &Scope, campaign_id: &str) -> Result<Option<Campaign>, Fail> {
        let sql = format!(
            "SELECT {CAMPAIGN_COLUMNS} FROM campaigns
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND campaign_id = ?4"
        );
        self.conn()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, campaign_id],
                read_campaign,
            )
            .optional()
            .map_err(db_err)
    }

    fn insert_campaign(&self, c: &Campaign) -> Result<(), Fail> {
        self.conn()
            .execute(
                INSERT_CAMPAIGN,
                params![
                    c.scope.venture,
                    c.scope.channel,
                    c.scope.account,
                    c.campaign_id,
                    c.name,
                    c.utm_campaign,
                    c.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn update_campaign(&self, c: &Campaign, expected_revision: i64) -> Result<bool, Fail> {
        let n = self
            .conn()
            .execute(
                UPDATE_CAMPAIGN,
                params![
                    c.scope.venture,
                    c.scope.channel,
                    c.scope.account,
                    c.campaign_id,
                    c.name,
                    c.utm_campaign,
                    c.revision,
                    c.updated_at,
                    expected_revision
                ],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn list_campaigns(&self, scope: &Scope) -> Result<Vec<Campaign>, Fail> {
        let sql = format!(
            "SELECT {CAMPAIGN_COLUMNS} FROM campaigns
             WHERE venture = ?1 AND channel = ?2 AND account = ?3
             ORDER BY campaign_id ASC"
        );
        let mut stmt = self.conn().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account],
                read_campaign,
            )
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn load_link(&self, scope: &Scope, link_id: &str) -> Result<Option<TrackedLink>, Fail> {
        let sql = format!(
            "SELECT {LINK_COLUMNS} FROM tracked_links
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND link_id = ?4"
        );
        self.conn()
            .query_row(
                &sql,
                params![scope.venture, scope.channel, scope.account, link_id],
                read_link,
            )
            .optional()
            .map_err(db_err)
    }

    fn insert_link(&self, l: &TrackedLink) -> Result<(), Fail> {
        self.conn()
            .execute(
                INSERT_LINK,
                params![
                    l.scope.venture,
                    l.scope.channel,
                    l.scope.account,
                    l.link_id,
                    l.campaign_id,
                    l.variant_id,
                    l.platform,
                    l.destination,
                    l.calendar_entry_id,
                    l.utm_source,
                    l.utm_medium,
                    l.utm_campaign,
                    l.utm_content,
                    l.final_url,
                    l.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn list_links(
        &self,
        scope: &Scope,
        campaign_id: Option<&str>,
        calendar_entry_id: Option<&str>,
    ) -> Result<Vec<TrackedLink>, Fail> {
        let sql = format!(
            "SELECT {LINK_COLUMNS} FROM tracked_links
             WHERE venture = ?1 AND channel = ?2 AND account = ?3
               AND (?4 IS NULL OR campaign_id = ?4) AND (?5 IS NULL OR calendar_entry_id = ?5)
             ORDER BY campaign_id ASC, variant_id ASC, platform ASC, link_id ASC"
        );
        let mut stmt = self.conn().prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    campaign_id,
                    calendar_entry_id
                ],
                read_link,
            )
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }

    fn load_visit(&self, scope: &Scope, visit_id: &str) -> Result<Option<LinkVisit>, Fail> {
        visits::load_visit(self.conn(), scope, visit_id)
    }

    fn insert_visit(&self, v: &LinkVisit) -> Result<(), Fail> {
        visits::insert_visit(self.conn(), v)
    }

    fn attribution_rows(
        &self,
        scope: &Scope,
        campaign_id: &str,
    ) -> Result<Vec<AttributionRow>, Fail> {
        let sql = "SELECT l.link_id, l.variant_id, l.platform, l.calendar_entry_id,
                (SELECT COUNT(*) FROM link_visits v
                  WHERE v.venture = l.venture AND v.channel = l.channel AND v.account = l.account
                    AND v.link_id = l.link_id) AS visits
             FROM tracked_links l
             WHERE l.venture = ?1 AND l.channel = ?2 AND l.account = ?3 AND l.campaign_id = ?4
             ORDER BY l.variant_id ASC, l.platform ASC, l.link_id ASC";
        let account = scope.account.clone();
        let mut stmt = self.conn().prepare(sql).map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, campaign_id],
                |r| {
                    Ok(AttributionRow {
                        link_id: r.get(0)?,
                        variant_id: r.get(1)?,
                        platform: r.get(2)?,
                        account: account.clone(),
                        calendar_entry_id: r.get(3)?,
                        visits: r.get::<_, i64>(4)? as u64,
                    })
                },
            )
            .map_err(db_err)?;
        rows.map(|row| row.map_err(db_err)).collect()
    }
}
