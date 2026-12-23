use super::*;
use crate::db::fts_index;

// The full-text index is external-content FTS5 over plain text extracted from
// the body. These pin the extraction and the per-message maintenance.

fn add_message(conn: &Connection, id: &str, subject: &str, mime: &str, body: &str) {
    conn.execute(
        "INSERT OR IGNORE INTO accounts(id, created_at) VALUES('a1', 0)",
        [],
    )
    .ok();
    conn.execute(
        "INSERT INTO messages(account_id, id, thread_id, subject, snippet, internal_date)
         VALUES('a1', ?1, 't-'||?1, ?2, 'snip', 0)",
        params![id, subject],
    )
    .unwrap();
    set_body(conn, id, mime, body);
}

fn set_body(conn: &Connection, id: &str, mime: &str, body: &str) {
    conn.execute(
        "INSERT OR REPLACE INTO message_bodies(account_id, message_id, mime_type, body)
         VALUES('a1', ?1, ?2, ?3)",
        params![id, mime, body],
    )
    .unwrap();
}

fn hits(conn: &Connection, q: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM fts_messages WHERE fts_messages MATCH ?1",
        [q],
        |r| r.get(0),
    )
    .unwrap()
}

fn integrity_ok(conn: &Connection) {
    conn.execute(
        "INSERT INTO fts_messages(fts_messages, rank) VALUES('integrity-check', 1)",
        [],
    )
    .expect("fts integrity-check");
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn html_text_is_searchable_and_markup_is_not() {
    let conn = test_conn();
    add_message(
        &conn,
        "m1",
        "report",
        "text/html",
        "<div class=\"wrapperbox\" style=\"color:red\"><b>Quarterly</b> zeppelin report</div>",
    );
    fts_index::index_messages(&conn, "a1", &ids(&["m1"])).unwrap();

    assert_eq!(hits(&conn, "zeppelin"), 1);
    assert_eq!(hits(&conn, "zep*"), 1, "prefix query");
    for markup in ["div", "wrapperbox", "style", "class", "color"] {
        assert_eq!(
            hits(&conn, markup),
            0,
            "markup term {markup} must not match"
        );
    }
    let snip: String = conn
        .query_row(
            "SELECT snippet(fts_messages, -1, '[', ']', '...', 8)
             FROM fts_messages WHERE fts_messages MATCH 'zeppelin'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(snip.contains("[zeppelin]"), "snippet highlights: {snip}");
    integrity_ok(&conn);
}

#[test]
fn update_and_delete_keep_the_index_consistent() {
    let conn = test_conn();
    add_message(&conn, "m1", "s1", "text/html", "<p>alpha marker</p>");
    add_message(&conn, "m2", "s2", "text/plain", "beta marker");
    fts_index::index_messages(&conn, "a1", &ids(&["m1", "m2"])).unwrap();
    assert_eq!(hits(&conn, "marker"), 2);

    set_body(&conn, "m1", "text/html", "<p>gamma marker</p>");
    fts_index::index_messages(&conn, "a1", &ids(&["m1"])).unwrap();
    assert_eq!((hits(&conn, "alpha"), hits(&conn, "gamma")), (0, 1));
    integrity_ok(&conn);

    fts_index::remove_message(&conn, "a1", "m2").unwrap();
    assert_eq!((hits(&conn, "beta"), hits(&conn, "marker")), (0, 1));

    fts_index::remove_account(&conn, "a1").unwrap();
    assert_eq!(hits(&conn, "marker"), 0);
    integrity_ok(&conn);
}
