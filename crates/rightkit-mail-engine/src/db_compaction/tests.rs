use super::*;
use crate::db::fts_index::{self, RebuildStep};
use crate::db::semantic::embedder::STORED_DIM;
use crate::db::semantic::storage::upsert_vector;
use crate::test_support::open_db;
use rightkit_db::rusqlite::params;

const GB: u64 = 1 << 30;
/// Tiny thresholds so a small database can be compacted in a test.
const LOW: Thresholds = Thresholds {
    min_free_bytes: 0,
    min_free_percent: 0,
};

#[test]
fn eligible_only_when_free_exceeds_both_thresholds() {
    let t = Thresholds::PRODUCTION;
    let disk = Some(100 * GB);
    // 3 GB free of 7.5 GB (40%): eligible.
    assert!(decide(7500 * (1 << 20), 3 * GB, false, disk, t).eligible);
    // Over 25% but not over 1 GB.
    assert!(!decide(2 * GB, GB, false, disk, t).eligible);
    // Over 1 GB but only 20% of the file.
    assert!(!decide(10 * GB, 2 * GB, false, disk, t).eligible);
    // Exactly 25% is not "exceeds".
    assert!(!decide(8 * GB, 2 * GB, false, disk, t).eligible);
}

#[test]
fn disk_space_must_cover_size_plus_ten_percent() {
    let t = Thresholds::PRODUCTION;
    let (file, free) = (8 * GB, 4 * GB);
    let need = file + file / 10;
    assert!(decide(file, free, false, Some(need), t).eligible);
    assert!(!decide(file, free, false, Some(need - 1), t).eligible);
    let unknown = decide(file, free, false, None, t);
    assert!(!unknown.eligible && unknown.reason.contains("disk"));
}

#[test]
fn pending_rebuild_blocks_before_anything_else() {
    let s = decide(8 * GB, 4 * GB, true, Some(100 * GB), Thresholds::PRODUCTION);
    assert!(!s.eligible && s.reason.contains("full-text"));
}

