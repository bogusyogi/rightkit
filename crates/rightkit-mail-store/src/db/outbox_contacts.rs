use super::*;

use super::job_tables::{
    outbox_table, purge_terminal, scan_live, ST_QUEUED, ST_SENDING, ST_SEND_FAILED,
};
use rightkit_job_queue::{
    Expect, Ext, JobRecord, NewJob, SubmitOptions, Transition, CANCELLED, COMPLETE,
};
use serde_json::{json, Value};

fn enqueue_outbox(
    conn: &Connection,
    id: &str,
    account_id: &str,
    rfc822: &str,
    send_at: Option<i64>,
    what: &str,
) -> Result<(), String> {
    let now = now_ms();
    let mut ext = Ext::new();
    ext.insert("account_id".into(), json!(account_id));
    ext.insert("rfc822".into(), json!(rfc822));
    ext.insert("send_at".into(), json!(send_at));
    ext.insert("created_ms".into(), json!(now));
    ext.insert("next_attempt_at".into(), json!(send_at.unwrap_or(now)));
    let job = NewJob {
        request_id: Some(id.to_string()),
        kind: "send".into(),
        request: json!({}),
    };
    let submitted = outbox_table()
        .enqueue(conn, &job, &ext, &SubmitOptions::default())
        .map_err(|e| format!("{what}: {e}"))?;
    if submitted.deduplicated {
        return Err(format!("{what}: id {id} already queued"));
    }
    Ok(())
}

/// Queue an outgoing message in the outbox (idempotency key = id). The row is
/// the durable record of a send attempt so a failure is tracked, not lost.
pub fn outbox_enqueue(
    conn: &Connection,
    id: &str,
    account_id: &str,
    rfc822: &str,
) -> Result<(), String> {
    enqueue_outbox(conn, id, account_id, rfc822, None, "outbox enqueue")
}

/// Update an outbox row's status after a send attempt (sent | failed | uncertain | unsent),
/// counting the attempt and stamping sent_at on success. A row that already
/// finished (sent) is left as it is. `unsent` is a failure that provably never reached the
/// server: the row reads `failed`, and no attempt is counted.
pub fn outbox_update_status(
    conn: &Connection,
    id: &str,
    status: &str,
    last_error: Option<&str>,
) -> Result<(), String> {
    let table = outbox_table();
    let Some(rec) = table
        .find_by_request(conn, id)
        .map_err(|e| format!("outbox update: {e}"))?
    else {
        // A send outcome that cannot be recorded must not read as recorded: the row would stay
        // `queued` and a later drain would send it again.
        return if matches!(status, "sent" | "uncertain") {
            Err(format!(
                "outbox update: no outbox row for {id}; outcome {status} not recorded"
            ))
        } else {
            Ok(())
        };
    };
    let now = now_ms();
    let error = last_error.map(|e| json!({ "message": e }));
    let t = match status {
        "sent" => Transition::to(COMPLETE)
            .set("sent_at", now)
            .set("next_attempt_at", Value::Null)
            .result(json!({}))
            .error(error),
        "failed" | "unsent" => Transition::to(ST_SEND_FAILED)
            .set("next_attempt_at", now)
            .error(error),
        // Delivery unknown: parked in `sending`, which no drain picks up, so it is never replayed.
        "uncertain" => Transition::to(ST_SENDING)
            .set("next_attempt_at", Value::Null)
            .error(error),
        other => return Err(format!("outbox update: unknown status {other}")),
    };
    let t = if status == "unsent" {
        t
    } else {
        t.count_attempt()
    };
    table
        .transition(conn, &rec.job.job_id, Expect::new(), &t)
        .map(|_| ())
        .map_err(|e| format!("outbox update: {e}"))
}

