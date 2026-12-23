use super::*;

#[test]
fn search_threads_matches_via_fts() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    apply_messages(&conn, "a@x.com", &[msg("t1", &["INBOX"], false, 10)]).unwrap();
    let hits = search_threads_scoped(&conn, "subj", None, None, None).unwrap();
    assert_eq!(hits.len(), 1, "FTS finds the seeded thread");
    assert_eq!(hits[0].thread_id, "t1");
    assert_eq!(hits[0].match_count, 1);
    assert_eq!(hits[0].matching_message_id.as_deref(), Some("t1-10"));
    assert!(
        hits[0]
            .matching_message_excerpt
            .as_deref()
            .unwrap_or_default()
            .contains("subj"),
        "search rows include the matched message excerpt"
    );
    assert!(
        search_threads_scoped(&conn, "zzzznomatch", None, None, None)
            .unwrap()
            .is_empty(),
        "non-match returns nothing"
    );
}

#[test]
fn apply_search_messages_indexes_fts() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    let mut m = msg("t-search", &["INBOX"], false, 10);
    m.subject = "Needle receipt".into();
    apply_search_messages(&conn, "a@x.com", &[m]).unwrap();

    let hits = search_threads_scoped(&conn, "needle", None, None, None).unwrap();
    assert_eq!(
        hits.len(),
        1,
        "server-search upserts are locally searchable"
    );
    assert_eq!(hits[0].thread_id, "t-search");
}

// An incremental batch that touches only thread A must leave thread B's
// rollup row, labels and FTS row byte-identical.
#[test]
fn incremental_apply_leaves_other_threads_rollups_and_fts_untouched() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    let thread_a = msg("thread-a", &["INBOX"], false, 10);
    let thread_b = msg("thread-b", &["INBOX"], true, 20);
    apply_messages(&conn, "a@x.com", &[thread_a.clone(), thread_b.clone()]).unwrap();

    let thread_b_row = |conn: &Connection| -> (String, String, i64, i64) {
        conn.query_row(
            "SELECT subject, snippet, unread, last_message_at FROM threads
             WHERE account_id = 'a@x.com' AND id = 'thread-b'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    };
    let thread_b_labels = |conn: &Connection| -> Vec<String> {
        let mut stmt = conn
            .prepare(
                "SELECT label FROM thread_labels
                 WHERE account_id = 'a@x.com' AND thread_id = 'thread-b' ORDER BY label",
            )
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let thread_b_fts = |conn: &Connection| -> (i64, String) {
        conn.query_row(
            "SELECT rowid, message_id FROM fts_messages
             WHERE account_id = 'a@x.com' AND message_id = ?1",
            [&thread_b.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    let row_before = thread_b_row(&conn);
    let labels_before = thread_b_labels(&conn);
    let fts_before = thread_b_fts(&conn);

    let mut thread_a_followup = msg("thread-a", &["INBOX"], true, 30);
    thread_a_followup.subject = "follow-up".into();
    apply_search_messages(&conn, "a@x.com", &[thread_a_followup]).unwrap();

    assert_eq!(row_before, thread_b_row(&conn), "thread B's rollup row");
    assert_eq!(labels_before, thread_b_labels(&conn), "thread B's labels");
    assert_eq!(fts_before, thread_b_fts(&conn), "thread B's fts row");

    let thread_a_count: i64 = conn
        .query_row(
            "SELECT message_count FROM threads WHERE account_id = 'a@x.com' AND id = 'thread-a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        thread_a_count, 2,
        "thread A rollup reflects the new message"
    );
}

#[test]
fn search_threads_scoped_respects_account_and_label() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    upsert_account(&conn, "b@x.com").unwrap();
    apply_messages(
        &conn,
        "a@x.com",
        &[
            msg("a-inbox", &["INBOX"], false, 30),
            msg("a-sent", &["SENT"], false, 20),
        ],
    )
    .unwrap();
    apply_messages(&conn, "b@x.com", &[msg("b-inbox", &["INBOX"], false, 10)]).unwrap();

    let ids =
        |hits: Vec<ThreadRow>| -> Vec<String> { hits.into_iter().map(|t| t.thread_id).collect() };
    let all_inboxes = search_threads_scoped(&conn, "subj", None, Some("INBOX"), None).unwrap();
    assert_eq!(ids(all_inboxes), vec!["a-inbox", "b-inbox"]);

    let account_inbox =
        search_threads_scoped(&conn, "subj", Some("a@x.com"), Some("INBOX"), None).unwrap();
    assert_eq!(ids(account_inbox), vec!["a-inbox"]);

    let account_all = search_threads_scoped(&conn, "subj", Some("a@x.com"), None, None).unwrap();
    assert_eq!(ids(account_all), vec!["a-inbox", "a-sent"]);
}