/// An encrypted database holding `n` indexed messages.
fn seeded(n: usize) -> (tempfile::TempDir, Connection) {
    let (dir, conn, _) = open_db();
    conn.execute("INSERT INTO accounts(id, created_at) VALUES('a1', 0)", [])
        .unwrap();
    for i in 0..n {
        let id = format!("m{i}");
        conn.execute(
            "INSERT INTO messages(account_id, id, thread_id, subject, snippet, internal_date)
             VALUES('a1', ?1, 't-'||?1, ?2, 'snip', 0)",
            params![id, format!("subject uniqueword{i}")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_bodies(account_id, message_id, mime_type, body)
             VALUES('a1', ?1, 'text/plain', ?2)",
            params![id, format!("body bodytoken{i} {}", "filler ".repeat(500))],
        )
        .unwrap();
    }
    fts_index::migrate_v15(&conn).unwrap();
    finish_rebuild(&conn);
    (dir, conn)
}

/// Message ids found by a search, resolved through `messages.rowid` exactly
/// as the search code does.
fn found(conn: &Connection, term: &str) -> Vec<String> {
    let mut st = conn
        .prepare(
            "SELECT m.id FROM fts_messages f JOIN messages m ON m.rowid = f.rowid
             WHERE fts_messages MATCH ?1",
        )
        .unwrap();
    let rows = st.query_map([term], |r| r.get::<_, String>(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

fn plain_vacuum(c: &Connection) -> Result<(), String> {
    c.execute_batch("VACUUM").map_err(|e| e.to_string())
}

/// VACUUM that also moves every `messages.rowid`, standing in for the
/// renumbering SQLite is allowed to do.
fn renumbering_vacuum(c: &Connection) -> Result<(), String> {
    plain_vacuum(c)?;
    c.execute_batch("UPDATE messages SET rowid = rowid + 1000")
        .map_err(|e| e.to_string())
}

fn delete_early(conn: &Connection, count: usize) {
    for i in 0..count {
        let id = format!("m{i}");
        conn.execute(
            "DELETE FROM message_search WHERE rowid = (SELECT rowid FROM messages WHERE id = ?1)",
            [&id],
        )
        .unwrap();
        conn.execute("DELETE FROM message_bodies WHERE message_id = ?1", [&id])
            .unwrap();
        conn.execute("DELETE FROM messages WHERE id = ?1", [&id])
            .unwrap();
    }
}

fn finish_rebuild(conn: &Connection) {
    loop {
        match fts_index::rebuild_step(conn, fts_index::REBUILD_BATCH).unwrap() {
            RebuildStep::Swapped | RebuildStep::Idle => return,
            RebuildStep::Progress(_) => {}
        }
    }
}

fn marker(conn: &Connection) -> Option<String> {
    crate::db::get_setting(conn, verify::MARKER_KEY).unwrap()
}

#[test]
fn search_still_finds_the_right_messages_after_compaction() {
    let (_dir, conn) = seeded(30);
    delete_early(&conn, 12); // leaves rowid gaps at the front
    let report = compact_with(&conn, Some(u64::MAX), LOW, plain_vacuum).unwrap();
    if report.rowids_renumbered {
        finish_rebuild(&conn); // real SQLite renumbered: the repair path ran
    }
    assert_eq!(found(&conn, "uniqueword20"), vec!["m20".to_string()]);
    assert_eq!(found(&conn, "bodytoken29"), vec!["m29".to_string()]);
    assert!(found(&conn, "uniqueword3").is_empty(), "deleted message");
    assert!(marker(&conn).is_none());
}

#[test]
fn renumbered_rowids_trigger_a_rebuild_and_vector_reset() {
    let (_dir, conn) = seeded(30);
    let rowid: i64 = conn
        .query_row("SELECT rowid FROM messages WHERE id = 'm20'", [], |r| {
            r.get(0)
        })
        .unwrap();
    upsert_vector(&conn, rowid, &[0.5; STORED_DIM]).unwrap();
    conn.execute(
        "INSERT INTO semantic_index_state(account_id, done) VALUES('a1', 1)",
        [],
    )
    .unwrap();

    delete_early(&conn, 12); // last, so the freed pages are still free
    let report = compact_with(&conn, Some(u64::MAX), LOW, renumbering_vacuum).unwrap();

    assert!(report.rowids_renumbered && report.rebuild_registered);
    // Stale index answers nothing rather than the wrong message.
    assert!(found(&conn, "uniqueword20").is_empty());
    assert!(rebuild_registered(&conn).unwrap());
    let vectors: i64 = conn
        .query_row("SELECT count(*) FROM message_vec", [], |r| r.get(0))
        .unwrap();
    let states: i64 = conn
        .query_row("SELECT count(*) FROM semantic_index_state", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!((vectors, states), (0, 0));

    finish_rebuild(&conn);
    assert_eq!(found(&conn, "uniqueword20"), vec!["m20".to_string()]);
    assert_eq!(found(&conn, "bodytoken19"), vec!["m19".to_string()]);
    assert!(found(&conn, "uniqueword2").is_empty());
}

#[test]
fn refuses_while_a_rebuild_or_cleanup_is_pending() {
    for cursor in [0i64, 7, -1] {
        let (_dir, conn) = seeded(5);
        conn.execute("INSERT INTO fts_rebuild_state VALUES (1, ?1, 0)", [cursor])
            .unwrap();
        let err = compact_with(&conn, Some(u64::MAX), LOW, |_| {
            panic!("VACUUM must not run while a rebuild is pending")
        })
        .unwrap_err();
        assert!(err.contains("full-text"), "{err}");
    }
}

#[test]
fn refuses_without_enough_disk_and_leaves_no_marker() {
    let (_dir, conn) = seeded(10);
    delete_early(&conn, 6);
    let err = compact_with(&conn, Some(1), LOW, |_| panic!("must not vacuum")).unwrap_err();
    assert!(err.contains("disk"), "{err}");
    assert!(marker(&conn).is_none());
}

#[test]
fn failed_vacuum_clears_the_marker_and_reports() {
    let (_dir, conn) = seeded(5);
    delete_early(&conn, 2);
    let err = compact_with(&conn, Some(u64::MAX), LOW, |_| Err("disk full".into())).unwrap_err();
    assert!(err.contains("disk full"), "{err}");
    assert!(marker(&conn).is_none());
    assert_eq!(found(&conn, "uniqueword4"), vec!["m4".to_string()]);
}

#[test]
fn interrupted_compaction_is_repaired_on_the_next_start() {
    let (_dir, conn) = seeded(10);
    let before = verify::fingerprint(&conn).unwrap();
    verify::set_marker(&conn, &before).unwrap();
    // Crash after VACUUM moved the rowids, before verification.
    conn.execute_batch("UPDATE messages SET rowid = rowid + 1000")
        .unwrap();
    assert!(recover_interrupted(&conn).unwrap());
    finish_rebuild(&conn);
    assert_eq!(found(&conn, "uniqueword7"), vec!["m7".to_string()]);
    // Nothing to do the second time, and an unchanged database is left alone.
    assert!(!recover_interrupted(&conn).unwrap());
    verify::set_marker(&conn, &verify::fingerprint(&conn).unwrap()).unwrap();
    assert!(!recover_interrupted(&conn).unwrap());
    assert!(!rebuild_registered(&conn).unwrap());
}

#[test]
fn failed_repair_is_retried_once_and_clears_the_marker() {
    let (_dir, conn) = seeded(6);
    let before = verify::fingerprint(&conn).unwrap();
    verify::set_marker(&conn, &before).unwrap();
    conn.execute_batch("UPDATE messages SET rowid = rowid + 1000")
        .unwrap();
    verify::repair_with_retry(&conn, |_| Err("injected".into())).unwrap();
    assert!(marker(&conn).is_none());
    assert!(rebuild_registered(&conn).unwrap());
    finish_rebuild(&conn);
    assert_eq!(found(&conn, "uniqueword3"), vec!["m3".to_string()]);
}

#[test]
fn repair_that_keeps_failing_keeps_the_marker_and_says_search_may_be_wrong() {
    let (_dir, conn) = seeded(30);
    conn.execute(
        "INSERT INTO semantic_index_state(account_id, done) VALUES('a1', 1)",
        [],
    )
    .unwrap();
    conn.execute_batch(
        "CREATE TRIGGER block_requeue BEFORE DELETE ON semantic_index_state
         BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
    )
    .unwrap();
    delete_early(&conn, 12); // last, so the freed pages are still free
    let err = compact_with(&conn, Some(u64::MAX), LOW, renumbering_vacuum).unwrap_err();
    assert!(err.contains("until Example Mail is restarted"), "{err}");
    assert!(
        marker(&conn).is_some(),
        "marker stays so the next start/unlock repairs"
    );
    // The next recovery (start or unlock) succeeds once the fault is gone.
    conn.execute_batch("DROP TRIGGER block_requeue").unwrap();
    assert!(recover_interrupted(&conn).unwrap());
    finish_rebuild(&conn);
    assert_eq!(found(&conn, "uniqueword20"), vec!["m20".to_string()]);
}