/// Durably claim a row for sending, BEFORE the network call: move it to `sending`, which no drain,
/// retry sweep or quit drain picks up. Only a `queued` or `send_failed` row can be claimed, and a
/// `send_failed` row only while it has fewer than [`MAX_SEND_ATTEMPTS`] attempts: after that it
/// stays listed as `failed` and is not sent again. When
/// this write fails the caller must not send. A row left in `sending` (a crash after the send
/// started) is shown to the user as an unknown outcome and is never sent again automatically.
pub fn outbox_begin_send(conn: &Connection, id: &str) -> Result<(), String> {
    let table = outbox_table();
    let rec = table
        .find_by_request(conn, id)
        .map_err(|e| format!("outbox begin send: {e}"))?
        .ok_or_else(|| format!("outbox begin send: no outbox row for {id}"))?;
    if !matches!(rec.job.status.as_str(), ST_QUEUED | ST_SEND_FAILED) {
        return Err(format!(
            "outbox begin send: row is {}, not claimable",
            rec.job.status
        ));
    }
    if rec.job.status == ST_SEND_FAILED && rec.job.attempts >= MAX_SEND_ATTEMPTS {
        return Err(format!(
            "outbox begin send: gave up after {} attempts",
            rec.job.attempts
        ));
    }
    let t = Transition::to(ST_SENDING).set("next_attempt_at", Value::Null);
    table
        .transition(conn, &rec.job.job_id, Expect::new(), &t)
        .map_err(|e| format!("outbox begin send: {e}"))?
        .ok_or_else(|| "outbox begin send: row changed".to_string())?;
    Ok(())
}

/// The person's "Send again" for a `failed` send that used up its attempts: reset its count and
/// claim it, in one write, so it is handed out exactly once. Every other row is refused, including
/// a held one and one with an unknown outcome (both are `sending`). The claimed row is a direct
/// send from here on. The caller sends it once and records the outcome with
/// [`outbox_record_outcome`] and [`outbox_update_status`]; it must not call [`outbox_begin_send`].
pub fn outbox_send_again(conn: &mut Connection, id: &str) -> Result<super::HeldSend, String> {
    let table = outbox_table();
    let tx = rightkit_db::write_txn(conn).map_err(|e| format!("send again: {e}"))?;
    let rec = table
        .find_by_request(&tx, id)
        .map_err(|e| format!("send again: {e}"))?
        .ok_or_else(|| format!("send again: no outbox row for {id}"))?;
    if rec.job.status != ST_SEND_FAILED || rec.job.attempts < MAX_SEND_ATTEMPTS {
        return Err("send again: only a failed send that used up its attempts".to_string());
    }
    let claim = Transition::to(ST_SENDING)
        .set("send_at", Value::Null)
        .set("next_attempt_at", Value::Null)
        .error(None);
    table
        .transition(&tx, &rec.job.job_id, Expect::new(), &claim)
        .map_err(|e| format!("send again: {e}"))?
        .ok_or_else(|| "send again: row changed".to_string())?;
    // The job table can count an attempt but not reset the count.
    tx.execute(
        "UPDATE outbox SET attempts = 0 WHERE job_id = ?1",
        params![rec.job.job_id],
    )
    .map_err(|e| format!("send again: reset attempts: {e}"))?;
    let send = super::HeldSend {
        id: id.to_string(),
        account_id: rec.ext_str("account_id").unwrap_or_default().to_string(),
        rfc822: rec.ext_str("rfc822").unwrap_or_default().to_string(),
    };
    tx.commit()
        .map_err(|e| format!("send again: commit: {e}"))?;
    Ok(send)
}

/// Shown for a row found in `sending` with no recorded error (a send that began and never
/// recorded its outcome, for example a crash).
pub const SENDING_UNKNOWN_NOTE: &str =
    "send outcome unknown (interrupted): check Sent before resending";

/// Ids whose send already reached Gmail (delivered, or delivery unknown) but whose outcome is not
/// yet persisted. Every drain skips them, so a failed status write can never re-send the message.
/// Process-local: it covers the failed write itself, not a restart.
fn unrecorded_sends() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static SET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::OnceLock::new();
    SET.get_or_init(Default::default)
}

