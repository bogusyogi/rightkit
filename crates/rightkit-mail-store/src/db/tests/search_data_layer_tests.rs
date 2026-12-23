//! Search data layer: normalized recipients, scoped FTS candidates and contact
//! prefix search.

use super::*;

fn ids(conn: &Connection, q: &str) -> Vec<String> {
    search_threads_scoped(conn, q, None, None, None)
        .unwrap()
        .into_iter()
        .map(|t| t.thread_id)
        .collect()
}

#[test]
fn to_cc_bcc_from_operators_match_exact_prefix_and_domain() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();

    let mut m1 = msg("t1", &["INBOX"], false, 10);
    m1.from_addr = "alice@example.com".into();
    m1.from_name = "Alice Anderson".into();
    m1.to_addrs = "Bob Jones <bob@example.com>, carol@other.org".into();
    m1.cc_addrs = "dave@example.com".into();

    let mut m2 = msg("t2", &["INBOX"], false, 20);
    m2.from_addr = "erin@example.com".into();
    m2.from_name = "Erin".into();
    m2.to_addrs = "frank@somewhere.net".into();

    apply_messages(&conn, "a@x.com", &[m1, m2]).unwrap();
    // bcc is not in FetchedMessage; seed the recipient row directly.
    conn.execute(
        "INSERT INTO message_recipients(account_id, message_id, kind, addr_norm, name_norm)
         VALUES('a@x.com', 't1-10', 'bcc', 'gary@example.com', 'gary')",
        [],
    )
    .unwrap();

    assert_eq!(
        ids(&conn, "to:bob@example.com"),
        vec!["t1"],
        "to: exact address"
    );
    assert_eq!(ids(&conn, "to:bob"), vec!["t1"], "to: prefix on local-part");
    assert_eq!(
        ids(&conn, "from:alice"),
        vec!["t1"],
        "from: prefix matches sender name"
    );
    assert_eq!(
        ids(&conn, "from:anderson"),
        Vec::<String>::new(),
        "from: prefix does not match mid-word"
    );
    assert_eq!(ids(&conn, "cc:dave"), vec!["t1"], "cc: prefix");
    assert_eq!(
        ids(&conn, "bcc:gary@example.com"),
        vec!["t1"],
        "bcc: exact address"
    );
    let mut domain_hits = ids(&conn, "to:@example.com");
    domain_hits.sort();
    assert_eq!(
        domain_hits,
        vec!["t1"],
        "to:@domain matches every example.com recipient"
    );
    assert_eq!(
        ids(&conn, "to:@somewhere.net"),
        vec!["t2"],
        "to:@domain scopes to the right thread"
    );
    assert_eq!(
        ids(&conn, "to:nobody"),
        Vec::<String>::new(),
        "to: miss returns empty"
    );

    assert_eq!(
        ids(&conn, "in:inbox -to:bob"),
        vec!["t2"],
        "-to: excludes the thread"
    );
    assert_eq!(
        ids(&conn, "in:inbox -cc:dave"),
        vec!["t2"],
        "-cc: excludes the thread"
    );
    assert_eq!(
        ids(&conn, "in:inbox -bcc:gary"),
        vec!["t2"],
        "-bcc: excludes the thread"
    );
    assert_eq!(
        ids(&conn, "in:inbox -from:alice"),
        vec!["t2"],
        "-from: excludes the thread"
    );
}

#[test]
fn recipient_operators_survive_display_name_with_comma() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    let mut m1 = msg("t1", &["INBOX"], false, 10);
    m1.to_addrs = "\"Doe, Jane\" <jane@x.com>, plain@x.com".into();
    apply_messages(&conn, "a@x.com", &[m1]).unwrap();

    assert_eq!(ids(&conn, "to:jane@x.com"), vec!["t1"]);
    assert_eq!(ids(&conn, "to:plain@x.com"), vec!["t1"]);
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM message_recipients
             WHERE account_id='a@x.com' AND message_id='t1-10' AND kind='to'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        n, 2,
        "exactly two recipients parsed out of the comma-name pair"
    );
}

