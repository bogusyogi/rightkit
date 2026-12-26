use super::*;

// Split out of `accounts_labels.rs` to keep that module under the 400-line
// cap (L7 added the transactional variant here alongside the original).

/// Settings kept once per account, each under `<name>:<account id>`.
const ACCOUNT_SETTINGS: [&str; 12] = [
    "contacts_synced_at",
    "delta_failed_ids",
    "download_all_active",
    "download_all_deleted",
    "download_all_held",
    "download_all_token",
    "full_archive",
    "labels_synced_at",
    "metadata_backfill_done",
    "metadata_backfill_held",
    "metadata_backfill_token",
    "new_mail_mark",
];

/// Once per store: delete the recipient rows of accounts removed before removal did so itself.
/// The rows are derived from `messages`. The test for a missing account and the delete are one
/// write transaction, so an account is either there with its rows or not there at all.
pub(crate) fn drop_orphan_recipients(conn: &Connection) -> Result<(), String> {
    const DONE: &str = "orphan_recipients_dropped";
    if crate::db::get_setting(conn, DONE)?.is_some() {
        return Ok(());
    }
    crate::db::in_txn(conn, || {
        conn.execute(
            "DELETE FROM message_recipients WHERE account_id NOT IN (SELECT id FROM accounts)",
            [],
        )
        .map_err(|e| format!("drop orphan recipients: {e}"))?;
        crate::db::set_setting(conn, DONE, "1")
    })
}