/// True while `id` holds an unpersisted "sent" or "uncertain" outcome; drains must not send it.
pub fn outbox_send_held(id: &str) -> bool {
    unrecorded_sends()
        .lock()
        .map(|set| set.contains(id))
        .unwrap_or(true)
}

/// Record a send outcome. For "sent" and "uncertain" the id is held in memory BEFORE the write
/// runs and released only when the write succeeds, so any failure (writer unavailable, row
/// missing, db error) leaves the id blocked from every drain and is returned to the caller.
pub fn outbox_record_outcome<F>(id: &str, status: &str, write: F) -> Result<(), String>
where
    F: FnOnce() -> Result<(), String>,
{
    let hold = matches!(status, "sent" | "uncertain");
    if hold {
        if let Ok(mut set) = unrecorded_sends().lock() {
            set.insert(id.to_string());
        }
    }
    let result = write();
    if hold && result.is_ok() {
        if let Ok(mut set) = unrecorded_sends().lock() {
            set.remove(id);
        }
    }
    result
}

/// Snooze a thread until `until_ms` (MailRight-managed: hides it from every view
/// except Snoozed until the time passes). Upsert so re-snoozing updates the time.
pub fn snooze_thread(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
    until_ms: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO snoozes(account_id, thread_id, until_ms) VALUES(?1, ?2, ?3)
         ON CONFLICT(account_id, thread_id) DO UPDATE SET until_ms = excluded.until_ms",
        params![account_id, thread_id, until_ms],
    )
    .map(|_| ())
    .map_err(|e| format!("snooze: {e}"))
}

/// The wake time of a thread's snooze, when it has one.
pub fn snoozed_until(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
) -> Result<Option<i64>, String> {
    // MAX over no rows is one NULL row.
    conn.query_row(
        "SELECT MAX(until_ms) FROM snoozes WHERE account_id = ?1 AND thread_id = ?2",
        params![account_id, thread_id],
        |r| r.get(0),
    )
    .map_err(|e| format!("snoozed until: {e}"))
}

/// Wake a thread now (remove its snooze) so it returns to the inbox.
pub fn unsnooze_thread(conn: &Connection, account_id: &str, thread_id: &str) -> Result<(), String> {
    conn.execute(
        "DELETE FROM snoozes WHERE account_id = ?1 AND thread_id = ?2",
        params![account_id, thread_id],
    )
    .map(|_| ())
    .map_err(|e| format!("unsnooze: {e}"))
}

/// Housekeeping: drop snoozes whose time has passed (they already reappear via
/// the time filter; this just keeps the table + Snoozed view tidy).
pub fn purge_expired_snoozes(conn: &Connection) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM snoozes WHERE until_ms <= ?1",
        params![now_ms()],
    )
    .map_err(|e| format!("purge snoozes: {e}"))
}

/// Queue a message to send later (a queued row with `send_at`). The background
/// scheduler dispatches it once due. Reuses the durable outbox.
pub fn outbox_schedule(
    conn: &Connection,
    id: &str,
    account_id: &str,
    rfc822: &str,
    send_at: i64,
) -> Result<(), String> {
    enqueue_outbox(
        conn,
        id,
        account_id,
        rfc822,
        Some(send_at),
        "outbox schedule",
    )
}

/// One cached contact candidate (mirrors people::Recipient's fields without the
/// dependency direction; commands map between them).
pub struct CachedContact {
    pub name: String,
    pub email: String,
    pub photo_url: String,
}

