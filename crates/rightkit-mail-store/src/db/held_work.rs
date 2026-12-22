//! Mail and label changes that were still waiting in a carried-over store. They are marked once,
//! before the app first uses that store, and then wait for the person: send again, or discard.
//!
//! A held send is a `sending` row whose stored error has the code `carried_over`: no drain, retry
//! sweep, scheduled send or quit drain picks up `sending`, and [`outbox_begin_send`] refuses it.
//! A held label change has no due time, which [`pending_ops_due`] never returns, and the same
//! code. A row that was already `sending` has no such code: its outcome is unknown and it is not
//! listed, released or sent here.

use super::job_tables::{
    outbox_table, pending_ops_table, purge_terminal, scan_live, ST_QUEUED, ST_SENDING,
    ST_SEND_FAILED,
};
use super::*;
use mail_parser::MessageParser;
use rightkit_job_queue::{Expect, JobRecord, JobTable, Transition, CANCELLED};
use serde_json::{json, Value};

/// Settings row that records that this store's waiting work has been marked.
const MARKED_SETTING: &str = "carry_over.queue_held";
const HELD_CODE: &str = "carried_over";
const HELD_NOTE: &str =
    "not sent: waiting since before the data was carried over; check Sent before sending again";

/// One held message, as the person reviews it. `to` and `subject` are empty when the stored
/// message cannot be read.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HeldMessage {
    pub id: String,
    pub account_id: String,
    pub to: String,
    pub subject: String,
    pub scheduled_ms: Option<i64>,
    pub created_ms: i64,
}

/// One held label change. `subject` is the thread's, when the thread is in the mirror.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HeldChange {
    pub id: String,
    pub account_id: String,
    pub thread_id: String,
    pub subject: Option<String>,
    pub op_class: String,
    pub add_labels: Vec<String>,
    pub rem_labels: Vec<String>,
    pub created_ms: i64,
}

/// Everything held, oldest first.
#[derive(Debug, Clone, serde::Serialize)]
pub struct HeldWork {
    pub messages: Vec<HeldMessage>,
    pub changes: Vec<HeldChange>,
}

/// A held message that [`held_send_again`] has released and claimed. Send `rfc822` once, then
/// record the outcome with [`outbox_record_outcome`] and [`outbox_update_status`], as for any
/// claimed row. Do not call [`outbox_begin_send`]: the row is already claimed.
#[derive(Debug, Clone)]
pub struct HeldSend {
    pub id: String,
    pub account_id: String,
    pub rfc822: String,
}

fn has_held_code(rec: &JobRecord) -> bool {
    rec.job
        .error
        .as_ref()
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
        == Some(HELD_CODE)
}

/// Whether an outbox row is a held send.
pub(super) fn is_held_mail(rec: &JobRecord) -> bool {
    rec.job.status == ST_SENDING && has_held_code(rec)
}

fn is_held_change(rec: &JobRecord) -> bool {
    has_held_code(rec) && int(rec, "next_attempt_at").is_none()
}

fn int(rec: &JobRecord, column: &str) -> Option<i64> {
    rec.ext.get(column).and_then(Value::as_i64)
}

fn row_id(rec: &JobRecord) -> String {
    rec.job
        .request_id
        .clone()
        .unwrap_or_else(|| rec.job.job_id.clone())
}

fn apply(
    conn: &Connection,
    table: &JobTable,
    job_id: &str,
    change: &Transition,
) -> Result<(), String> {
    table
        .transition(conn, job_id, Expect::new(), change)
        .map_err(|e| format!("held work: {e}"))?
        .map(|_| ())
        .ok_or_else(|| "held work: row changed".to_string())
}

