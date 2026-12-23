use super::*;

// Incremental `apply_messages` only rebuilds the threads its messages touch.
// These pin that the rollups still match the full rebuild's result and that
// untouched threads stay byte-identical.

// One message per thread, so each thread has its own thread_labels row.
fn seed_populated_db(conn: &Connection, account_id: &str, threads: usize) {
    upsert_account(conn, account_id).unwrap();
    let mut to_apply: Vec<FetchedMessage> = Vec::with_capacity(threads);
    for i in 0..threads {
        let thread = format!("t-seed-{i}");
        let m = msg(&thread, &["INBOX"], false, 1_000_000 + i as i64);
        to_apply.push(m);
    }
    apply_messages(conn, account_id, &to_apply).unwrap();
}

#[test]
fn apply_messages_incremental_matches_full_rollup_for_new_messages() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();

    let existing: Vec<FetchedMessage> = (0..50)
        .map(|i| {
            msg(
                &format!("t-existing-{i}"),
                &["INBOX"],
                false,
                1000 + i as i64,
            )
        })
        .collect();
    apply_messages(&conn, "a@x.com", &existing).unwrap();

    let batch: Vec<FetchedMessage> = (0..25)
        .map(|i| {
            let mut m = msg(
                &format!("t-new-{i}"),
                &["INBOX", "STARRED"],
                true,
                5000 + i as i64,
            );
            m.subject = format!("new-{i}-subj");
            m.snippet = format!("new-{i}-snip");
            m
        })
        .collect();
    apply_messages(&conn, "a@x.com", &batch).unwrap();

    let thread_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM threads", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        thread_count, 75,
        "50 existing + 25 new threads must all be present"
    );

    let mut stmt = conn
        .prepare(
            "SELECT id, subject, snippet, message_count, starred
             FROM threads WHERE id LIKE 't-new-%' ORDER BY id",
        )
        .unwrap();
    let rows: Vec<(String, String, String, i64, bool)> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)? != 0,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.len(), 25);
    for (id, subj, snip, msg_count, starred) in &rows {
        let n: usize = id
            .strip_prefix("t-new-")
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("unexpected id format: {id}"));
        assert_eq!(subj, &format!("new-{n}-subj"), "subject for {id}");
        assert_eq!(snip, &format!("new-{n}-snip"), "snippet for {id}");
        assert_eq!(*msg_count, 1, "{id} has one message");
        assert!(*starred, "{id} STARRED label must set the starred flag");
    }

    let existing_max_date: i64 = conn
        .query_row(
            "SELECT MAX(last_message_at) FROM threads WHERE id LIKE 't-existing-%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        existing_max_date,
        1000 + 49,
        "existing threads untouched by the new batch"
    );
}

#[test]
fn apply_messages_incremental_updates_only_touched_threads() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();

    seed_populated_db(&conn, "a@x.com", 100);

    let snapshot = |conn: &Connection| -> Vec<(String, String, i64, i64)> {
        let mut stmt = conn
            .prepare(
                "SELECT id, snippet, last_message_at, message_count
                 FROM threads WHERE id != 't-seed-0' ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    };
    let before = snapshot(&conn);

    let batch: Vec<FetchedMessage> = (0..5)
        .map(|i| {
            let mut m = msg("t-seed-0", &["INBOX"], false, 2_000_000 + i as i64);
            m.subject = format!("seed-0-update-{i}");
            m
        })
        .collect();
    apply_messages(&conn, "a@x.com", &batch).unwrap();

    assert_eq!(
        before,
        snapshot(&conn),
        "incremental rebuild must leave non-touched threads byte-identical"
    );

    let (count, last_at): (i64, i64) = conn
        .query_row(
            "SELECT message_count, last_message_at FROM threads WHERE id = 't-seed-0'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(count, 6, "t-seed-0 now has 6 messages");
    assert_eq!(
        last_at, 2_000_004,
        "last_message_at tracks the newest message"
    );
}

#[test]
fn apply_messages_incremental_updates_important_flag() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();

    apply_messages(&conn, "a@x.com", &[msg("t1", &["INBOX"], false, 1_000)]).unwrap();
    let important_before: bool = conn
        .query_row("SELECT important FROM threads WHERE id = 't1'", [], |r| {
            Ok(r.get::<_, i64>(0)? != 0)
        })
        .unwrap();
    assert!(
        !important_before,
        "no IMPORTANT label means important=false"
    );

    let mut important_msg = msg("t1", &["INBOX", "IMPORTANT"], false, 2_000);
    important_msg.subject = "important now".into();
    apply_messages(&conn, "a@x.com", &[important_msg]).unwrap();

    let (important_after, has_important_label): (bool, bool) = conn
        .query_row(
            "SELECT
               (SELECT important FROM threads WHERE id = 't1'),
               EXISTS(SELECT 1 FROM thread_labels WHERE account_id='a@x.com' AND thread_id='t1' AND label='IMPORTANT')",
            [],
            |r| Ok((r.get::<_, i64>(0)? != 0, r.get::<_, i64>(1)? != 0)),
        )
        .unwrap();
    assert!(has_important_label, "IMPORTANT label row written");
    assert!(
        important_after,
        "incremental rebuild must propagate IMPORTANT into threads.important"
    );
}

#[test]
fn apply_messages_empty_batch_is_a_noop() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    seed_populated_db(&conn, "a@x.com", 10);

    let snapshot = |conn: &Connection| -> Vec<(String, i64)> {
        let mut stmt = conn
            .prepare("SELECT id, message_count FROM threads ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let before = snapshot(&conn);

    let n = apply_messages(&conn, "a@x.com", &[]).unwrap();
    assert_eq!(n, 0, "empty batch returns 0");
    assert_eq!(
        before,
        snapshot(&conn),
        "empty apply must not touch anything"
    );
}