/// Replace the contact cache for an account with a fresh batch (idempotent
/// full-refresh: delete-then-insert in one transaction). Each `(email, name,
/// photo_url)` is one row; empty emails are skipped.
pub fn cache_contacts(
    conn: &mut Connection,
    account_id: &str,
    contacts: &[CachedContact],
) -> Result<(), String> {
    let tx = rightkit_db::write_txn(conn).map_err(|e| format!("cache contacts tx: {e}"))?;
    tx.execute(
        "DELETE FROM contacts_cache WHERE account_id = ?1",
        params![account_id],
    )
    .map_err(|e| format!("clear contacts cache: {e}"))?;
    {
        let mut stmt = tx
            .prepare(
                "INSERT OR REPLACE INTO contacts_cache(account_id, email, name, photo_url)
                 VALUES(?1, ?2, ?3, ?4)",
            )
            .map_err(|e| format!("prepare cache contact: {e}"))?;
        for c in contacts {
            let email = c.email.trim();
            if email.is_empty() {
                continue;
            }
            stmt.execute(params![
                account_id,
                email.to_lowercase(),
                c.name,
                c.photo_url
            ])
            .map_err(|e| format!("insert cached contact: {e}"))?;
        }
    }
    tx.commit()
        .map_err(|e| format!("commit contacts cache: {e}"))
}

/// True when an account has any cached contacts (cheap existence check used to
/// decide local-first vs network autocomplete).
pub fn has_cached_contacts(conn: &Connection, account_id: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM contacts_cache WHERE account_id = ?1)",
        params![account_id],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n != 0)
    .map_err(|e| format!("has cached contacts: {e}"))
}

/// Local search over the contact cache for compose autocomplete. Matches
/// `query` as a PREFIX of name OR email (case-insensitive); name-prefix matches
/// rank first, then email-prefix. Returns up to `limit` candidates.
///
/// The match runs here, not in SQL: SQLite's `lower` and `LIKE` fold ASCII
/// only, and the stored and searched text must fold the same way.
pub fn search_contacts_local(
    conn: &Connection,
    account_id: &str,
    query: &str,
    limit: i64,
) -> Result<Vec<CachedContact>, String> {
    let q = fold_contact(query.trim());
    if q.is_empty() {
        return Ok(vec![]);
    }
    let all = crate::db::query_map_collect(
        conn,
        "SELECT name, email, photo_url FROM contacts_cache
         WHERE account_id = ?1
         ORDER BY name",
        params![account_id],
        "local contacts",
        |r| {
            Ok(CachedContact {
                name: r.get::<_, String>(0)?,
                email: r.get::<_, String>(1)?,
                photo_url: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            })
        },
    )?;
    let (mut hits, mut by_email) = (Vec::new(), Vec::new());
    for c in all {
        if fold_contact(&c.name).starts_with(&q) {
            hits.push(c);
        } else if fold_contact(&c.email).starts_with(&q) {
            by_email.push(c);
        }
    }
    hits.append(&mut by_email);
    hits.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    Ok(hits)
}

/// Lowercase, with the Greek final sigma read as sigma: a half-typed word ends
/// in the final form where the full name does not.
fn fold_contact(text: &str) -> String {
    text.to_lowercase().replace('\u{3c2}', "\u{3c3}")
}

/// One outbox row surfaced to the Outbox view (scheduled + failed sends).
#[derive(Clone, serde::Serialize)]
pub struct OutboxRow {
    pub id: String,
    pub account_id: String,
    pub status: String,
    pub send_at: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: i64,
    /// Counted send attempts; see [`MAX_SEND_ATTEMPTS`].
    pub attempts: i64,
    /// `failed` with every attempt used: no drain sends it; [`outbox_send_again`] can.
    pub given_up: bool,
}

fn status_label(rec: &JobRecord, send_at: Option<i64>) -> &'static str {
    match rec.job.status.as_str() {
        ST_QUEUED if send_at.is_some() => "scheduled",
        ST_QUEUED => "queued",
        ST_SEND_FAILED => "failed",
        ST_SENDING if super::held_work::is_held_mail(rec) => "held",
        ST_SENDING => "sending",
        COMPLETE => "sent",
        _ => "unknown",
    }
}

