//! Per-event checksums (`event_checksum`), kept beside the log in `event_checksums`.
//!
//! The checksum covers the session id, seq, kind, stored payload and timestamp, so a changed byte in
//! any of them is found when the row is read, even when the payload is still valid JSON. A row
//! written without the switch has no checksum: it stays readable and is counted as unchecked, never
//! as verified. A mismatch is an error, so no reader is handed the damaged row.

use crate::error::{Result, StorageError};
use crate::events::EventRow;
use crate::Storage;
use rightkit_db::rusqlite::{self, Connection, OptionalExtension};
use std::collections::BTreeMap;

const ALGO: &str = "sha256-v1";

/// The trigger lives in the database, so a row an older binary deletes takes its checksum with it.
const EVENT_CHECKSUMS_SQL: &str = "CREATE TABLE IF NOT EXISTS event_checksums (\
    session_id TEXT NOT NULL, \
    seq        INTEGER NOT NULL, \
    algo       TEXT NOT NULL, \
    checksum   TEXT NOT NULL, \
    PRIMARY KEY (session_id, seq)\
) WITHOUT ROWID;\
CREATE TRIGGER IF NOT EXISTS event_checksums_event_deleted AFTER DELETE ON events BEGIN \
    DELETE FROM event_checksums WHERE session_id = old.session_id AND seq = old.seq; \
END;";

/// What a check of one session's log found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventIntegrity {
    /// Rows whose checksum matches.
    pub verified: usize,
    /// Rows written without a checksum (before the switch, or with it off).
    pub unchecked: usize,
    /// Rows whose stored bytes no longer match their checksum.
    pub mismatched: Vec<i64>,
    /// Checksummed seqs that no longer have a row.
    pub missing: Vec<i64>,
}

impl EventIntegrity {
    pub fn is_damaged(&self) -> bool {
        !self.mismatched.is_empty() || !self.missing.is_empty()
    }
}

pub(crate) fn ensure_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(EVENT_CHECKSUMS_SQL)?;
    Ok(())
}

/// SHA-256 over the row's fields, each preceded by its length so two rows cannot share a byte string.
pub(crate) fn event_checksum(
    session_id: &str,
    seq: i64,
    kind: &str,
    payload_json: &str,
    created_at: &str,
) -> String {
    let mut hasher = rightkit_fs::digest::Sha256Hasher::new();
    let seq = seq.to_le_bytes();
    for field in [
        session_id.as_bytes(),
        seq.as_slice(),
        kind.as_bytes(),
        payload_json.as_bytes(),
        created_at.as_bytes(),
    ] {
        hasher.update(&(field.len() as u64).to_le_bytes());
        hasher.update(field);
    }
    hasher.finalize()
}

/// Store the checksum of a row the caller has just inserted, in the caller's transaction. Does
/// nothing with the switch off.
pub(crate) fn record(
    conn: &Connection,
    session_id: &str,
    seq: i64,
    kind: &str,
    payload_json: &str,
    created_at: &str,
) -> rusqlite::Result<()> {
    if !crate::harness_options::event_checksum() {
        return Ok(());
    }
    conn.execute(
        "INSERT OR REPLACE INTO event_checksums (session_id, seq, algo, checksum) \
         VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            session_id,
            seq,
            ALGO,
            event_checksum(session_id, seq, kind, payload_json, created_at)
        ],
    )?;
    Ok(())
}

/// The quarantine replaces a payload on purpose. When the row still matched its checksum the new
/// payload gets a new one; when it did not, the stale checksum stays, so the damage is reported by
/// the next read instead of being repaired out of sight. Runs whatever the switch says, because a
/// database the switch was once on for already holds checksums.
pub(crate) fn follow_replacement(
    conn: &Connection,
    session_id: &str,
    seq: i64,
    kind: &str,
    old_payload: &str,
    new_payload: &str,
    created_at: &str,
) -> rusqlite::Result<()> {
    let stored: Option<String> = match conn
        .query_row(
            "SELECT checksum FROM event_checksums WHERE session_id = ?1 AND seq = ?2",
            rusqlite::params![session_id, seq],
            |row| row.get(0),
        )
        .optional()
    {
        Ok(stored) => stored,
        Err(error) if error.to_string().contains("no such table") => None,
        Err(error) => return Err(error),
    };
    if stored
        .is_some_and(|sum| sum == event_checksum(session_id, seq, kind, old_payload, created_at))
    {
        conn.execute(
            "UPDATE event_checksums SET checksum = ?3 WHERE session_id = ?1 AND seq = ?2",
            rusqlite::params![
                session_id,
                seq,
                event_checksum(session_id, seq, kind, new_payload, created_at)
            ],
        )?;
    }
    Ok(())
}

