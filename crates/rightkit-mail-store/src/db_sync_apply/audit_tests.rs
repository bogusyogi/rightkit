// A mailbox change and its audit record are kept or lost together: with an `audit_log` that refuses
// the insert, a sync stores nothing, moves no cursor, and a guarded action is refused.
use super::*;
use crate::safety::{guard, MutationClass};
use rightkit_google_apis::gmail::{DeltaOutcome, LabelInfo, SyncOutcome, SyncResult, SyncWork};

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
        throttled_ids: vec![],
    })
}

fn refuse_audit(conn: &Connection) {
    conn.execute_batch(
        "CREATE TRIGGER refuse_audit BEFORE INSERT ON audit_log
         BEGIN SELECT RAISE(ABORT, 'audit refused'); END;",
    )
    .unwrap();
}

fn refuse_labels(conn: &Connection) {
    conn.execute_batch(
        "CREATE TRIGGER refuse_labels BEFORE INSERT ON labels
         BEGIN SELECT RAISE(ABORT, 'labels refused'); END;",
    )
    .unwrap();
}

fn refuse_cursor(conn: &Connection) {
    conn.execute_batch(
        "CREATE TRIGGER refuse_cursor BEFORE UPDATE ON sync_state
         BEGIN SELECT RAISE(ABORT, 'cursor refused'); END;",
    )
    .unwrap();
}

fn full_work(msgs: &[&str], labels: &[(&str, &str)], cursor: Option<&str>) -> SyncWork {
    SyncWork::Full(SyncResult {
        outcome: SyncOutcome {
            messages: msgs.iter().map(|id| message(id)).collect(),
            skipped: Vec::new(),
        },
        labels: labels
            .iter()
            .map(|(id, kind)| LabelInfo {
                id: (*id).to_string(),
                name: (*id).to_string(),
                label_type: (*kind).to_string(),
                color: None,
            })
            .collect(),
        history_id: cursor.map(str::to_string),
    })
}

fn sync_audit_count(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM audit_log WHERE account_id = ?1 AND kind = 'sync'",
        [A],
        |r| r.get(0),
    )
    .unwrap()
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

#[test]
fn a_full_sync_whose_label_upsert_fails_rolls_back_and_retries_cleanly() {
    let conn = store();
    apply_sync_work(
        &conn,
        A,
        full_work(&["m1"], &[("Label_1", "user")], Some("2")),
    )
    .unwrap();
    assert_eq!(sync_audit_count(&conn), 1);

    refuse_labels(&conn);
    let work = full_work(&["m2"], &[("Label_2", "user")], Some("3"));
    let error = apply_sync_work(&conn, A, work).unwrap_err();
    assert!(error.contains("labels refused"), "{error}");
    assert_eq!(ids(&conn, "messages"), ["m1"]);
    assert_eq!(ids(&conn, "labels"), ["Label_1"]);
    assert_eq!(get_history_id(&conn, A).unwrap().as_deref(), Some("2"));
    assert_eq!(sync_audit_count(&conn), 1);

    conn.execute_batch("DROP TRIGGER refuse_labels").unwrap();
    apply_sync_work(
        &conn,
        A,
        full_work(&["m2"], &[("Label_2", "user")], Some("3")),
    )
    .unwrap();
    assert_eq!(ids(&conn, "messages"), ["m1", "m2"]);
    assert_eq!(ids(&conn, "labels"), ["Label_2"]);
    assert_eq!(get_history_id(&conn, A).unwrap().as_deref(), Some("3"));
    assert_eq!(sync_audit_count(&conn), 2);
}

#[test]
fn a_sync_whose_cursor_update_fails_rolls_back_and_retries_cleanly() {
    let conn = store();
    apply_sync_work(&conn, A, delta(&["m1"], &[], "2")).unwrap();
    assert_eq!(sync_audit_count(&conn), 1);

    // Delta sync cursor failure rolls back messages, threads, audit log and cursor.
    refuse_cursor(&conn);
    let delta_err = apply_sync_work(&conn, A, delta(&["m2"], &["m1"], "3")).unwrap_err();
    assert!(delta_err.contains("cursor refused"), "{delta_err}");
    assert_eq!(ids(&conn, "messages"), ["m1"]);
    assert_eq!(ids(&conn, "threads"), ["t-m1"]);
    assert_eq!(get_history_id(&conn, A).unwrap().as_deref(), Some("2"));
    assert_eq!(sync_audit_count(&conn), 1);

    conn.execute_batch("DROP TRIGGER refuse_cursor").unwrap();
    apply_sync_work(&conn, A, delta(&["m2"], &["m1"], "3")).unwrap();
    assert_eq!(ids(&conn, "messages"), ["m2"]);
    assert_eq!(get_history_id(&conn, A).unwrap().as_deref(), Some("3"));
    assert_eq!(sync_audit_count(&conn), 2);

    // Full sync cursor failure rolls back labels, messages, audit log and cursor.
    refuse_cursor(&conn);
    let full_err = apply_sync_work(
        &conn,
        A,
        full_work(&["m3"], &[("Label_3", "user")], Some("4")),
    )
    .unwrap_err();
    assert!(full_err.contains("cursor refused"), "{full_err}");
    assert_eq!(ids(&conn, "messages"), ["m2"]);
    assert!(ids(&conn, "labels").is_empty());
    assert_eq!(get_history_id(&conn, A).unwrap().as_deref(), Some("3"));
    assert_eq!(sync_audit_count(&conn), 2);

    conn.execute_batch("DROP TRIGGER refuse_cursor").unwrap();
    apply_sync_work(
        &conn,
        A,
        full_work(&["m3"], &[("Label_3", "user")], Some("4")),
    )
    .unwrap();
    assert_eq!(ids(&conn, "messages"), ["m2", "m3"]);
    assert_eq!(ids(&conn, "labels"), ["Label_3"]);
    assert_eq!(get_history_id(&conn, A).unwrap().as_deref(), Some("4"));
    assert_eq!(sync_audit_count(&conn), 3);
}