/// Hold every send and label change that is waiting in this store: queued, scheduled or failed,
/// whatever time it is stamped with (the older app's clock is not evidence). Sends already in
/// `sending` are left as they are.
///
/// The host calls this once after a carry-over, after [`open_default`] or [`open_at`] (their schema
/// migration has by then moved older queue rows into the job tables) and before the connection is
/// published to anything that enqueues or drains. It runs in one transaction with the settings row
/// that records it, so later calls do nothing. On an error nothing is marked: do not publish the
/// connection.
pub fn hold_carried_over(conn: &mut Connection) -> Result<(), String> {
    let tx = rightkit_db::write_txn(conn).map_err(|e| format!("hold carried-over work: {e}"))?;
    if get_setting(&tx, MARKED_SETTING)?.is_some() {
        return Ok(());
    }
    let error = json!({ "code": HELD_CODE, "message": HELD_NOTE });

    let sends = query_map_collect(
        &tx,
        "SELECT job_id FROM outbox WHERE status IN (?1, ?2)",
        params![ST_QUEUED, ST_SEND_FAILED],
        "waiting sends",
        |r| r.get::<_, String>(0),
    )?;
    let hold_send = Transition::to(ST_SENDING)
        .set("next_attempt_at", Value::Null)
        .error(Some(error.clone()));
    for job_id in &sends {
        apply(&tx, outbox_table(), job_id, &hold_send)?;
    }

    let changes = query_map_collect(
        &tx,
        "SELECT job_id FROM pending_ops WHERE status = ?1",
        params![ST_QUEUED],
        "waiting label changes",
        |r| r.get::<_, String>(0),
    )?;
    let hold_change = Transition::keep()
        .set("next_attempt_at", Value::Null)
        .error(Some(error));
    for job_id in &changes {
        apply(&tx, pending_ops_table(), job_id, &hold_change)?;
    }

    set_setting(&tx, MARKED_SETTING, "1")?;
    tx.commit()
        .map_err(|e| format!("commit held carried-over work: {e}"))
}

