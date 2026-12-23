use super::*;
use rightkit_google_apis::gmail::FetchedAttachment;

#[test]
fn search_has_attachment_is_scoped_by_account() {
    let conn = test_conn();
    upsert_account(&conn, "a@x.com").unwrap();
    upsert_account(&conn, "b@x.com").unwrap();
    // The same thread id exists in both accounts. Only account a has an
    // attachment, so the attachment filter must not leak across accounts.
    let mut a = msg("same", &["INBOX"], false, 10);
    a.id = "a-msg".into();
    a.has_attachments = true;
    a.attachments = vec![FetchedAttachment {
        attachment_id: "att-a".into(),
        filename: "invoice.pdf".into(),
        mime_type: "application/pdf".into(),
        size: 1024,
        content_id: None,
    }];
    let mut b = msg("same", &["INBOX"], false, 10);
    b.id = "b-msg".into();
    apply_messages(&conn, "a@x.com", &[a]).unwrap();
    apply_messages(&conn, "b@x.com", &[b]).unwrap();

    let in_a =
        search_threads_scoped(&conn, "has:attachment", Some("a@x.com"), None, None).unwrap();
    assert!(
        in_a.iter().any(|t| t.thread_id == "same"),
        "a@x.com has the attachment"
    );
    let in_b =
        search_threads_scoped(&conn, "has:attachment", Some("b@x.com"), None, None).unwrap();
    assert!(
        !in_b.iter().any(|t| t.thread_id == "same"),
        "b@x.com has no attachment, no leak"
    );
}
