use super::*;

// One-time heal: the first runtime-schema pass clears the sync cursor so the
// next sync is a full pass; a cursor written afterwards survives later opens.
#[test]
fn ensure_runtime_schema_resets_cursor_once() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    migrate(&conn).unwrap();
    conn.execute(
        "INSERT INTO accounts(id, display_name, color, created_at) VALUES('a@x.com','a','#fff',1)",
        [],
    )
    .unwrap();
    conn.execute("INSERT INTO sync_state(account_id) VALUES('a@x.com')", [])
        .unwrap();
    set_history_id(&conn, "a@x.com", "100").unwrap();

    ensure_runtime_schema(&conn).unwrap();
    assert_eq!(
        get_history_id(&conn, "a@x.com").unwrap(),
        None,
        "stale cursor cleared once"
    );

    set_history_id(&conn, "a@x.com", "200").unwrap();
    ensure_runtime_schema(&conn).unwrap();
    assert_eq!(
        get_history_id(&conn, "a@x.com").unwrap(),
        Some("200".into()),
        "heal is one-time; later cursors are not wiped"
    );
}

#[test]
fn contacts_cache_local_search() {
    let mut conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    assert!(!has_cached_contacts(&conn, "a@x.com").unwrap());

    cache_contacts(
        &mut conn,
        "a@x.com",
        &[
            CachedContact {
                name: "Alice Smith".into(),
                email: "alice@example.com".into(),
                photo_url: String::new(),
            },
            CachedContact {
                name: "Bob Jones".into(),
                email: "BOB@example.com".into(),
                photo_url: String::new(),
            },
            CachedContact {
                name: "Carol".into(),
                email: "".into(),
                photo_url: String::new(),
            },
        ],
    )
    .unwrap();
    assert!(has_cached_contacts(&conn, "a@x.com").unwrap());

    let hits = search_contacts_local(&conn, "a@x.com", "ali", 12).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].email, "alice@example.com");

    // Emails are stored lowercased.
    let hits = search_contacts_local(&conn, "a@x.com", "bob@", 12).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].email, "bob@example.com");

    // The contact with an empty email was skipped.
    assert!(search_contacts_local(&conn, "a@x.com", "carol", 12)
        .unwrap()
        .is_empty());

    // Refresh replaces the whole set for the account.
    cache_contacts(
        &mut conn,
        "a@x.com",
        &[CachedContact {
            name: "Dave".into(),
            email: "dave@example.com".into(),
            photo_url: String::new(),
        }],
    )
    .unwrap();
    assert!(search_contacts_local(&conn, "a@x.com", "ali", 12)
        .unwrap()
        .is_empty());
    assert_eq!(
        search_contacts_local(&conn, "a@x.com", "dave", 12)
            .unwrap()
            .len(),
        1
    );

    // An empty query returns nothing.
    assert!(search_contacts_local(&conn, "a@x.com", "  ", 12)
        .unwrap()
        .is_empty());
}
