//! The stored verdict records of one subject.

use rightkit_db::rusqlite::{params, Connection};
use rightkit_social_publish::protocol::Scope;
use serde_json::Value;

use crate::error::GateError;
use crate::types::{GateHost, GateRecord};

/// Default and largest page.
const RECORDS_DEFAULT: i64 = 50;
const RECORDS_MAX: i64 = 500;

/// The stored records of one subject, newest first. `limit` is 1 to 500, default 50.
pub fn records<H: GateHost + ?Sized>(
    conn: &Connection,
    host: &H,
    scope: &Scope,
    subject_id: &str,
    limit: Option<i64>,
) -> Result<Vec<GateRecord>, GateError> {
    if subject_id.trim().is_empty() {
        return Err(GateError::bad("subject_id must not be empty"));
    }
    let limit = limit.unwrap_or(RECORDS_DEFAULT);
    if !(1..=RECORDS_MAX).contains(&limit) {
        return Err(GateError::bad(format!(
            "limit must be between 1 and {RECORDS_MAX}, got {limit}"
        )));
    }
    host.require_scope(conn, scope)?;
    let mut stmt = conn
        .prepare(
            "SELECT record_seq, subject_id, text_hash, policy_revision, disposition, checked_at, record_json
             FROM gate_records
             WHERE venture = ?1 AND channel = ?2 AND account = ?3 AND subject_id = ?4
             ORDER BY record_seq DESC LIMIT ?5",
        )
        .map_err(GateError::db)?;
    let rows = stmt
        .query_map(
            params![
                scope.venture,
                scope.channel,
                scope.account,
                subject_id,
                limit
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )
        .map_err(GateError::db)?;
    let mut out = Vec::new();
    for row in rows {
        let (record_seq, subject_id, text_hash, policy_revision, disposition, checked_at, json) =
            row.map_err(GateError::db)?;
        let record: Value = serde_json::from_str(&json)
            .map_err(|e| GateError::db(format!("stored gate record {record_seq}: {e}")))?;
        out.push(GateRecord {
            record_seq,
            subject_id,
            text_hash,
            policy_revision,
            disposition,
            checked_at,
            record,
        });
    }
    Ok(out)
}
