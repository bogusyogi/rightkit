// A mailbox change and its audit record are kept or lost together: with an `audit_log` that refuses
// the insert, a sync stores nothing, moves no cursor, and a guarded action is refused.
use super::*;
use crate::safety::{guard, MutationClass};
use rightkit_google_apis::gmail::{DeltaOutcome, SyncWork};

const A: &str = "a@example.com";

fn store() -> Connection {
    crate::test_host::register();
    crate::db::semantic::vec_ext::ensure_registered();
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::migrate(&conn).unwrap();
    crate::db::ensure_runtime_schema(&conn).unwrap();
    upsert_account(&conn, A).unwrap();
    set_history_id(&conn, A, "1").unwrap();
    conn
}

fn message(id: &str) -> FetchedMessage {
    FetchedMessage {
        id: id.into(),
        thread_id: format!("t-{id}"),
        from_name: "S".into(),
        from_addr: "s@example.com".into(),
        to_addrs: A.into(),
        cc_addrs: String::new(),
        reply_to: None,
        list_unsubscribe: None,
        auth_results: None,
        subject: "Quarterly".into(),
        snippet: String::new(),
        internal_date: 1_000,
        unread: true,
        label_ids: vec!["INBOX".into()],
        body_plain: None,
        body_html: None,
        has_attachments: false,
        attachments: vec![],
        size_estimate: None,
        rfc822_message_id: None,
    }
}

fn delta(changed: &[&str], deleted: &[&str], cursor: &str) -> SyncWork {
    SyncWork::Delta(DeltaOutcome {
        changed: changed.iter().map(|id| message(id)).collect(),
        deleted: deleted.iter().map(|id| id.to_string()).collect(),
        new_history_id: Some(cursor.into()),
        latest_history_id: Some(cursor.into()),
        stale: false,
        failed: 0,
        failed_ids: vec![],
    })
}

fn refuse_audit(conn: &Connection) {
    conn.execute_batch(
        "CREATE TRIGGER refuse_audit BEFORE INSERT ON audit_log
         BEGIN SELECT RAISE(ABORT, 'audit refused'); END;",
    )
    .unwrap();
}

fn ids(conn: &Connection, table: &str) -> Vec<String> {
    let mut rows = conn
        .prepare(&format!("SELECT id FROM {table} ORDER BY id"))
        .unwrap();
    let ids = rows.query_map([], |r| r.get(0)).unwrap();
    ids.map(Result::unwrap).collect()
}

#[test]
fn a_sync_that_cannot_be_recorded_leaves_the_mailbox_unchanged() {
    let conn = store();
    apply_sync_work(&conn, A, delta(&["m1"], &[], "2")).unwrap();
    refuse_audit(&conn);

    let error = apply_sync_work(&conn, A, delta(&["m2"], &["m1"], "3")).unwrap_err();

    assert!(error.contains("audit refused"), "{error}");
    assert_eq!(ids(&conn, "messages"), ["m1"]);
    assert_eq!(ids(&conn, "threads"), ["t-m1"]);
    assert_eq!(get_history_id(&conn, A).unwrap().as_deref(), Some("2"));

    // The same result is stored once the record can be written.
    conn.execute_batch("DROP TRIGGER refuse_audit").unwrap();
    apply_sync_work(&conn, A, delta(&["m2"], &["m1"], "3")).unwrap();
    assert_eq!(ids(&conn, "messages"), ["m2"]);
    assert_eq!(get_history_id(&conn, A).unwrap().as_deref(), Some("3"));
}

#[test]
fn an_action_that_cannot_be_recorded_is_refused() {
    let conn = store();
    guard(&conn, MutationClass::ReversibleMutation, "trash", Some(A)).unwrap();
    refuse_audit(&conn);
    let refused = guard(&conn, MutationClass::ReversibleMutation, "trash", Some(A));
    assert!(refused.unwrap_err().contains("audit refused"));
}
