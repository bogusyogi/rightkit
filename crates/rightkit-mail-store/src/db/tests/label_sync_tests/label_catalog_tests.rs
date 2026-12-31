use super::*;
use rightkit_google_apis::gmail::LabelInfo;

#[test]
fn apply_labels_stores_system_and_custom() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    let labels = vec![
        LabelInfo {
            id: "INBOX".into(),
            name: "INBOX".into(),
            label_type: "system".into(),
            color: None,
        },
        LabelInfo {
            id: "Label_42".into(),
            name: "Orders".into(),
            label_type: "user".into(),
            color: None,
        },
    ];
    apply_labels(&conn, "a@x.com", &labels).unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT count(*) FROM labels WHERE account_id='a@x.com'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 2);
    let name: String = conn
        .query_row(
            "SELECT name FROM labels WHERE account_id='a@x.com' AND id='Label_42'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(name, "Orders", "custom label is catalogued, not dropped");
}

#[test]
fn custom_labels_preserved_in_thread_labels() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    let msgs = vec![msg("t1", &["INBOX", "Label_42"], true, 10)];
    apply_messages(&conn, "a@x.com", &msgs).unwrap();
    let has_custom: i64 = conn
        .query_row(
            "SELECT count(*) FROM thread_labels
                 WHERE account_id='a@x.com' AND thread_id='t1' AND label='Label_42'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(has_custom, 1, "custom label preserved on a synced message");
}

#[test]
fn a_snoozed_thread_is_not_counted() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    let msgs = vec![msg("t1", &["INBOX", "UNREAD"], true, 10)];
    apply_messages(&conn, "a@x.com", &msgs).unwrap();
    assert_eq!(unread_counts(&conn).unwrap().total, 1);
    snooze_thread(&conn, "a@x.com", "t1", i64::MAX).unwrap();
    assert_eq!(unread_counts(&conn).unwrap().total, 0);
    assert_eq!(count_threads_with_label(&conn, None, "INBOX").unwrap(), 0);
    snooze_thread(&conn, "a@x.com", "t1", 0).unwrap();
    assert_eq!(unread_counts(&conn).unwrap().total, 1);
    assert_eq!(count_threads_with_label(&conn, None, "INBOX").unwrap(), 1);
}

#[test]
fn the_label_catalog_does_not_count_a_snoozed_thread() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    let labels = vec![LabelInfo {
        id: "INBOX".into(),
        name: "INBOX".into(),
        label_type: "system".into(),
        color: None,
    }];
    apply_labels(&conn, "a@x.com", &labels).unwrap();
    let msgs = vec![msg("t1", &["INBOX", "UNREAD"], true, 10)];
    apply_messages(&conn, "a@x.com", &msgs).unwrap();
    let counts = || {
        let inbox = list_label_catalog(&conn, "a@x.com").unwrap().remove(0);
        (inbox.total, inbox.unread)
    };
    snooze_thread(&conn, "a@x.com", "t1", i64::MAX).unwrap();
    assert_eq!(counts(), (0, 0));
    snooze_thread(&conn, "a@x.com", "t1", 0).unwrap();
    assert_eq!(counts(), (1, 1));
}

#[test]
fn the_primary_count_leaves_the_other_tabs_out() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    let msgs = vec![
        msg("t1", &["INBOX", "UNREAD"], true, 10),
        msg("t2", &["INBOX", "UNREAD", "CATEGORY_PROMOTIONS"], true, 11),
        msg("t3", &["INBOX", "CATEGORY_PERSONAL"], false, 12),
    ];
    apply_messages(&conn, "a@x.com", &msgs).unwrap();
    let counts = unread_counts(&conn).unwrap();
    assert_eq!((counts.total, counts.primary), (2, 1));
}