/// Transactional account removal (L7). Runs all the DELETEs plus the
/// removal audit-log row in ONE transaction and propagates every error
/// (`map_err` + `?`) instead of swallowing the four follow-up DELETEs. If
/// any statement after the first fails, the whole transaction rolls back —
/// the account row itself is NOT removed and no partial/orphaned rows are
/// left behind. `conn` needs to be `&mut` because an IMMEDIATE transaction
/// borrows it mutably.
///
/// Order matters: the FTS DELETE has to run BEFORE the `accounts` DELETE
/// because the rowid-join query reads from `messages`, and the FK cascade
/// on `accounts` would delete those rows first, leaving the FTS DELETE
/// running against an empty `messages` set and silently no-op'ing
/// (L15 regression caught by `account_lifecycle_tests::remove_account_tx_*`).
pub fn remove_account_tx(conn: &mut Connection, account_id: &str) -> Result<(), String> {
    let tx = rightkit_db::write_txn(conn).map_err(|e| format!("remove_account tx begin: {e}"))?;
    // 1. fts_messages FIRST (rowid-joined to messages — see comment above).
    crate::db::fts_index::remove_account(&tx, account_id)
        .map_err(|e| format!("delete fts_messages: {e}"))?;
    // 1b. vectors, same reason: keyed by messages.rowid.
    crate::db::semantic::invalidate::clear_account(&tx, account_id)
        .map_err(|e| format!("delete message_vec: {e}"))?;
    // 2. accounts — its FK cascade now clears messages / threads / labels /
    //    sync_state / aliases / drafts in one shot.
    tx.execute("DELETE FROM accounts WHERE id = ?1", [account_id])
        .map_err(|e| format!("delete account: {e}"))?;
    // 2b. the outbox and pending_ops job tables carry no foreign key, so the
    //     account's queued rows go in this same transaction.
    crate::db::job_tables::delete_account_rows(&tx, account_id)?;
    // 2c. locally kept compose drafts are settings rows.
    let drafts = format!("{}{account_id}:", crate::db::COMPOSE_DRAFT_PREFIX);
    for (key, _) in crate::db::list_settings(&tx, &drafts)? {
        crate::db::remove_setting(&tx, &key)?;
    }
    for (key, _) in crate::db::list_settings(&tx, &super::held_reply_key(account_id, ""))? {
        crate::db::remove_setting(&tx, &key)?;
    }
    tx.execute(
        "DELETE FROM message_bodies WHERE account_id = ?1",
        [account_id],
    )
    .map_err(|e| format!("delete message_bodies: {e}"))?;
    tx.execute(
        "DELETE FROM attachments WHERE account_id = ?1",
        [account_id],
    )
    .map_err(|e| format!("delete attachments: {e}"))?;
    tx.execute(
        "DELETE FROM ai_summaries WHERE account_id = ?1",
        [account_id],
    )
    .map_err(|e| format!("delete ai_summaries: {e}"))?;
    // message_recipients has no foreign key either.
    tx.execute(
        "DELETE FROM message_recipients WHERE account_id = ?1",
        [account_id],
    )
    .map_err(|e| format!("delete message_recipients: {e}"))?;
    // Walk cursors and marks: a re-added account starts over, so it fetches the whole
    // archive again and its backfill is not announced as new mail.
    for name in ACCOUNT_SETTINGS {
        crate::db::remove_setting(&tx, &format!("{name}:{account_id}"))?;
    }
    tx.execute(
        "INSERT INTO audit_log(at, kind, account_id, detail) VALUES(?1, 'account', ?2, 'account removed')",
        rightkit_db::rusqlite::params![now_ms(), account_id],
    )
    .map_err(|e| format!("insert removal audit: {e}"))?;
    tx.commit()
        .map_err(|e| format!("remove_account tx commit: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        // The migrations ask the host, whichever test runs first.
        crate::test_host::register();
        crate::db::semantic::vec_ext::ensure_registered();
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .expect("enable fk");
        crate::db::migrations::migrate(&conn).expect("migrate");
        crate::db::ensure_runtime_schema(&conn).expect("ensure runtime schema");
        conn
    }

    fn seed_account(conn: &Connection, email: &str) {
        upsert_account(conn, email).unwrap();
        conn.execute(
            "INSERT INTO messages
               (account_id, id, thread_id, from_addr, from_name, subject,
                snippet, internal_date, label_ids, unread, has_attachments)
             VALUES(?1, 'm1', 't1', 's@x.com', 'S', 'hi', 'snip', 1, '[\"INBOX\"]', 1, 0)",
            [email],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_bodies(account_id, message_id, mime_type, body)
             VALUES(?1, 'm1', 'text/plain', 'body')",
            [email],
        )
        .unwrap();
    }

    /// Seeds one row in every table `remove_account_tx` clears for an account.
    fn seed_full_account(conn: &Connection, email: &str) {
        seed_account(conn, email);
        conn.execute(
            "INSERT INTO attachments(account_id, message_id, attachment_id, filename, mime_type, size)
             VALUES(?1, 'm1', 'att1', 'f.txt', 'text/plain', 10)",
            [email],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message_search(rowid, message_id, account_id, subject, from_text, body)
             SELECT rowid, id, account_id, subject, from_name, 'body' FROM messages
             WHERE account_id = ?1 AND id = 'm1'",
            [email],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO ai_summaries(account_id, thread_id, provider, model, summary, created_at)
             VALUES(?1, 't1', 'p', 'm', 's', 1)",
            [email],
        )
        .unwrap();
    }

    fn count(conn: &Connection, table: &str, column: &str, id: &str) -> i64 {
        conn.query_row(
            &format!("SELECT count(*) FROM {table} WHERE {column} = ?1"),
            [id],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn removal_drops_recipients_and_walk_settings_of_that_account_only() {
        let mut conn = test_conn();
        for id in ["a@x.com", "b@x.com"] {
            seed_account(&conn, id);
            for name in ACCOUNT_SETTINGS {
                crate::db::set_setting(&conn, &format!("{name}:{id}"), "1").unwrap();
            }
        }
        crate::db::recipients::backfill_message_recipients(&conn).unwrap();
        assert!(count(&conn, "message_recipients", "account_id", "a@x.com") > 0);
        remove_account_tx(&mut conn, "a@x.com").unwrap();
        assert_eq!(
            count(&conn, "message_recipients", "account_id", "a@x.com"),
            0
        );
        assert!(count(&conn, "message_recipients", "account_id", "b@x.com") > 0);
        for name in ACCOUNT_SETTINGS {
            let get = |id: &str| crate::db::get_setting(&conn, &format!("{name}:{id}")).unwrap();
            assert_eq!(get("a@x.com"), None, "{name}");
            assert_eq!(get("b@x.com").as_deref(), Some("1"), "{name}");
        }
    }

    #[test]
    fn orphan_recipients_are_dropped_once_and_only_for_missing_accounts() {
        let conn = test_conn();
        seed_account(&conn, "a@x.com");
        crate::db::recipients::backfill_message_recipients(&conn).unwrap();
        let kept = count(&conn, "message_recipients", "account_id", "a@x.com");
        assert!(kept > 0);
        let orphan = || {
            conn.execute(
                "INSERT INTO message_recipients(account_id, message_id, kind, addr_norm)
                 VALUES('gone@x.com', 'm1', 'from', 's@x.com')",
                [],
            )
            .unwrap();
        };
        let left = |id: &str| count(&conn, "message_recipients", "account_id", id);
        orphan();
        drop_orphan_recipients(&conn).unwrap();
        assert_eq!(left("gone@x.com"), 0);
        assert_eq!(left("a@x.com"), kept);
        // The flag is stored, so a later open does not scan again.
        orphan();
        drop_orphan_recipients(&conn).unwrap();
        assert_eq!(left("gone@x.com"), 1);
    }

    /// Every table the removal clears loses the target account's rows in one transaction,
    /// and a sibling account keeps all of its rows.
    #[test]
    fn remove_account_tx_removes_every_table_atomically() {
        let mut conn = test_conn();
        seed_full_account(&conn, "a@x.com");
        seed_full_account(&conn, "b@x.com");

        remove_account_tx(&mut conn, "a@x.com").unwrap();

        for id in ["a@x.com", "b@x.com"] {
            let expected = if id == "a@x.com" { 0 } else { 1 };
            assert_eq!(
                count(&conn, "accounts", "id", id),
                expected,
                "accounts for {id}"
            );
            for table in [
                "messages",
                "message_bodies",
                "attachments",
                "message_search",
                "ai_summaries",
            ] {
                assert_eq!(
                    count(&conn, table, "account_id", id),
                    expected,
                    "{table} rows for {id}"
                );
            }
        }
        let removal_rows: i64 = conn
            .query_row(
                "SELECT count(*) FROM audit_log WHERE kind = 'account' AND account_id = 'a@x.com'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            removal_rows, 1,
            "removal audit row written in the same transaction"
        );
    }

    /// A failure partway through rolls back everything, including the `accounts` DELETE that
    /// ran first. Forced by dropping `ai_summaries` so its DELETE fails after the others ran.
    #[test]
    fn remove_account_tx_rolls_back_on_failure() {
        let mut conn = test_conn();
        seed_full_account(&conn, "a@x.com");
        conn.execute("DROP TABLE ai_summaries", []).unwrap();

        assert!(remove_account_tx(&mut conn, "a@x.com").is_err());
        assert_eq!(count(&conn, "accounts", "id", "a@x.com"), 1);
        assert_eq!(count(&conn, "messages", "account_id", "a@x.com"), 1);
        assert_eq!(count(&conn, "message_bodies", "account_id", "a@x.com"), 1);
    }

    #[test]
    fn remove_account_is_local_and_scoped() {
        let mut conn = test_conn();
        seed_account(&conn, "a@x.com");
        seed_account(&conn, "b@x.com");

        remove_account_tx(&mut conn, "a@x.com").unwrap();

        assert_eq!(count(&conn, "accounts", "id", "a@x.com"), 0);
        assert_eq!(count(&conn, "messages", "account_id", "a@x.com"), 0);
        assert_eq!(count(&conn, "message_bodies", "account_id", "a@x.com"), 0);
        assert_eq!(count(&conn, "accounts", "id", "b@x.com"), 1);
        assert_eq!(count(&conn, "messages", "account_id", "b@x.com"), 1);
        assert_eq!(count(&conn, "message_bodies", "account_id", "b@x.com"), 1);
    }
}
