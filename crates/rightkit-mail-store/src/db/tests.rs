use super::migrations::migrate;
use super::*;
use rightkit_google_apis::gmail::FetchedMessage;

// In-memory and unencrypted (SQLCipher with no key behaves as plain SQLite),
// so tests need neither a key file nor the OS credential store. Mirrors the
// real open path: `migrate` then `ensure_runtime_schema`.
pub fn test_conn() -> Connection {
    semantic::vec_ext::ensure_registered();
    let conn = Connection::open_in_memory().expect("open in-memory db");
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .expect("enable fk");
    migrate(&conn).expect("migrate");
    ensure_runtime_schema(&conn).expect("ensure runtime schema");
    conn
}

fn msg(thread: &str, labels: &[&str], unread: bool, date: i64) -> FetchedMessage {
    FetchedMessage {
        id: format!("{thread}-{date}"),
        thread_id: thread.to_string(),
        from_name: "S".into(),
        from_addr: "s@x.com".into(),
        to_addrs: "me@x.com".into(),
        cc_addrs: String::new(),
        reply_to: None,
        list_unsubscribe: None,
        auth_results: None,
        subject: "subj".into(),
        snippet: "snip".into(),
        internal_date: date,
        unread,
        label_ids: labels.iter().map(|s| s.to_string()).collect(),
        body_plain: Some("body".into()),
        body_html: None,
        has_attachments: false,
        attachments: Vec::new(),
        size_estimate: None,
        rfc822_message_id: None,
    }
}

mod apply_messages_incremental_tests;
mod checkpoint_cadence_tests;
mod fts_external_tests;
mod label_sync_tests;
mod metadata_contact_tests;
mod search_data_layer_tests;
