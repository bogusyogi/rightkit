use super::job_tables::{pending_ops_table, purge_terminal, scan_due, scan_live};
use super::*;
use rightkit_job_queue::{Expect, Ext, NewJob, SubmitOptions, Transition};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct PendingOpRow {
    pub id: String,
    pub op_class: String,
    pub thread_id: String,
    pub add_labels: Vec<String>,
    pub rem_labels: Vec<String>,
    /// The only messages the op applies to; empty means every message of the thread.
    pub message_ids: Vec<String>,
}

/// A queued label change limited to some messages of a thread.
#[derive(Clone, Copy)]
pub struct MessagesOp<'a> {
    pub action: &'a str,
    pub thread_id: &'a str,
    pub add_labels: &'a [&'a str],
    pub rem_labels: &'a [&'a str],
    pub message_ids: &'a [&'a str],
}

fn labels(request: &Value, key: &str) -> Vec<String> {
    serde_json::from_value::<Vec<String>>(request.get(key).cloned().unwrap_or(Value::Null))
        .unwrap_or_default()
}

/// Enqueue a durable mutation so it can be replayed when the network is back.
/// Idempotent: a second enqueue with the same id is ignored.
pub fn pending_ops_enqueue(
    conn: &Connection,
    id: &str,
    account_id: &str,
    action: &str,
    thread_id: &str,
    add_labels: &[&str],
    rem_labels: &[&str],
) -> Result<(), String> {
    let op = MessagesOp {
        action,
        thread_id,
        add_labels,
        rem_labels,
        message_ids: &[],
    };
    pending_ops_enqueue_messages(conn, id, account_id, &op)
}

/// [`pending_ops_enqueue`] for the named messages of a thread only.
pub fn pending_ops_enqueue_messages(
    conn: &Connection,
    id: &str,
    account_id: &str,
    op: &MessagesOp<'_>,
) -> Result<(), String> {
    let now = now_ms();
    let mut ext = Ext::new();
    ext.insert("account_id".into(), json!(account_id));
    ext.insert("created_ms".into(), json!(now));
    ext.insert("next_attempt_at".into(), json!(now));
    let job = NewJob {
        request_id: Some(id.to_string()),
        kind: "label_modify".into(),
        request: json!({
            "action": op.action,
            "thread_id": op.thread_id,
            "add_labels": op.add_labels,
            "rem_labels": op.rem_labels,
            "message_ids": op.message_ids,
        }),
    };
    pending_ops_table()
        .enqueue(conn, &job, &ext, &SubmitOptions::default())
        .map(|_| ())
        .map_err(|e| format!("pending_ops enqueue: {e}"))
}

/// Fetch up to `limit` due pending ops for replay under an attempt cap.
/// Only selects by account (scheduler replays per account/lease).
pub fn pending_ops_due(
    conn: &Connection,
    account_id: &str,
    max_attempts: i64,
    limit: i64,
) -> Result<Vec<PendingOpRow>, String> {
    let recs = scan_due(conn, pending_ops_table()).map_err(|e| format!("pending_ops_due: {e}"))?;
    Ok(recs
        .into_iter()
        .filter(|r| r.ext_str("account_id") == Some(account_id) && r.job.attempts < max_attempts)
        .take(usize::try_from(limit).unwrap_or(0))
        .map(|r| PendingOpRow {
            id: r
                .job
                .request_id
                .clone()
                .unwrap_or_else(|| r.job.job_id.clone()),
            op_class: r.job.kind.clone(),
            thread_id: r
                .job
                .request
                .get("thread_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            add_labels: labels(&r.job.request, "add_labels"),
            rem_labels: labels(&r.job.request, "rem_labels"),
            message_ids: labels(&r.job.request, "message_ids"),
        })
        .collect())
}

/// Whether a queued change, due or not, still has to take `INBOX` off this message in Gmail.
pub(super) fn inbox_removal_queued(
    conn: &Connection,
    account_id: &str,
    thread_id: &str,
    message_id: &str,
) -> Result<bool, String> {
    let recs = scan_live(conn, pending_ops_table()).map_err(|e| format!("queued changes: {e}"))?;
    Ok(recs.iter().any(|r| {
        let ids = labels(&r.job.request, "message_ids");
        r.ext_str("account_id") == Some(account_id)
            && r.job.request.get("thread_id").and_then(Value::as_str) == Some(thread_id)
            && (ids.is_empty() || ids.iter().any(|id| id == message_id))
            && labels(&r.job.request, "rem_labels")
                .iter()
                .any(|label| label == "INBOX")
    }))
}

/// Bump attempt count after a failed replay attempt.
pub fn pending_ops_bump_attempt(conn: &Connection, id: &str) -> Result<(), String> {
    let table = pending_ops_table();
    let Some(rec) = table
        .find_by_request(conn, id)
        .map_err(|e| format!("pending_ops bump: {e}"))?
    else {
        return Ok(());
    };
    table
        .transition(
            conn,
            &rec.job.job_id,
            Expect::new(),
            &Transition::keep().count_attempt(),
        )
        .map(|_| ())
        .map_err(|e| format!("pending_ops bump: {e}"))
}

/// Remove a pending op after a successful replay.
pub fn pending_ops_remove(conn: &Connection, id: &str) -> Result<(), String> {
    let table = pending_ops_table();
    let Some(rec) = table
        .find_by_request(conn, id)
        .map_err(|e| format!("pending_ops remove: {e}"))?
    else {
        return Ok(());
    };
    table
        .complete(conn, &rec.job.job_id, Expect::new(), &json!({}))
        .map_err(|e| format!("pending_ops remove: {e}"))?;
    purge_terminal(conn, table, &rec.job.job_id)
}
