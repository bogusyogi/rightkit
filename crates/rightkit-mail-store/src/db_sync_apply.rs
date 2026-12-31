#[cfg(test)]
#[path = "db_sync_apply/audit_tests.rs"]
mod audit_tests;
#[path = "db_sync_apply/chunked.rs"]
mod chunked;
#[path = "db_sync_apply/health.rs"]
mod health;
use super::*;
pub use chunked::*;
pub use health::*;
fn collect_thread_ids_for_messages(
    conn: &Connection,
    account_id: &str,
    ids: &[String],
) -> Result<HashSet<String>, String> {
    let mut out = HashSet::new();
    for id in ids {
        let thread_id: Option<String> = conn
            .query_row(
                "SELECT thread_id FROM messages WHERE account_id = ?1 AND id = ?2",
                params![account_id, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("collect thread id: {e}"))?;
        if let Some(thread_id) = thread_id {
            out.insert(thread_id);
        }
    }
    Ok(out)
}
fn rebuild_threads_for_ids(
    conn: &Connection,
    account_id: &str,
    thread_ids: &HashSet<String>,
) -> Result<(), String> {
    for thread_id in thread_ids {
        conn.execute(
            "DELETE FROM threads WHERE account_id = ?1 AND id = ?2",
            params![account_id, thread_id],
        )
        .map_err(|e| format!("clear thread: {e}"))?;
        conn.execute(
            "INSERT INTO threads
               (account_id, id, subject, snippet, unread, starred,
                last_message_at, message_count)
             SELECT m.account_id, m.thread_id,
               (SELECT subject FROM messages
                  WHERE account_id = m.account_id AND thread_id = m.thread_id
                  ORDER BY internal_date DESC LIMIT 1),
               (SELECT snippet FROM messages
                  WHERE account_id = m.account_id AND thread_id = m.thread_id
                  ORDER BY internal_date DESC LIMIT 1),
               MAX(m.unread), 0, MAX(m.internal_date), COUNT(*)
             FROM messages m
             WHERE m.account_id = ?1 AND m.thread_id = ?2
             GROUP BY m.thread_id",
            params![account_id, thread_id],
        )
        .map_err(|e| format!("insert thread: {e}"))?;
        conn.execute(
            "DELETE FROM thread_labels WHERE account_id = ?1 AND thread_id = ?2",
            params![account_id, thread_id],
        )
        .map_err(|e| format!("clear thread labels: {e}"))?;
        conn.execute(
            "INSERT OR IGNORE INTO thread_labels(account_id, thread_id, label)
             SELECT m.account_id, m.thread_id, je.value
             FROM messages m, json_each(m.label_ids) je
             WHERE m.account_id = ?1 AND m.thread_id = ?2 AND m.label_ids IS NOT NULL",
            params![account_id, thread_id],
        )
        .map_err(|e| format!("insert thread labels: {e}"))?;
        // Starred + important flags are derived from thread_labels, so they
        // must be re-evaluated after the label rebuild (L15: important was
        // previously missing here — `apply_messages` used the full
        // `rebuild_rollups` which updated it, so the incremental path needs to
        // match or the `important` column drifts stale).
        conn.execute(
            "UPDATE threads SET starred = EXISTS(
               SELECT 1 FROM thread_labels tl
               WHERE tl.account_id = threads.account_id AND tl.thread_id = threads.id
                 AND tl.label = 'STARRED')
             WHERE account_id = ?1 AND id = ?2",
            params![account_id, thread_id],
        )
        .map_err(|e| format!("update starred: {e}"))?;
        conn.execute(
            "UPDATE threads SET important = EXISTS(
               SELECT 1 FROM thread_labels tl
               WHERE tl.account_id = threads.account_id AND tl.thread_id = threads.id
                 AND tl.label = 'IMPORTANT')
             WHERE account_id = ?1 AND id = ?2",
            params![account_id, thread_id],
        )
        .map_err(|e| format!("update important: {e}"))?;
    }
    Ok(())
}
// INVARIANT (schema v9, kept by v15): every fts_messages row is keyed `rowid = messages.rowid`
// for its message. This is what makes the per-message delete below an O(log n)
// rowid lookup. FTS5 cannot index WHERE-equality on its own columns (message_id/
// account_id are UNINDEXED and even indexed columns only accelerate MATCH), so
// the old `DELETE ... WHERE account_id=? AND message_id=?` form was a full scan
// of every email body per message — ~60 s per 25-message sync batch on a 2 GB
// mailbox, all inside the global connection lock (the 2026-07-03 "app hangs
// during download-all" bug). Safe because `upsert_messages` uses ON CONFLICT DO
// UPDATE (rowid preserved) and nothing in the codebase runs VACUUM (which could
// renumber messages.rowid — if VACUUM is ever introduced, rebuild fts_messages
// with the SCHEMA_V9 SQL afterwards).
fn rebuild_fts_for_message_ids(
    conn: &Connection,
    account_id: &str,
    message_ids: &[String],
) -> Result<(), String> {
    use crate::db::semantic::invalidate;
    let before = invalidate::text_fingerprints(conn, account_id, message_ids)?;
    crate::db::fts_index::index_messages(conn, account_id, message_ids)?;
    // Only a changed subject/body (or a new message) drops its vector; a
    // re-fetch that changed labels, read or star state keeps it.
    invalidate::invalidate_changed(conn, account_id, message_ids, &before)
}
/// Local archive progress: (total messages mirrored, messages that have a body).
pub fn archive_counts(conn: &Connection, account_id: &str) -> Result<(i64, i64), String> {
    let total: i64 = conn
        .query_row(
            "SELECT count(*) FROM messages WHERE account_id = ?1",
            [account_id],
            |r| r.get(0),
        )
        .map_err(|e| format!("count messages: {e}"))?;
    let with_body: i64 = conn
        .query_row(
            "SELECT count(DISTINCT message_id) FROM message_bodies WHERE account_id = ?1",
            [account_id],
            |r| r.get(0),
        )
        .map_err(|e| format!("count bodies: {e}"))?;
    Ok((total, with_body))
}
pub fn apply_messages(
    conn: &Connection,
    account_id: &str,
    msgs: &[FetchedMessage],
) -> Result<usize, String> {
    in_txn(conn, || store_messages(conn, account_id, msgs))
}
/// [`apply_messages`] inside the caller's transaction.
fn store_messages(
    conn: &Connection,
    account_id: &str,
    msgs: &[FetchedMessage],
) -> Result<usize, String> {
    if msgs.is_empty() {
        return Ok(0);
    }
    // L15: incremental rebuild. The old `rebuild_rollups` walked EVERY thread
    // and EVERY FTS row for the account — O(mailbox) inside the writer mutex,
    // which is the path the 2026-07-03 "Not Responding" audit flagged as
    // secondary suspect #1. Sync delivers 25-message batches; we only need to
    // touch the threads those messages belong to. This mirrors
    // `apply_search_messages` and `apply_delta`, both of which already use
    // the per-thread / per-message incremental helpers.
    //
    // Legitimate full-rebuild callers (post download-all body refresh, FTS
    // repair) still go through `rebuild_all_rollups` → `rebuild_rollups`,
    // which is now instrumented with per-segment timings.
    upsert_messages(conn, account_id, msgs)?;
    let mut thread_ids: HashSet<String> = HashSet::with_capacity(msgs.len());
    let mut message_ids: Vec<String> = Vec::with_capacity(msgs.len());
    for m in msgs {
        thread_ids.insert(m.thread_id.clone());
        message_ids.push(m.id.clone());
    }
    rebuild_threads_for_ids(conn, account_id, &thread_ids)?;
    rebuild_fts_for_message_ids(conn, account_id, &message_ids)?;
    Ok(msgs.len())
}
pub fn apply_search_messages(
    conn: &Connection,
    account_id: &str,
    msgs: &[FetchedMessage],
) -> Result<usize, String> {
    if msgs.is_empty() {
        return Ok(0);
    }
    in_txn(conn, || {
        upsert_messages(conn, account_id, msgs)?;
        let mut thread_ids: HashSet<String> = HashSet::new();
        let mut message_ids: Vec<String> = Vec::new();
        for m in msgs {
            thread_ids.insert(m.thread_id.clone());
            message_ids.push(m.id.clone());
        }
        rebuild_threads_for_ids(conn, account_id, &thread_ids)?;
        rebuild_fts_for_message_ids(conn, account_id, &message_ids)?;
        Ok(())
    })?;
    Ok(msgs.len())
}
pub fn apply_delta(
    conn: &Connection,
    account_id: &str,
    changed: &[FetchedMessage],
    deleted: &[String],
) -> Result<(usize, usize), String> {
    in_txn(conn, || store_delta(conn, account_id, changed, deleted))
}
/// [`apply_delta`] inside the caller's transaction.
fn store_delta(
    conn: &Connection,
    account_id: &str,
    changed: &[FetchedMessage],
    deleted: &[String],
) -> Result<(usize, usize), String> {
    let mut thread_ids = collect_thread_ids_for_messages(conn, account_id, deleted)?;
    let changed_message_ids: Vec<String> = changed.iter().map(|m| m.id.clone()).collect();
    for m in changed {
        thread_ids.insert(m.thread_id.clone());
    }
    delete_message_rows(conn, account_id, deleted)?;
    note_download_deleted(conn, account_id, deleted)?;
    upsert_messages(conn, account_id, changed)?;
    rebuild_threads_for_ids(conn, account_id, &thread_ids)?;
    rebuild_fts_for_message_ids(conn, account_id, &changed_message_ids)?;
    Ok((changed.len(), deleted.len()))
}
fn download_deleted_key(account_id: &str) -> String {
    format!("download_all_deleted:{account_id}")
}
/// While download-all runs beside sync, remember what sync deleted, so a page fetched before the
/// deletion does not store the message again.
fn note_download_deleted(
    conn: &Connection,
    account_id: &str,
    deleted: &[String],
) -> Result<(), String> {
    let active = get_setting(conn, &format!("download_all_active:{account_id}"))?;
    if deleted.is_empty() || active.as_deref() != Some("1") {
        return Ok(());
    }
    let mut ids = download_deleted(conn, account_id)?;
    ids.extend(deleted.iter().cloned());
    let raw = serde_json::to_string(&ids).map_err(|e| format!("download deleted ids: {e}"))?;
    set_setting(conn, &download_deleted_key(account_id), &raw)
}
/// Start a new download-all page: forget the deletions noted before its fetch.
pub fn reset_download_deleted(conn: &Connection, account_id: &str) -> Result<(), String> {
    set_setting(conn, &download_deleted_key(account_id), "[]")
}
/// The message ids sync deleted since [`reset_download_deleted`].
pub fn download_deleted(conn: &Connection, account_id: &str) -> Result<HashSet<String>, String> {
    let raw = get_setting(conn, &download_deleted_key(account_id))?.unwrap_or_default();
    Ok(serde_json::from_str(&raw).unwrap_or_default())
}
fn delta_failures_key(account_id: &str) -> String {
    format!("delta_failed_ids:{account_id}")
}
fn read_delta_failures(
    conn: &Connection,
    account_id: &str,
) -> Result<HashMap<String, (i64, i64)>, String> {
    let raw = get_setting(conn, &delta_failures_key(account_id))?.unwrap_or_default();
    if raw.trim().is_empty() {
        return Ok(HashMap::new());
    }
    Ok(serde_json::from_str(&raw).unwrap_or_default())
}
/// A failing message is counted at most once in this long, however often mail is polled, so
/// giving it up takes minutes rather than a few fast passes.
const DELTA_FAILURE_COUNT_GAP_MS: i64 = 60_000;
/// Most messages remembered as missing. With more than this the cursor is held instead.
const DELTA_FAILURE_MAX_ENTRIES: usize = 500;
fn write_delta_failures(
    conn: &Connection,
    account_id: &str,
    failures: &HashMap<String, (i64, i64)>,
) -> Result<(), String> {
    let raw = serde_json::to_string(failures).map_err(|e| format!("missing messages: {e}"))?;
    set_setting(conn, &delta_failures_key(account_id), &raw)
}
/// What [`note_missing`] did with the messages a fetch did not bring.
struct Missing {
    /// Every one of them is remembered or given up, so the cursor may move past them.
    noted: bool,
    /// How many were given up, after `DELTA_FAILURE_ADVANCE_THRESHOLD` counted failures.
    given_up: usize,
}
/// Forget the `settled` messages and remember the ones still missing, so the cursor can move on and
/// [`missing_messages`] names them. A rate-limited one is never counted and never given up.
fn note_missing<'a>(
    conn: &Connection,
    account_id: &str,
    settled: impl Iterator<Item = &'a String>,
    failed_ids: &[String],
    throttled_ids: &[String],
) -> Result<Missing, String> {
    let mut missing = read_delta_failures(conn, account_id)?;
    let before = missing.len();
    for id in settled {
        missing.remove(id);
    }
    if failed_ids.is_empty() && throttled_ids.is_empty() {
        if missing.len() != before {
            write_delta_failures(conn, account_id, &missing)?;
        }
        return Ok(Missing {
            noted: true,
            given_up: 0,
        });
    }
    let known = missing.clone();
    let now = now_ms();
    let mut given_up = 0;
    for id in failed_ids {
        let (count, counted_at) = missing.entry(id.clone()).or_insert((0, 0));
        if now.saturating_sub(*counted_at) >= DELTA_FAILURE_COUNT_GAP_MS {
            *count += 1;
            *counted_at = now;
        }
        if *count >= DELTA_FAILURE_ADVANCE_THRESHOLD {
            missing.remove(id);
            given_up += 1;
        }
    }
    for id in throttled_ids {
        missing.entry(id.clone()).or_insert((0, 0));
    }
    let noted = missing.len() <= DELTA_FAILURE_MAX_ENTRIES;
    write_delta_failures(conn, account_id, if noted { &missing } else { &known })?;
    Ok(Missing {
        noted,
        given_up: if noted { given_up } else { 0 },
    })
}
/// Up to `limit` messages an earlier sync could not fetch and that are due for another try, the
/// longest waiting first.
pub fn missing_messages(
    conn: &Connection,
    account_id: &str,
    limit: usize,
) -> Result<Vec<String>, String> {
    let now = now_ms();
    let mut due: Vec<(i64, String)> = read_delta_failures(conn, account_id)?
        .into_iter()
        .filter(|(_, (_, at))| now.saturating_sub(*at) >= DELTA_FAILURE_COUNT_GAP_MS)
        .map(|(id, (_, at))| (at, id))
        .collect();
    due.sort();
    due.truncate(limit);
    Ok(due.into_iter().map(|(_, id)| id).collect())
}
/// Store what a second fetch of [`missing_messages`] brought. A message that is no longer missing
/// was stored or deleted by a newer sync meanwhile, and this older copy is not stored over it.
pub fn apply_refetched(
    conn: &Connection,
    account_id: &str,
    fetched: rightkit_google_apis::gmail::Refetched,
) -> Result<usize, String> {
    in_txn(conn, || {
        let missing = read_delta_failures(conn, account_id)?;
        let still = |ids: &[String]| -> Vec<String> {
            ids.iter()
                .filter(|id| missing.contains_key(*id))
                .cloned()
                .collect()
        };
        let messages: Vec<FetchedMessage> = fetched
            .messages
            .iter()
            .filter(|m| missing.contains_key(&m.id))
            .cloned()
            .collect();
        let stored = store_messages(conn, account_id, &messages)?;
        let noted = note_missing(
            conn,
            account_id,
            messages.iter().map(|m| &m.id).chain(&fetched.gone),
            &still(&fetched.failed_ids),
            &still(&fetched.throttled_ids),
        )?;
        if stored > 0 || noted.given_up > 0 {
            audit(
                conn,
                "sync",
                Some(account_id),
                &format!(
                    "missing messages: +{stored}, {} given up after retries",
                    noted.given_up
                ),
            )?;
        }
        Ok(stored)
    })
}
/// Store a sync result with its audit record and cursor in one transaction: a result that cannot be
/// recorded is not stored, and the next sync fetches it again.
pub fn apply_sync_work(
    conn: &Connection,
    account_id: &str,
    work: rightkit_google_apis::gmail::SyncWork,
) -> Result<usize, String> {
    in_txn(conn, || store_sync_work(conn, account_id, work))
}
fn store_sync_work(
    conn: &Connection,
    account_id: &str,
    work: rightkit_google_apis::gmail::SyncWork,
) -> Result<usize, String> {
    match work {
        rightkit_google_apis::gmail::SyncWork::Full(r) => {
            apply_labels(conn, account_id, &r.labels)?;
            crate::db::drop_deleted_labels(conn, account_id, &r.labels)?;
            let n = store_messages(conn, account_id, &r.outcome.messages)?;
            if let Some(h) = &r.history_id {
                set_history_id(conn, account_id, h)?;
            }
            audit(
                conn,
                "sync",
                Some(account_id),
                &format!("full sync: {n} messages{}", r.outcome.skip_summary()),
            )?;
            Ok(n)
        }
        rightkit_google_apis::gmail::SyncWork::Delta(d) => {
            let missing = note_missing(
                conn,
                account_id,
                d.changed.iter().map(|m| &m.id).chain(&d.deleted),
                &d.failed_ids,
                &d.throttled_ids,
            )?;
            // A failure without its id cannot be fetched later, so it holds the cursor.
            let noted = missing.noted && d.failed == d.failed_ids.len() + d.throttled_ids.len();
            let (changed, deleted) = if d.changed.is_empty() && d.deleted.is_empty() {
                (0, 0)
            } else {
                store_delta(conn, account_id, &d.changed, &d.deleted)?
            };
            if changed + deleted + d.failed > 0 {
                let note = match (d.failed, noted) {
                    (0, _) => String::new(),
                    (n, true) => format!(
                        ", {n} not fetched ({} given up after retries)",
                        missing.given_up
                    ),
                    (n, false) => format!(", {n} not fetched (cursor held)"),
                };
                audit(
                    conn,
                    "sync",
                    Some(account_id),
                    &format!("delta sync: +{changed} -{deleted}{note}"),
                )?;
            }
            let cursor = d
                .new_history_id
                .as_ref()
                .or(d.latest_history_id.as_ref().filter(|_| noted));
            if let Some(h) = cursor {
                set_history_id(conn, account_id, h)?;
            }
            Ok(d.changed.len())
        }
    }
}
pub fn get_history_id(conn: &Connection, account_id: &str) -> Result<Option<String>, String> {
    match conn.query_row(
        "SELECT last_history_id FROM sync_state WHERE account_id = ?1",
        [account_id],
        |r| r.get::<_, Option<String>>(0),
    ) {
        Ok(v) => Ok(v),
        Err(rightkit_db::rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("get history_id: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_google_apis::gmail::{
        DeltaOutcome, FetchedAttachment, FetchedMessage, Refetched, SyncOutcome, SyncResult,
        SyncWork,
    };

    fn test_conn() -> Connection {
        crate::db::semantic::vec_ext::ensure_registered();
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .expect("enable fk");
        crate::db::migrations::migrate(&conn).expect("migrate");
        crate::db::ensure_runtime_schema(&conn).expect("ensure runtime schema");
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

    fn full(history_id: Option<&str>) -> SyncWork {
        SyncWork::Full(SyncResult {
            outcome: SyncOutcome {
                messages: vec![msg("t1", &["INBOX"], true, 1)],
                skipped: Vec::new(),
            },
            labels: Vec::new(),
            history_id: history_id.map(str::to_string),
        })
    }

    #[test]
    fn a_full_sync_drops_only_the_user_labels_gmail_no_longer_lists() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        let sync = |ids: &[(&str, &str)]| {
            let mut work = full(None);
            if let SyncWork::Full(result) = &mut work {
                result.labels = ids
                    .iter()
                    .map(|(id, kind)| rightkit_google_apis::gmail::LabelInfo {
                        id: id.to_string(),
                        name: id.to_string(),
                        label_type: kind.to_string(),
                        color: None,
                    })
                    .collect();
            }
            apply_sync_work(&conn, "a@x.com", work).unwrap();
            let mut left: Vec<String> = crate::db::list_label_catalog(&conn, "a@x.com")
                .unwrap()
                .into_iter()
                .map(|l| l.id)
                .collect();
            left.sort();
            left
        };
        sync(&[
            ("INBOX", "system"),
            ("Label_1", "user"),
            ("Label_2", "user"),
        ]);
        assert_eq!(sync(&[]), ["INBOX", "Label_1", "Label_2"]);
        assert_eq!(sync(&[("Label_2", "user")]), ["INBOX", "Label_2"]);
    }

    // The store must persist exactly the cursor captured before listing and fetching.
    #[test]
    fn full_pass_stores_the_pre_fetch_cursor() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        apply_sync_work(&conn, "a@x.com", full(Some("100"))).unwrap();
        assert_eq!(
            get_history_id(&conn, "a@x.com").unwrap().as_deref(),
            Some("100")
        );
    }

    // A pass that produced no cursor leaves the stored cursor unchanged.
    #[test]
    fn pass_without_a_cursor_leaves_stored_cursor_unchanged() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        set_history_id(&conn, "a@x.com", "50").unwrap();
        apply_sync_work(&conn, "a@x.com", full(None)).unwrap();
        assert_eq!(
            get_history_id(&conn, "a@x.com").unwrap().as_deref(),
            Some("50")
        );
    }

    #[test]
    fn cursor_never_moves_backwards() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        set_history_id(&conn, "a@x.com", "900").unwrap();
        set_history_id(&conn, "a@x.com", "100").unwrap();
        assert_eq!(
            get_history_id(&conn, "a@x.com").unwrap().as_deref(),
            Some("900")
        );
        // Numeric, not lexicographic: "1000" > "900".
        set_history_id(&conn, "a@x.com", "1000").unwrap();
        assert_eq!(
            get_history_id(&conn, "a@x.com").unwrap().as_deref(),
            Some("1000")
        );
    }

    /// A delta to history 200. A clean one carries its new cursor; one with failed fetches only
    /// the latest one, which the store uses once it has noted them.
    fn delta(changed: Vec<FetchedMessage>, failed_ids: Vec<String>) -> SyncWork {
        SyncWork::Delta(DeltaOutcome {
            changed,
            deleted: Vec::new(),
            new_history_id: failed_ids.is_empty().then(|| "200".to_string()),
            latest_history_id: Some("200".into()),
            stale: false,
            failed: failed_ids.len(),
            failed_ids,
            throttled_ids: Vec::new(),
        })
    }

    #[test]
    fn apply_delta_updates_labels_and_deletes() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        let mut with_pdf = msg("t2", &["INBOX"], false, 20);
        with_pdf.has_attachments = true;
        with_pdf.attachments = vec![FetchedAttachment {
            attachment_id: "att-t2".into(),
            filename: "deleted.pdf".into(),
            mime_type: "application/pdf".into(),
            size: 42,
            content_id: None,
        }];
        apply_messages(
            &conn,
            "a@x.com",
            &[msg("t1", &["INBOX"], false, 10), with_pdf],
        )
        .unwrap();
        assert_eq!(list_threads(&conn, None, "INBOX").unwrap().len(), 2);

        // t1's message is archived (INBOX -> SENT) and t2's message is deleted.
        let changed = vec![msg("t1", &["SENT"], false, 10)];
        let deleted = vec!["t2-20".to_string()];
        apply_delta(&conn, "a@x.com", &changed, &deleted).unwrap();

        assert!(
            list_threads(&conn, None, "INBOX").unwrap().is_empty(),
            "t1 archived out of INBOX, t2 deleted"
        );
        let sent = list_threads(&conn, None, "SENT").unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].thread_id, "t1");
        let stale_attachments: i64 = conn
            .query_row(
                "SELECT count(*) FROM attachments WHERE account_id='a@x.com' AND message_id='t2-20'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            stale_attachments, 0,
            "deleted messages leave no attachment rows"
        );
    }

    #[test]
    fn empty_delta_advances_cursor_without_audit() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        apply_sync_work(&conn, "a@x.com", delta(Vec::new(), Vec::new())).unwrap();
        assert_eq!(
            get_history_id(&conn, "a@x.com").unwrap().as_deref(),
            Some("200"),
            "cursor advances on a clean empty delta"
        );
        let audits: i64 = conn
            .query_row(
                "SELECT count(*) FROM audit_log WHERE account_id='a@x.com' AND kind='sync'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(audits, 0, "no audit row for a no-op delta");
    }

    /// One message Gmail would not give does not hold up the account: the rest is stored, the
    /// cursor moves on, and the message is fetched again by its id.
    #[test]
    fn a_message_that_could_not_be_fetched_is_remembered_and_the_cursor_moves_on() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        set_history_id(&conn, "a@x.com", "100").unwrap();
        let mut work = delta(vec![msg("t1", &["INBOX"], false, 10)], Vec::new());
        if let SyncWork::Delta(d) = &mut work {
            d.new_history_id = None;
            d.failed = 1;
            d.throttled_ids = vec!["t2-20".into()];
        }
        apply_sync_work(&conn, "a@x.com", work).unwrap();
        assert_eq!(list_threads(&conn, None, "INBOX").unwrap().len(), 1);
        assert_eq!(
            get_history_id(&conn, "a@x.com").unwrap().as_deref(),
            Some("200")
        );
        assert_eq!(missing_messages(&conn, "a@x.com", 25).unwrap(), ["t2-20"]);

        let again = Refetched {
            messages: vec![msg("t2", &["INBOX"], true, 20)],
            ..Default::default()
        };
        assert_eq!(apply_refetched(&conn, "a@x.com", again).unwrap(), 1);
        assert_eq!(list_threads(&conn, None, "INBOX").unwrap().len(), 2);
        assert!(missing_messages(&conn, "a@x.com", 25).unwrap().is_empty());
    }

    /// A newer sync stored the message while it was being fetched again: the older copy is dropped.
    #[test]
    fn a_late_copy_of_a_missing_message_is_not_stored_over_a_newer_one() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        apply_sync_work(&conn, "a@x.com", delta(Vec::new(), vec!["t1-10".into()])).unwrap();
        let newer = delta(vec![msg("t1", &["SENT"], false, 10)], Vec::new());
        apply_sync_work(&conn, "a@x.com", newer).unwrap();
        let late = Refetched {
            messages: vec![msg("t1", &["INBOX"], true, 10)],
            ..Default::default()
        };
        assert_eq!(apply_refetched(&conn, "a@x.com", late).unwrap(), 0);
        assert!(list_threads(&conn, None, "INBOX").unwrap().is_empty());
    }

    /// More missing messages than are remembered: none is dropped, the cursor waits.
    #[test]
    fn too_many_missing_messages_hold_the_cursor() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        set_history_id(&conn, "a@x.com", "100").unwrap();
        let ids = (0..=DELTA_FAILURE_MAX_ENTRIES).map(|n| format!("m{n}"));
        apply_sync_work(&conn, "a@x.com", delta(Vec::new(), ids.collect())).unwrap();
        assert_eq!(
            get_history_id(&conn, "a@x.com").unwrap().as_deref(),
            Some("100")
        );
    }

    /// A message that already failed twice, long enough ago to count again, is given up on
    /// this pass.
    #[test]
    fn delta_failure_past_the_retry_budget_advances_the_cursor() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        set_history_id(&conn, "a@x.com", "100").unwrap();
        set_setting(
            &conn,
            &delta_failures_key("a@x.com"),
            r#"{"stuck-msg":[2,0]}"#,
        )
        .unwrap();
        apply_sync_work(
            &conn,
            "a@x.com",
            delta(Vec::new(), vec!["stuck-msg".into()]),
        )
        .unwrap();
        assert_eq!(
            get_history_id(&conn, "a@x.com").unwrap().as_deref(),
            Some("200"),
            "the third counted failure is skipped so the account can keep syncing"
        );
        assert!(read_delta_failures(&conn, "a@x.com").unwrap().is_empty());
    }

    /// A metadata-only refresh of a message must not clear the attachment flag or body
    /// already stored for it.
    #[test]
    fn metadata_refresh_keeps_known_attachment_flag_and_body() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        let mut full = msg("t1", &["INBOX"], false, 10);
        full.has_attachments = true;
        full.body_plain = Some("full body".into());
        apply_messages(&conn, "a@x.com", std::slice::from_ref(&full)).unwrap();

        let mut metadata = full;
        metadata.has_attachments = false;
        metadata.body_plain = None;
        metadata.body_html = None;
        metadata.snippet = "metadata refresh".into();
        apply_messages(&conn, "a@x.com", &[metadata]).unwrap();

        let has_attachments: i64 = conn
            .query_row(
                "SELECT has_attachments FROM messages WHERE account_id = 'a@x.com' AND id = 't1-10'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let body_count: i64 = conn
            .query_row(
                "SELECT count(*) FROM message_bodies WHERE account_id = 'a@x.com' AND message_id = 't1-10'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(has_attachments, 1);
        assert_eq!(body_count, 1);
    }

    type RowidPairs = Vec<(i64, String)>;

    /// The search index's rowids and the messages' rowids, both keyed by message id.
    fn fts_and_message_rowids(conn: &Connection) -> (RowidPairs, RowidPairs) {
        let pairs = |sql: &str| -> RowidPairs {
            conn.prepare(sql)
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        (
            pairs("SELECT rowid, message_id FROM fts_messages ORDER BY message_id"),
            pairs("SELECT rowid, id FROM messages ORDER BY id"),
        )
    }

    #[test]
    fn apply_keys_fts_rows_by_message_rowid() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        let msgs = vec![
            msg("t1", &["INBOX"], true, 20),
            msg("t2", &["SENT"], false, 10),
        ];
        apply_messages(&conn, "a@x.com", &msgs).unwrap();

        let (fts, messages) = fts_and_message_rowids(&conn);
        assert_eq!(fts.len(), 2);
        assert_eq!(fts, messages, "fts rowids must mirror messages rowids");

        // Re-applying (the upsert path) must not duplicate or re-key rows.
        apply_messages(&conn, "a@x.com", &msgs).unwrap();
        assert_eq!(fts_and_message_rowids(&conn), (fts, messages));
    }

    #[test]
    fn delta_delete_removes_exactly_the_deleted_fts_row() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        let m1 = msg("t1", &["INBOX"], true, 20);
        let m2 = msg("t2", &["INBOX"], false, 10);
        apply_messages(&conn, "a@x.com", &[m1.clone(), m2.clone()]).unwrap();

        apply_delta(&conn, "a@x.com", &[], std::slice::from_ref(&m1.id)).unwrap();

        let (fts, messages) = fts_and_message_rowids(&conn);
        assert_eq!(messages.len(), 1);
        assert_eq!(
            fts, messages,
            "surviving fts row still keyed to its message"
        );
        assert_eq!(
            fts[0].1, m2.id,
            "only the non-deleted message stays indexed"
        );
    }

    /// A pre-v9 database with a legacy search row keyed to an unrelated rowid is upgraded: the
    /// index is rebuilt so each message has one row keyed to its `messages.rowid`.
    #[test]
    fn migration_rekeys_legacy_fts_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute_batch(crate::db_schema::SCHEMA_V1).unwrap();
        conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        conn.execute(
            "INSERT INTO accounts(id, display_name, color, created_at)
               VALUES('a@x.com','a','#fff',1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages(account_id,id,thread_id,subject,snippet,internal_date,label_ids,unread,has_attachments)
               VALUES('a@x.com','m1','t1','hello world','snip',1,'[\"INBOX\"]',1,0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO fts_messages(rowid, message_id, account_id, subject, from_text, body)
               VALUES(999,'m1','a@x.com','hello world','', 'snip')",
            [],
        )
        .unwrap();

        crate::db::migrations::migrate(&conn).unwrap();
        // The upgrade registers a rebuild; drive it to completion as the host's worker does.
        while crate::db::fts_index::rebuild_step(&conn, 50).unwrap()
            != crate::db::fts_index::RebuildStep::Swapped
        {}

        let (fts, messages) = fts_and_message_rowids(&conn);
        assert_eq!(fts.len(), 1, "rebuild keeps exactly one row per message");
        assert_eq!(fts, messages, "legacy fts row re-keyed to messages.rowid");
        let hits: i64 = conn
            .query_row(
                "SELECT count(*) FROM fts_messages WHERE fts_messages MATCH '\"hello\"'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1, "content still searchable after the rebuild");
    }

    /// Search text is user input: punctuation that FTS5 reads as syntax must not fail the query.
    #[test]
    fn search_tolerates_fts_special_chars() {
        let conn = test_conn();
        upsert_account(&conn, "a@x.com").unwrap();
        apply_messages(&conn, "a@x.com", &[msg("t1", &["INBOX"], false, 10)]).unwrap();
        for q in [
            "appeal/review",
            "10:30",
            "Re:invoice",
            "c^d",
            "(foo)",
            "- minus",
            "/",
            "***",
        ] {
            assert!(
                crate::db::search_threads_scoped(&conn, q, None, None, None).is_ok(),
                "query {q:?} must not fail FTS5"
            );
        }
        let mut reply = msg("t2", &["INBOX"], false, 20);
        reply.subject = "Re: invoice at 10:30".into();
        apply_messages(&conn, "a@x.com", &[reply]).unwrap();
        for q in ["10:30", "Re:invoice", "Re:\"invoice at\""] {
            let found = crate::db::search_threads_scoped(&conn, q, None, None, None).unwrap();
            let threads: Vec<_> = found.iter().map(|row| row.thread_id.as_str()).collect();
            assert_eq!(threads, ["t2"], "{q}");
        }
        // Any other word with a colon is an operator: an unknown one is refused by name, before any SQL (74dbaea6d).
        let refused = crate::db::search_threads_scoped(&conn, "a:b", None, None, None)
            .err()
            .expect("an unknown operator is refused");
        assert_eq!(
            refused,
            "Invalid search: unsupported search operator \"a:\" in \"a:b\""
        );
    }
}

#[cfg(test)]
#[path = "db_sync_apply/repair_tests.rs"]
mod repair_tests;