/// Every live (not sent, not undone) outbox row.
fn live_outbox(conn: &Connection) -> Result<Vec<OutboxRow>, String> {
    let recs = scan_live(conn, outbox_table())?;
    Ok(recs
        .iter()
        .map(|rec| {
            let send_at = rec.ext.get("send_at").and_then(Value::as_i64);
            let status = status_label(rec, send_at);
            OutboxRow {
                id: rec
                    .job
                    .request_id
                    .clone()
                    .unwrap_or_else(|| rec.job.job_id.clone()),
                account_id: rec.ext_str("account_id").unwrap_or_default().to_string(),
                status: status.to_string(),
                send_at,
                last_error: rec
                    .job
                    .error
                    .as_ref()
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        (rec.job.status == ST_SENDING).then(|| SENDING_UNKNOWN_NOTE.to_string())
                    }),
                created_at: rec
                    .ext
                    .get("created_ms")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
                attempts: rec.job.attempts,
                given_up: status == "failed" && rec.job.attempts >= MAX_SEND_ATTEMPTS,
            }
        })
        .collect())
}

/// List pending/scheduled/failed outbox rows (newest first) for the Outbox view.
/// 'sent' rows are excluded — only actionable items are shown. The view shows at
/// most 100; a drain must use [`list_outbox_all`].
pub fn list_outbox(conn: &Connection) -> Result<Vec<OutboxRow>, String> {
    let mut rows = list_outbox_all(conn)?;
    rows.truncate(100);
    Ok(rows)
}

/// Every row [`list_outbox`] draws from, in the same order and uncapped: a due
/// message is sent however many later ones are scheduled.
pub fn list_outbox_all(conn: &Connection) -> Result<Vec<OutboxRow>, String> {
    let mut rows = live_outbox(conn)?;
    // Held rows go last, after the given-up ones: both wait for the person.
    rows.sort_by_key(|r| {
        (
            r.status == "held",
            r.given_up,
            std::cmp::Reverse(r.send_at.unwrap_or(r.created_at)),
        )
    });
    Ok(rows)
}

/// Live outbox rows in `status` (queued | scheduled | failed | sending).
pub fn count_outbox_status(conn: &Connection, status: &str) -> Result<i64, String> {
    Ok(live_outbox(conn)?
        .iter()
        .filter(|r| r.status == status)
        .count() as i64)
}

/// Failed outbox rows that used up their attempts.
pub fn count_outbox_stuck(conn: &Connection, max_attempts: i64) -> Result<i64, String> {
    Ok(live_outbox(conn)?
        .iter()
        .filter(|r| r.status == "failed" && r.attempts >= max_attempts)
        .count() as i64)
}

/// The built MIME of an outbox row.
pub fn outbox_rfc822(conn: &Connection, id: &str) -> Result<String, String> {
    match outbox_table()
        .find_by_request(conn, id)
        .map_err(|e| format!("read outbox rfc822: {e}"))?
    {
        Some(rec) => Ok(rec.ext_str("rfc822").unwrap_or_default().to_string()),
        None => Err(format!("outbox row {id} not found")),
    }
}

/// Cancel an outbox row (a scheduled or failed send) by removing it before the
/// scheduler dispatches it. Refuses a row already marked 'sent'.
pub fn cancel_outbox(conn: &Connection, id: &str) -> Result<(), String> {
    const NOTHING: &str = "nothing to cancel (already sent or unknown id)";
    let table = outbox_table();
    let rec = table
        .find_by_request(conn, id)
        .map_err(|e| format!("cancel outbox: {e}"))?
        .ok_or(NOTHING)?;
    table
        .transition(
            conn,
            &rec.job.job_id,
            Expect::new(),
            &Transition::to(CANCELLED),
        )
        .map_err(|e| format!("cancel outbox: {e}"))?
        .ok_or(NOTHING)?;
    purge_terminal(conn, table, &rec.job.job_id)
}

