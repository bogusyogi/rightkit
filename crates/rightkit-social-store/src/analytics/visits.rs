//! Stored link visits (`link_visits`, schema v7). `link.record_visit` and a visit report import read and write
//! through these two statements. Both run on the caller's transaction; neither checks the channel or the link.

use rightkit_db::rusqlite::{self, params, Connection, OptionalExtension, Row};
use rightkit_social_analytics::protocol::{LinkVisit, Scope};
use rightkit_social_publish::util::db_err;

use crate::Fail;

const VISIT_COLUMNS: &str = "venture, channel, account, visit_id, link_id, visited_at, source_note";

const INSERT_VISIT: &str = "
INSERT INTO link_visits (venture, channel, account, visit_id, link_id, visited_at, source_note)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";

fn read_visit(r: &Row<'_>) -> rusqlite::Result<LinkVisit> {
    Ok(LinkVisit {
        scope: Scope {
            venture: r.get(0)?,
            channel: r.get(1)?,
            account: r.get(2)?,
        },
        visit_id: r.get(3)?,
        link_id: r.get(4)?,
        visited_at: r.get(5)?,
        source_note: r.get(6)?,
    })
}

/// The stored visit, if any.
pub fn load_visit(
    conn: &Connection,
    scope: &Scope,
    visit_id: &str,
) -> Result<Option<LinkVisit>, Fail> {
    let sql = format!(
        "SELECT {VISIT_COLUMNS} FROM link_visits
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND visit_id = ?4"
    );
    conn.query_row(
        &sql,
        params![scope.venture, scope.channel, scope.account, visit_id],
        read_visit,
    )
    .optional()
    .map_err(db_err)
}

/// Stores one visit. A visit id already stored in the scope fails on the key.
pub fn insert_visit(conn: &Connection, v: &LinkVisit) -> Result<(), Fail> {
    conn.execute(
        INSERT_VISIT,
        params![
            v.scope.venture,
            v.scope.channel,
            v.scope.account,
            v.visit_id,
            v.link_id,
            v.visited_at,
            v.source_note
        ],
    )
    .map_err(db_err)?;
    Ok(())
}
