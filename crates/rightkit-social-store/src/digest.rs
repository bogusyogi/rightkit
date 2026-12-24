//! `DigestStore` of `rightkit-research-digest` over `research_digests`, `digest_applications` (schema v16)
//! and `digest_slot_reservations` (schema v34). The calendar tables it extends are the handle's
//! `CalendarStore`; the one read of `calendar_entries` here is the taken-instant read.

use rightkit_content_plan::calendar::CalendarStore;
use rightkit_db::rusqlite::{self, params, OptionalExtension};
use rightkit_research_digest::protocol::{DigestApplication, DigestRecord, DigestSlotReservation};
use rightkit_research_digest::DigestStore;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{db_err, internal};

use crate::tables::{StoreSql, Tables};
use crate::Fail;

/// `OR IGNORE` skips an instant another apply reserved first; the plan already excluded reserved instants, so this
/// only guards a concurrent apply.
const INSERT_RESERVATION: &str = "
INSERT OR IGNORE INTO digest_slot_reservations (venture, channel, account, scheduled_at, digest_id,
    digest_entry_id, entry_id, reserved_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";

const INSERT_DIGEST: &str = "
INSERT INTO research_digests (venture, channel, account, digest_id, digest_date, entries_json, created_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";

/// `OR IGNORE` only skips an application that a concurrent apply already recorded. The row count says whether
/// this call recorded it, so the diff lists only what this call added.
const INSERT_APPLICATION: &str = "
INSERT OR IGNORE INTO digest_applications (venture, channel, account, digest_id, digest_entry_id, brief_id, entry_id,
    applied_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";

fn record(
    scope: &Scope,
    digest_id: &str,
    digest_date: String,
    entries_json: &str,
    created_at: String,
) -> Result<DigestRecord, Fail> {
    Ok(DigestRecord {
        scope: scope.clone(),
        digest_id: digest_id.to_string(),
        digest_date,
        entries: serde_json::from_str(entries_json).map_err(internal)?,
        created_at,
    })
}

impl<H: CalendarStore + StoreSql + ?Sized> DigestStore for Tables<'_, H> {
    fn digest(&self, scope: &Scope, digest_id: &str) -> Result<Option<DigestRecord>, Fail> {
        let row: Option<(String, String, String)> = self
            .0
            .sql()
            .query_row(
                "SELECT digest_date, entries_json, created_at FROM research_digests
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND digest_id = ?4",
                params![scope.venture, scope.channel, scope.account, digest_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(db_err)?;
        row.map(|(digest_date, entries_json, created_at)| {
            record(scope, digest_id, digest_date, &entries_json, created_at)
        })
        .transpose()
    }

    fn entry_times(&self, scope: &Scope) -> Result<Vec<(String, String)>, Fail> {
        let mut stmt = self
            .0
            .sql()
            .prepare(
                "SELECT entry_id, scheduled_at FROM calendar_entries
             WHERE venture = ?1 AND channel = ?2 AND account = ?3",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![scope.venture, scope.channel, scope.account], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(db_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_err)
    }

    fn digests(&self, scope: &Scope) -> Result<Vec<DigestRecord>, Fail> {
        let mut stmt = self
            .0
            .sql()
            .prepare(
                "SELECT digest_id, digest_date, entries_json, created_at FROM research_digests
             WHERE venture = ?1 AND channel = ?2 AND account = ?3
             ORDER BY digest_date ASC, digest_id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(params![scope.venture, scope.channel, scope.account], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(db_err)?;
        let mut digests = Vec::new();
        for row in rows {
            let (digest_id, digest_date, entries_json, created_at) = row.map_err(db_err)?;
            digests.push(record(
                scope,
                &digest_id,
                digest_date,
                &entries_json,
                created_at,
            )?);
        }
        Ok(digests)
    }

    fn insert_digest(&self, digest: &DigestRecord) -> Result<(), Fail> {
        let entries_json = serde_json::to_string(&digest.entries).map_err(internal)?;
        let scope = &digest.scope;
        self.0
            .sql()
            .execute(
                INSERT_DIGEST,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    digest.digest_id,
                    digest.digest_date,
                    entries_json,
                    digest.created_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn applications(&self, scope: &Scope, digest_id: &str) -> Result<Vec<DigestApplication>, Fail> {
        let mut stmt = self
            .0
            .sql()
            .prepare(
                "SELECT digest_entry_id, brief_id, entry_id, applied_at FROM digest_applications
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND digest_id = ?4
             ORDER BY applied_at ASC, digest_entry_id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, digest_id],
                |r| {
                    Ok(DigestApplication {
                        digest_id: digest_id.to_string(),
                        digest_entry_id: r.get(0)?,
                        brief_id: r.get(1)?,
                        entry_id: r.get(2)?,
                        applied_at: r.get(3)?,
                    })
                },
            )
            .map_err(db_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_err)
    }

    fn insert_application(
        &self,
        scope: &Scope,
        application: &DigestApplication,
    ) -> Result<bool, Fail> {
        let added = self
            .0
            .sql()
            .execute(
                INSERT_APPLICATION,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    application.digest_id,
                    application.digest_entry_id,
                    application.brief_id,
                    application.entry_id,
                    application.applied_at
                ],
            )
            .map_err(db_err)?;
        Ok(added == 1)
    }

    fn insert_reservation(
        &self,
        scope: &Scope,
        reservation: &DigestSlotReservation,
    ) -> Result<(), Fail> {
        self.0
            .sql()
            .execute(
                INSERT_RESERVATION,
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    reservation.scheduled_at,
                    reservation.digest_id,
                    reservation.digest_entry_id,
                    reservation.entry_id,
                    reservation.reserved_at
                ],
            )
            .map_err(db_err)?;
        Ok(())
    }

    fn delete_reservation(
        &self,
        scope: &Scope,
        digest_id: &str,
        digest_entry_id: &str,
    ) -> Result<bool, Fail> {
        let n = self
            .0
            .sql()
            .execute(
                "DELETE FROM digest_slot_reservations
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND digest_id = ?4 AND digest_entry_id = ?5",
                params![
                    scope.venture,
                    scope.channel,
                    scope.account,
                    digest_id,
                    digest_entry_id
                ],
            )
            .map_err(db_err)?;
        Ok(n == 1)
    }

    fn reservations(
        &self,
        scope: &Scope,
        digest_id: Option<&str>,
    ) -> Result<Vec<DigestSlotReservation>, Fail> {
        let mut stmt = self
            .0
            .sql()
            .prepare(
                "SELECT digest_id, digest_entry_id, entry_id, scheduled_at, reserved_at FROM digest_slot_reservations
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND (?4 IS NULL OR digest_id = ?4)
             ORDER BY scheduled_at ASC, digest_entry_id ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map(
                params![scope.venture, scope.channel, scope.account, digest_id],
                |r| {
                    Ok(DigestSlotReservation {
                        digest_id: r.get(0)?,
                        digest_entry_id: r.get(1)?,
                        entry_id: r.get(2)?,
                        scheduled_at: r.get(3)?,
                        reserved_at: r.get(4)?,
                    })
                },
            )
            .map_err(db_err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_err)
    }
}