fn stored_checksums(
    conn: &Connection,
    session_id: &str,
    from_seq: i64,
    to_seq: i64,
) -> Result<BTreeMap<i64, String>> {
    let mut stmt = match conn.prepare(
        "SELECT seq, checksum FROM event_checksums \
         WHERE session_id = ?1 AND seq >= ?2 AND seq <= ?3",
    ) {
        Ok(stmt) => stmt,
        // A read-only pool on a database the switch has never written: every row is unchecked.
        Err(error) if error.to_string().contains("no such table") => return Ok(BTreeMap::new()),
        Err(error) => return Err(error.into()),
    };
    let rows = stmt.query_map(rusqlite::params![session_id, from_seq, to_seq], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = BTreeMap::new();
    for row in rows {
        let (seq, checksum) = row?;
        out.insert(seq, checksum);
    }
    Ok(out)
}

fn check(conn: &Connection, session_id: &str, rows: &[EventRow]) -> Result<EventIntegrity> {
    let mut found = EventIntegrity::default();
    let Some(from_seq) = rows.iter().map(|row| row.seq).min() else {
        return Ok(found);
    };
    let to_seq = rows.iter().map(|row| row.seq).max().unwrap_or(from_seq);
    let mut stored = stored_checksums(conn, session_id, from_seq, to_seq)?;
    for row in rows {
        match stored.remove(&row.seq) {
            None => found.unchecked += 1,
            Some(checksum)
                if checksum
                    == event_checksum(
                        &row.session_id,
                        row.seq,
                        &row.kind,
                        &row.payload_json,
                        &row.created_at,
                    ) =>
            {
                found.verified += 1;
            }
            Some(_) => found.mismatched.push(row.seq),
        }
    }
    found.missing = stored.into_keys().collect();
    Ok(found)
}

/// Check a contiguous run of rows as read from `events` (spill stubs not yet restored). `Err` when
/// any row fails. Does nothing with the switch off.
pub(crate) fn verify_rows(conn: &Connection, session_id: &str, rows: &[EventRow]) -> Result<()> {
    if !crate::harness_options::event_checksum() {
        return Ok(());
    }
    let found = check(conn, session_id, rows)?;
    if !found.is_damaged() {
        return Ok(());
    }
    tracing::error!(
        session_id = %session_id,
        mismatched_seqs = ?found.mismatched,
        missing_seqs = ?found.missing,
        "EVENT LOG DAMAGED: stored events do not match their checksums; the read is refused"
    );
    Err(StorageError::EventChecksum {
        session_id: session_id.to_string(),
        mismatched: found.mismatched,
        missing: found.missing,
    })
}

impl Storage {
    /// Check a session's whole log against its checksums, one page at a time, and count the rows
    /// that have none. Reports damage instead of failing, and works with the switch off.
    pub fn event_integrity(&self, session_id: &str) -> Result<EventIntegrity> {
        const PAGE_ROWS: i64 = 512;
        let mut total = EventIntegrity::default();
        let mut after = 0i64;
        loop {
            let rows = {
                let mut stmt = self.conn.prepare(
                    "SELECT session_id, seq, kind, payload_json, created_at FROM events \
                     WHERE session_id = ?1 AND seq > ?2 ORDER BY seq ASC LIMIT ?3",
                )?;
                let rows = stmt.query_map(
                    rusqlite::params![session_id, after, PAGE_ROWS],
                    crate::events::map_event,
                )?;
                rows.collect::<rusqlite::Result<Vec<EventRow>>>()?
            };
            let Some(last) = rows.last().map(|row| row.seq) else {
                break;
            };
            let page = check(&self.conn, session_id, &rows)?;
            total.verified += page.verified;
            total.unchecked += page.unchecked;
            total.mismatched.extend(page.mismatched);
            total.missing.extend(page.missing);
            // A checksum in the hole between two pages belongs to a row that is gone.
            if rows[0].seq > after + 1 {
                total.missing.extend(
                    stored_checksums(&self.conn, session_id, after + 1, rows[0].seq - 1)?
                        .into_keys(),
                );
            }
            after = last;
        }
        total
            .missing
            .extend(stored_checksums(&self.conn, session_id, after + 1, i64::MAX)?.into_keys());
        total.missing.sort_unstable();
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use crate::harness_options::test_override::EVENT_CHECKSUM;
    use crate::{Storage, StorageError};

    fn with_switch<T>(on: bool, run: impl FnOnce() -> T) -> T {
        EVENT_CHECKSUM.with(|cell| cell.set(Some(on)));
        let out = run();
        EVENT_CHECKSUM.with(|cell| cell.set(None));
        out
    }

    fn seeded(rows: usize) -> Storage {
        let mut storage = Storage::open_in_memory().expect("storage");
        for i in 1..=rows {
            storage
                .append_event("s", "k", &format!(r#"{{"text":"value {i}"}}"#))
                .expect("append");
        }
        storage
    }

    fn overwrite(storage: &Storage, seq: i64, payload: &str) {
        storage
            .conn
            .execute(
                "UPDATE events SET payload_json = ?1 WHERE session_id = 's' AND seq = ?2",
                (payload, seq),
            )
            .expect("overwrite");
    }

    #[test]
    fn an_untouched_log_is_read_and_reported_verified() {
        with_switch(true, || {
            let storage = seeded(3);
            assert_eq!(storage.all_events("s").expect("read").len(), 3);
            let found = storage.event_integrity("s").expect("check");
            assert_eq!((found.verified, found.unchecked), (3, 0));
            assert!(!found.is_damaged());
        });
    }

    #[test]
    fn one_changed_byte_in_a_valid_payload_refuses_every_reader() {
        with_switch(true, || {
            let storage = seeded(3);
            overwrite(&storage, 2, r#"{"text":"valuE 2"}"#);
            assert!(matches!(
                storage.all_events("s"),
                Err(StorageError::EventChecksum { ref mismatched, .. }) if mismatched == &[2]
            ));
            assert!(storage.events_after("s", 0).is_err());
            assert!(storage.events_page_after("s", 0, 10).is_err());
            assert!(storage.events_before("s", 9, 10).is_err());
            assert!(storage.events_in_range("s", 1, 3, 10).is_err());
            // A read that does not touch the damaged row still works.
            assert_eq!(storage.events_after("s", 2).expect("tail").len(), 1);
            assert_eq!(storage.event_integrity("s").expect("check").mismatched, [2]);
        });
    }

    #[test]
    fn rows_without_a_checksum_stay_readable_and_are_counted_apart() {
        let mut storage = with_switch(false, || seeded(2));
        with_switch(true, || {
            super::ensure_table(&storage.conn).expect("table");
            storage.append_event("s", "k", "{}").expect("append");
            assert_eq!(storage.all_events("s").expect("read").len(), 3);
            let found = storage.event_integrity("s").expect("check");
            assert_eq!((found.verified, found.unchecked), (1, 2));
        });
    }

    #[test]
    fn with_the_switch_off_nothing_is_stored() {
        with_switch(false, || {
            let storage = seeded(2);
            let tables: i64 = storage
                .conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name LIKE 'event_checksums%'",
                    [],
                    |row| row.get(0),
                )
                .expect("count");
            assert_eq!(tables, 0);
            let found = storage.event_integrity("s").expect("check");
            assert_eq!((found.verified, found.unchecked), (0, 2));
        });
    }

    #[test]
    fn a_deleted_row_takes_its_checksum_with_it() {
        with_switch(true, || {
            let storage = seeded(3);
            storage
                .conn
                .execute("DELETE FROM events WHERE session_id = 's' AND seq = 3", [])
                .expect("delete");
            let found = storage.event_integrity("s").expect("check");
            assert_eq!(found.verified, 2);
            assert!(!found.is_damaged());
        });
    }

    #[test]
    fn a_quarantined_payload_that_was_never_damaged_stays_readable() {
        with_switch(true, || {
            let mut storage = seeded(1);
            storage.append_event("s", "k", "{glued").expect("append");
            storage
                .quarantine_malformed_payload_events("s")
                .expect("quarantine");
            assert_eq!(storage.all_events("s").expect("read").len(), 2);
        });
    }

    #[test]
    fn a_payload_damaged_into_invalid_json_is_not_repaired_out_of_sight() {
        with_switch(true, || {
            let mut storage = seeded(2);
            overwrite(&storage, 1, r#"{"text":"value 1"#);
            storage
                .quarantine_malformed_payload_events("s")
                .expect("quarantine");
            assert!(matches!(
                storage.all_events("s"),
                Err(StorageError::EventChecksum { .. })
            ));
        });
    }
}