/// The `To` addresses and the subject of a stored message; empty where they cannot be read.
fn headline(rfc822: &str) -> (String, String) {
    let Some(message) = MessageParser::new().parse_headers(rfc822) else {
        return (String::new(), String::new());
    };
    let to = message
        .to()
        .map(|list| {
            list.mailboxes()
                .filter_map(|m| match (m.name(), m.address()) {
                    (Some(name), Some(address)) => Some(format!("{name} <{address}>")),
                    (name, address) => address.or(name).map(str::to_string),
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    (to, message.subject().unwrap_or_default().to_string())
}

/// Every held message and label change.
pub fn held_list(conn: &Connection) -> Result<HeldWork, String> {
    let mut messages: Vec<HeldMessage> = scan_live(conn, outbox_table())?
        .iter()
        .filter(|rec| is_held_mail(rec))
        .map(|rec| {
            let (to, subject) = headline(rec.ext_str("rfc822").unwrap_or_default());
            HeldMessage {
                id: row_id(rec),
                account_id: rec.ext_str("account_id").unwrap_or_default().to_string(),
                to,
                subject,
                scheduled_ms: int(rec, "send_at"),
                created_ms: int(rec, "created_ms").unwrap_or(0),
            }
        })
        .collect();
    messages.sort_by_key(|m| m.created_ms);

    let mut changes = Vec::new();
    for rec in scan_live(conn, pending_ops_table())?
        .iter()
        .filter(|rec| is_held_change(rec))
    {
        let text = |key: &str| {
            rec.job
                .request
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let labels = |key: &str| {
            rec.job
                .request
                .get(key)
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
                .unwrap_or_default()
        };
        let account_id = rec.ext_str("account_id").unwrap_or_default().to_string();
        let thread_id = text("thread_id");
        let subject = conn
            .query_row(
                "SELECT subject FROM threads WHERE account_id = ?1 AND id = ?2",
                params![account_id, thread_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(|e| format!("held change subject: {e}"))?
            .flatten();
        changes.push(HeldChange {
            id: row_id(rec),
            account_id,
            thread_id,
            subject,
            op_class: rec.job.kind.clone(),
            add_labels: labels("add_labels"),
            rem_labels: labels("rem_labels"),
            created_ms: int(rec, "created_ms").unwrap_or(0),
        });
    }
    changes.sort_by_key(|c| c.created_ms);
    Ok(HeldWork { messages, changes })
}

/// The held row `id` of `kind` ("message" or "change"), or an error for anything else.
fn find_held(
    conn: &Connection,
    kind: &str,
    id: &str,
) -> Result<(&'static JobTable, JobRecord), String> {
    let (table, is_held): (&'static JobTable, fn(&JobRecord) -> bool) = match kind {
        "message" => (outbox_table(), is_held_mail),
        "change" => (pending_ops_table(), is_held_change),
        other => return Err(format!("held work: unknown kind {other}")),
    };
    table
        .find_by_request(conn, id)
        .map_err(|e| format!("held work: {e}"))?
        .filter(is_held)
        .map(|rec| (table, rec))
        .ok_or_else(|| format!("held work: no held {kind} {id}"))
}

/// Release a held row because the person asked for it, in one transaction, so a second call for
/// the same row is an error.
///
/// - `"message"`: the row is released and claimed at once (`sending`, no schedule), so no drain
///   can take it as well. Returns what to send; see [`HeldSend`]. If the app stops before it
///   records the outcome, the row shows as outcome unknown and is never sent automatically.
///   The released row is no longer held, and from here it is an ordinary clicked send. Recorded
///   `sent`, it leaves the queue; `uncertain`, it stays outcome unknown and is never retried;
///   `failed`, it is a failed direct send with its error, listed by [`list_outbox`], which the
///   host's retry sweep and quit drain send again without another click, until
///   [`outbox_begin_send`] refuses it at [`MAX_SEND_ATTEMPTS`] attempts. A host that cannot send after the release records `failed`.
/// - `"change"`: the change becomes due now with no attempts counted, and the next replay takes
///   it. Returns `None`.
pub fn held_send_again(
    conn: &mut Connection,
    kind: &str,
    id: &str,
) -> Result<Option<HeldSend>, String> {
    let tx = rightkit_db::write_txn(conn).map_err(|e| format!("send held work again: {e}"))?;
    let (table, rec) = find_held(&tx, kind, id)?;
    let job_id = rec.job.job_id.as_str();
    let send = if kind == "message" {
        let claim = Transition::to(ST_SENDING)
            .set("send_at", Value::Null)
            .set("next_attempt_at", Value::Null)
            .error(None);
        apply(&tx, table, job_id, &claim)?;
        Some(HeldSend {
            id: row_id(&rec),
            account_id: rec.ext_str("account_id").unwrap_or_default().to_string(),
            rfc822: rec.ext_str("rfc822").unwrap_or_default().to_string(),
        })
    } else {
        let due = Transition::keep()
            .set("next_attempt_at", now_ms())
            .error(None);
        apply(&tx, table, job_id, &due)?;
        // The job table can count an attempt but not reset the count.
        tx.execute(
            "UPDATE pending_ops SET attempts = 0 WHERE job_id = ?1",
            params![job_id],
        )
        .map_err(|e| format!("reset held change attempts: {e}"))?;
        None
    };
    tx.commit()
        .map_err(|e| format!("commit held work release: {e}"))?;
    Ok(send)
}

/// Remove a held row (`kind` is "message" or "change"). A row that is not held is an error.
pub fn held_discard(conn: &mut Connection, kind: &str, id: &str) -> Result<(), String> {
    let tx = rightkit_db::write_txn(conn).map_err(|e| format!("discard held work: {e}"))?;
    let (table, rec) = find_held(&tx, kind, id)?;
    apply(&tx, table, &rec.job.job_id, &Transition::to(CANCELLED))?;
    purge_terminal(&tx, table, &rec.job.job_id)?;
    tx.commit()
        .map_err(|e| format!("commit held work discard: {e}"))
}