#[cfg(test)]
mod send_outcome_hold_tests {
    use super::*;

    fn test_conn() -> Connection {
        super::super::semantic::vec_ext::ensure_registered();
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .expect("enable fk");
        super::super::migrations::migrate(&conn).expect("migrate");
        super::super::ensure_runtime_schema(&conn).expect("ensure runtime schema");
        conn
    }

    #[test]
    fn a_due_row_behind_a_hundred_later_ones_is_still_listed_for_a_drain() {
        let conn = test_conn();
        outbox_schedule(&conn, "due", "a@x.com", "raw", 1).unwrap();
        for i in 0..100 {
            outbox_schedule(&conn, &format!("later{i}"), "a@x.com", "raw", i64::MAX - i).unwrap();
        }
        assert_eq!(list_outbox(&conn).unwrap().len(), 100);
        assert!(list_outbox_all(&conn)
            .unwrap()
            .iter()
            .any(|r| r.id == "due"));
    }

    #[test]
    fn failed_park_write_holds_the_id_and_returns_the_error() {
        let r = outbox_record_outcome("hold-1", "uncertain", || Err("db busy".to_string()));
        assert_eq!(r, Err("db busy".to_string()));
        assert!(outbox_send_held("hold-1"));
    }

    #[test]
    fn failed_sent_write_holds_the_id_too() {
        let r = outbox_record_outcome("hold-2", "sent", || Err("closed".to_string()));
        assert!(r.is_err());
        assert!(outbox_send_held("hold-2"));
    }

    #[test]
    fn successful_write_releases_the_hold() {
        assert!(outbox_record_outcome("hold-3", "uncertain", || Ok(())).is_ok());
        assert!(!outbox_send_held("hold-3"));
    }

    #[test]
    fn failed_status_does_not_hold() {
        let _ = outbox_record_outcome("hold-4", "failed", || Err("x".to_string()));
        assert!(!outbox_send_held("hold-4"));
    }

    #[test]
    fn missing_row_is_an_error_for_uncertain_and_sent_not_for_failed() {
        let conn = test_conn();
        assert!(outbox_update_status(&conn, "nope", "uncertain", Some("e")).is_err());
        assert!(outbox_update_status(&conn, "nope", "sent", None).is_err());
        assert!(outbox_update_status(&conn, "nope", "failed", Some("e")).is_ok());
    }

    #[test]
    fn begin_send_moves_the_row_to_sending_and_a_second_claim_is_refused() {
        let conn = test_conn();
        outbox_enqueue(&conn, "b1", "a@x.com", "raw").unwrap();
        outbox_begin_send(&conn, "b1").unwrap();
        let row = list_outbox(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.id == "b1")
            .unwrap();
        assert_eq!(row.status, "sending");
        assert_eq!(row.last_error.as_deref(), Some(SENDING_UNKNOWN_NOTE));
        assert!(outbox_begin_send(&conn, "b1").is_err());
        assert!(outbox_begin_send(&conn, "missing").is_err());
    }

    #[test]
    fn a_failed_row_can_be_claimed_for_a_retry() {
        let conn = test_conn();
        outbox_enqueue(&conn, "b2", "a@x.com", "raw").unwrap();
        outbox_update_status(&conn, "b2", "failed", Some("net")).unwrap();
        outbox_begin_send(&conn, "b2").unwrap();
    }

    #[test]
    fn real_uncertain_park_leaves_row_out_of_queued() {
        let conn = test_conn();
        outbox_enqueue(&conn, "u1", "a@x.com", "raw").unwrap();
        outbox_update_status(&conn, "u1", "uncertain", Some("timeout")).unwrap();
        let row = list_outbox(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.id == "u1")
            .unwrap();
        assert_ne!(row.status, "queued");
    }
}