// An upgrade from v10 with messages already on disk backfills
// message_recipients from the header-string columns.
#[test]
fn backfill_populates_message_recipients_from_existing_header_columns() {
    let conn = Connection::open_in_memory().expect("open v10 db");
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    conn.execute_batch(crate::db_schema::SCHEMA_V1).unwrap();
    conn.execute_batch(crate::db_schema::SCHEMA_V2).unwrap();
    conn.execute_batch(crate::db_schema::SCHEMA_V3).unwrap();
    conn.execute_batch(crate::db_schema::SCHEMA_V4).unwrap();
    conn.execute_batch(crate::db_schema::SCHEMA_V5).unwrap();
    conn.execute_batch(crate::db_schema::SCHEMA_V6).unwrap();
    add_column_if_missing_test_shim(&conn);
    conn.execute_batch(crate::db_schema::SCHEMA_V7).unwrap();
    conn.execute_batch(crate::db_schema::SCHEMA_V8).unwrap();
    conn.execute_batch(crate::db_schema::SCHEMA_V9).unwrap();
    conn.execute_batch(crate::db_schema::SCHEMA_V10).unwrap();
    conn.execute_batch("PRAGMA user_version = 10;").unwrap();

    conn.execute(
        "INSERT INTO accounts(id, display_name, created_at) VALUES('a@x.com','A',0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages
           (account_id, id, thread_id, from_addr, from_name, to_addrs, cc_addrs, bcc_addrs,
            subject, snippet, internal_date, label_ids, unread, has_attachments)
         VALUES('a@x.com','m1','t1','alice@x.com','Alice',
                'bob@x.com, carol@x.com','dave@x.com',NULL,
                'hi','snip',10,'[\"INBOX\"]',0,0)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages
           (account_id, id, thread_id, from_addr, from_name, to_addrs, cc_addrs, bcc_addrs,
            subject, snippet, internal_date, label_ids, unread, has_attachments)
         VALUES('a@x.com','m2','t2','erin@x.com','Erin',
                NULL,NULL,NULL,
                'yo','snip',20,'[\"INBOX\"]',0,0)",
        [],
    )
    .unwrap();

    let table_exists: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'message_recipients'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        table_exists, 0,
        "message_recipients must not exist before the migration"
    );

    migrate(&conn).expect("migrate v10 -> latest");
    let uv: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(uv, SCHEMA_VERSION);

    // m1: from(1) + to(2) + cc(1) = 4 rows. m2: from(1) = 1 row. Total 5.
    let total: i64 = conn
        .query_row("SELECT COUNT(*) FROM message_recipients", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        total, 5,
        "backfill count must match parsed to+cc+bcc+from recipients"
    );

    let m1_to: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT addr_norm FROM message_recipients
                 WHERE account_id='a@x.com' AND message_id='m1' AND kind='to' ORDER BY addr_norm",
            )
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        m1_to,
        vec!["bob@x.com".to_string(), "carol@x.com".to_string()]
    );
}

/// v6->v7 needs threads.important before SCHEMA_V7's index references it,
/// mirroring migrate()'s own `current < 7` branch.
fn add_column_if_missing_test_shim(conn: &Connection) {
    conn.execute_batch("ALTER TABLE threads ADD COLUMN important INTEGER NOT NULL DEFAULT 0;")
        .unwrap();
}

#[test]
fn backfill_is_idempotent_on_a_second_migrate_call() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    let mut m1 = msg("t1", &["INBOX"], false, 10);
    m1.to_addrs = "bob@x.com".into();
    apply_messages(&conn, "a@x.com", &[m1]).unwrap();

    let before: i64 = conn
        .query_row("SELECT COUNT(*) FROM message_recipients", [], |r| r.get(0))
        .unwrap();
    migrate(&conn).expect("second migrate is a no-op");
    let after: i64 = conn
        .query_row("SELECT COUNT(*) FROM message_recipients", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        before, after,
        "second migrate must not duplicate or touch rows"
    );
}

#[test]
fn fts_candidate_path_still_applies_account_and_label_scope() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    upsert_account(&conn, "b@x.com").unwrap();
    let mut a1 = msg("shared", &["INBOX"], false, 10);
    a1.subject = "needle in account a".into();
    let mut b1 = msg("shared", &["INBOX"], false, 10);
    b1.id = "b-msg".into();
    b1.subject = "needle in account b".into();
    apply_search_messages(&conn, "a@x.com", &[a1]).unwrap();
    apply_search_messages(&conn, "b@x.com", &[b1]).unwrap();

    let a_only = search_threads_scoped(&conn, "needle", Some("a@x.com"), None, None).unwrap();
    assert_eq!(a_only.len(), 1);
    assert_eq!(a_only[0].account_id, "a@x.com");

    let all = search_threads_scoped(&conn, "needle", None, None, None).unwrap();
    assert_eq!(
        all.len(),
        2,
        "unscoped candidate search covers both accounts"
    );
}

// Contact search is prefix-based: a mid-string substring is intentionally not
// matched.
#[test]
fn contact_prefix_search_no_longer_matches_pure_mid_string_substring() {
    let mut conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    cache_contacts(
        &mut conn,
        "a@x.com",
        &[CachedContact {
            name: "Alice Smith".into(),
            email: "alice@example.com".into(),
            photo_url: String::new(),
        }],
    )
    .unwrap();
    assert!(
        search_contacts_local(&conn, "a@x.com", "mith", 12)
            .unwrap()
            .is_empty(),
        "mid-string substring is intentionally not matched"
    );
}
