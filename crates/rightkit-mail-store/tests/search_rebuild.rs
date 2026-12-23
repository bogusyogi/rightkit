//! A populated mailbox upgraded from v14 has its search index rebuilt by the
//! driver (bogusyogi/rightkit#1515).

use rightkit_db::rusqlite::Connection;
use rightkit_mail_store::db::{start_search_rebuild, SearchRebuildEvent};
use rightkit_mail_store::{db::fts_index::migrate_v15, db_schema::SCHEMA_V9};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn driver_finishes_the_rebuild_of_a_populated_v14_mailbox() {
    // More rows than one batch, so the driver has to loop.
    let messages = 120;
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE messages (id TEXT, account_id TEXT, subject TEXT, from_name TEXT,
           from_addr TEXT, snippet TEXT);
         CREATE TABLE message_bodies (account_id TEXT, message_id TEXT, mime_type TEXT, body TEXT);",
    )
    .unwrap();
    for i in 0..messages {
        conn.execute(
            "INSERT INTO messages VALUES (?1, 'a', 'quarterly', 'n', 'n@example.com', 's')",
            [format!("m{i}")],
        )
        .unwrap();
    }
    conn.execute_batch(SCHEMA_V9).unwrap();
    migrate_v15(&conn).unwrap();
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM fts_rebuild_state"), 1);

    let conn = Arc::new(Mutex::new(conn));
    let writer = Arc::clone(&conn);
    let (tx, rx) = mpsc::channel();
    start_search_rebuild(
        move |step| {
            step(&writer.lock().unwrap());
            Ok(())
        },
        move |event| {
            let _ = tx.send(event);
        },
    )
    .unwrap();
    loop {
        match rx.recv_timeout(Duration::from_secs(30)).unwrap() {
            SearchRebuildEvent::Finished => break,
            SearchRebuildEvent::Indexed(_) => {}
            other => panic!("rebuild failed: {other:?}"),
        }
    }

    let conn = conn.lock().unwrap();
    let hits = "SELECT COUNT(*) FROM fts_messages WHERE fts_messages MATCH 'quarterly'";
    assert_eq!(count(&conn, hits), messages);
    let leftovers = "SELECT COUNT(*) FROM sqlite_master
        WHERE name IN ('fts_messages_next', 'fts_messages_old')";
    assert_eq!(count(&conn, leftovers), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM fts_rebuild_state"), 0);
}
