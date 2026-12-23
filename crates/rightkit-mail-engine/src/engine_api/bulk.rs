//! Group 14, bulk label changes and thread extras (engine-split Move 8): `mail.bulk_action`,
//! `mail.relabel`, `mail.thread_labels`, `mail.list_aliases`, `mail.snooze_thread` and
//! `mail.unsnooze_thread`. They moved from `commands/mail/bulk.rs`, whose commands now only
//! forward, with the same guard classes, audit actions, pending-op retry and local state
//! changes. Remote writes are attempted first; on failure each thread is enqueued in
//! `pending_ops` for retry, then local state is updated optimistically so the UI reflects the
//! intent without waiting for the remote round trip to succeed.
//!
//! UI-free: the Gmail call goes through `modify_labels_if_configured` (`mutations.rs`), which
//! uses `ctx.remote()`, so tests substitute a fake and never reach the credential store.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use serde::Deserialize;
use serde_json::Value;

use super::creds::read_creds_from_conn;
use super::mutations::modify_labels_if_configured;
use super::settings::{block_on, workspace_creds};
use super::{finish, guard_on_writer, new_id, parse, EngineCtx, EngineError, Handler};
use crate::db;
use crate::runtime::timing::record;
use crate::safety::MutationClass;

pub(crate) const BULK_ACTION: &str = "mail.bulk_action";
pub(crate) const RELABEL: &str = "mail.relabel";
pub(crate) const THREAD_LABELS: &str = "mail.thread_labels";
pub(crate) const LIST_ALIASES: &str = "mail.list_aliases";
pub(crate) const SNOOZE_THREAD: &str = "mail.snooze_thread";
pub(crate) const UNSNOOZE_THREAD: &str = "mail.unsnooze_thread";

// Timing labels match the repository layer's, so existing timing greps hold.
const OP_SNOOZE_THREAD: &str = "snooze_thread";
const OP_UNSNOOZE_THREAD: &str = "unsnooze_thread";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 6] = [
        (BULK_ACTION, bulk_action as Handler),
        (RELABEL, relabel as Handler),
        (THREAD_LABELS, thread_labels as Handler),
        (LIST_ALIASES, list_aliases as Handler),
        (SNOOZE_THREAD, snooze_thread as Handler),
        (UNSNOOZE_THREAD, unsnooze_thread as Handler),
    ];
    super::register_methods(table, methods);
}

#[derive(Clone, Deserialize)]
struct ThreadRef {
    account_id: String,
    thread_id: String,
}

/// Translate a bulk action name into (mutation class, labels to add, labels to
/// remove). Returns None for an unknown action.
pub(crate) fn action_spec(
    action: &str,
) -> Option<(
    MutationClass,
    &'static [&'static str],
    &'static [&'static str],
)> {
    use MutationClass::{ReversibleMutation, SafeMutation};
    Some(match action {
        "archive" => (ReversibleMutation, &[], &["INBOX"]),
        "unarchive" => (ReversibleMutation, &["INBOX"], &[]),
        "trash" => (ReversibleMutation, &["TRASH"], &["INBOX"]),
        "untrash" => (ReversibleMutation, &["INBOX"], &["TRASH"]),
        "read" => (SafeMutation, &[], &["UNREAD"]),
        "unread" => (SafeMutation, &["UNREAD"], &[]),
        "star" => (SafeMutation, &["STARRED"], &[]),
        "unstar" => (SafeMutation, &[], &["STARRED"]),
        "spam" => (ReversibleMutation, &["SPAM"], &["INBOX"]),
        "unspam" => (ReversibleMutation, &["INBOX"], &["SPAM"]),
        _ => return None,
    })
}

/// Apply a bulk action's optimistic LOCAL state change to one thread, mirroring
/// the remote label change so the folder views update before the next sync.
/// One transaction, so a failure never leaves a thread out of the Inbox without
/// its TRASH or SPAM label.
pub(crate) fn apply_local_action(
    conn: &rightkit_db::rusqlite::Connection,
    action: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<(), String> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("bulk {action}: {e}"))?;
    apply_labels(&tx, action, account_id, thread_id)?;
    tx.commit().map_err(|e| format!("bulk {action}: {e}"))
}

fn apply_labels(
    conn: &rightkit_db::rusqlite::Connection,
    action: &str,
    account_id: &str,
    thread_id: &str,
) -> Result<(), String> {
    match action {
        "archive" => db::local_drop_label(conn, account_id, thread_id, "INBOX"),
        "unarchive" => db::local_add_label(conn, account_id, thread_id, "INBOX"),
        "trash" => {
            // Drop INBOX (the normal "move to Trash" semantics for inbox mail)
            // AND drop DRAFT (L15: drafts have no INBOX label, so without
            // dropping DRAFT here the thread would stay visible in the Drafts
            // folder after trashing — the user reports "delete draft did
            // nothing"). `local_drop_label` is a no-op when the label is
            // absent, so this stays safe for non-draft threads.
            db::local_drop_label(conn, account_id, thread_id, "INBOX")?;
            db::local_drop_label(conn, account_id, thread_id, "DRAFT")?;
            db::local_add_label(conn, account_id, thread_id, "TRASH")
        }
        "untrash" => {
            db::local_drop_label(conn, account_id, thread_id, "TRASH")?;
            db::local_add_label(conn, account_id, thread_id, "INBOX")
        }
        "read" => db::set_thread_read(conn, account_id, thread_id),
        "unread" => db::set_thread_unread(conn, account_id, thread_id),
        "star" => {
            db::local_add_label(conn, account_id, thread_id, "STARRED")?;
            db::set_thread_starred(conn, account_id, thread_id, true)
        }
        "unstar" => {
            db::local_drop_label(conn, account_id, thread_id, "STARRED")?;
            db::set_thread_starred(conn, account_id, thread_id, false)
        }
        "spam" => {
            db::local_drop_label(conn, account_id, thread_id, "INBOX")?;
            db::local_add_label(conn, account_id, thread_id, "SPAM")
        }
        "unspam" => {
            db::local_drop_label(conn, account_id, thread_id, "SPAM")?;
            db::local_add_label(conn, account_id, thread_id, "INBOX")
        }
        _ => Err(format!("unknown bulk action: {action}")),
    }
}

/// One account's share of a selection.
#[derive(Default)]
struct AccountBatch {
    ids: Vec<String>,
    refs: Vec<ThreadRef>,
}

type Gathered = (Option<(String, String)>, HashMap<String, AccountBatch>);

/// Guard once per distinct account_id via a brief writer lock (`guard_on_writer`): its audit-log
/// INSERT silently no-ops on the reader (query_only).
fn guard_each_account(
    ctx: &EngineCtx,
    refs: &[ThreadRef],
    class: MutationClass,
    action: &str,
) -> Result<(), String> {
    let mut guarded: HashSet<&str> = HashSet::new();
    for r in refs {
        if guarded.insert(r.account_id.as_str()) {
            guard_on_writer(ctx.state(), class, action, Some(&r.account_id))?;
        }
    }
    Ok(())
}

/// Per account, the message ids and thread refs of a selection. A failed id lookup is an error:
/// an empty list would skip the Gmail change and its retry while local labels still moved.
fn batch_by_account(
    conn: &rightkit_db::rusqlite::Connection,
    refs: &[ThreadRef],
) -> Result<HashMap<String, AccountBatch>, String> {
    let mut batches: HashMap<String, AccountBatch> = HashMap::new();
    for r in refs {
        let ids = db::thread_message_ids(conn, &r.account_id, &r.thread_id)?;
        let batch = batches.entry(r.account_id.clone()).or_default();
        batch.ids.extend(ids);
        batch.refs.push(r.clone());
    }
    Ok(batches)
}

/// Credentials and the per-account batches, off the reader so the writer
/// is never held across the network round trip.
fn gather(ctx: &EngineCtx, op: &'static str, refs: &[ThreadRef]) -> Result<Gathered, String> {
    ctx.read(op, |conn| {
        let batches = batch_by_account(conn, refs)?;
        Ok((read_creds_from_conn(conn), batches))
    })
}

#[derive(Deserialize)]
struct BulkParams {
    refs: Vec<ThreadRef>,
    action: String,
}

/// Apply one reversible/safe action to many threads (multi-select bulk ops: archive / trash /
/// restore / mark read / unread). Selection can span accounts; each account's messages get a
/// single batchModify so 50 selected threads cost one remote call per account, not 50.
fn bulk_action(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: BulkParams = parse(BULK_ACTION, params)?;
    finish(bulk(ctx, &p))
}

fn bulk(ctx: &EngineCtx, p: &BulkParams) -> Result<(), String> {
    let (class, add, remove) =
        action_spec(&p.action).ok_or_else(|| format!("unknown bulk action: {}", p.action))?;
    if p.refs.is_empty() {
        return Ok(());
    }
    guard_each_account(
        ctx,
        &p.refs,
        class,
        &format!("{} x{}", p.action, p.refs.len()),
    )?;
    let (creds, batches) = gather(ctx, "bulk_action", &p.refs)?;
    for (account_id, batch) in &batches {
        let remote_ok =
            modify_labels_if_configured(ctx, creds.clone(), account_id, &batch.ids, add, remove)
                .inspect_err(|e| {
                    eprintln!("[bulk_action({})] Gmail label change failed: {e}", p.action)
                })
                .is_ok();
        let account_refs = &batch.refs;
        ctx.write(|conn| {
            if !remote_ok {
                for r in account_refs {
                    let op_id = new_id();
                    if let Err(e) = db::pending_ops_enqueue(
                        conn,
                        &op_id,
                        &r.account_id,
                        &p.action,
                        &r.thread_id,
                        add,
                        remove,
                    ) {
                        eprintln!(
                            "[bulk_action({})] failed to enqueue pending_op for thread {}: {e}",
                            p.action, r.thread_id
                        );
                    }
                }
            }
            for r in account_refs {
                apply_local_action(conn, &p.action, &r.account_id, &r.thread_id)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct RelabelParams {
    refs: Vec<ThreadRef>,
    add_labels: Vec<String>,
    remove_labels: Vec<String>,
}

/// Apply arbitrary label add/remove to threads — Move to (add label + remove INBOX) and Label as
/// (add label). Remote batchModify succeeds first, then local labels are updated. Reversible
/// when it removes INBOX, else Safe.
fn relabel(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: RelabelParams = parse(RELABEL, params)?;
    finish(relabel_threads(ctx, &p))
}

fn relabel_threads(ctx: &EngineCtx, p: &RelabelParams) -> Result<(), String> {
    if p.refs.is_empty() {
        return Ok(());
    }
    let class = if p.remove_labels.iter().any(|l| l == "INBOX") {
        MutationClass::ReversibleMutation
    } else {
        MutationClass::SafeMutation
    };
    let add: Vec<&str> = p.add_labels.iter().map(|s| s.as_str()).collect();
    let remove: Vec<&str> = p.remove_labels.iter().map(|s| s.as_str()).collect();
    guard_each_account(ctx, &p.refs, class, "relabel")?;
    let (creds, batches) = gather(ctx, "relabel", &p.refs)?;
    for (account_id, batch) in &batches {
        let remote_ok =
            modify_labels_if_configured(ctx, creds.clone(), account_id, &batch.ids, &add, &remove)
                .inspect_err(|e| eprintln!("[relabel] Gmail label change failed: {e}"))
                .is_ok();
        let account_refs = &batch.refs;
        ctx.write(|conn| {
            if !remote_ok {
                for r in account_refs {
                    let op_id = new_id();
                    if let Err(e) = db::pending_ops_enqueue(
                        conn,
                        &op_id,
                        &r.account_id,
                        "relabel",
                        &r.thread_id,
                        &add,
                        &remove,
                    ) {
                        eprintln!(
                            "[relabel] failed to enqueue pending_op for thread {}: {e}",
                            r.thread_id
                        );
                    }
                }
            }
            for r in account_refs {
                for l in &p.add_labels {
                    db::local_add_label(conn, &r.account_id, &r.thread_id, l)?;
                }
                for l in &p.remove_labels {
                    db::local_drop_label(conn, &r.account_id, &r.thread_id, l)?;
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// The labels carried by a thread, for the reader's label chips.
fn thread_labels(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ThreadRef = parse(THREAD_LABELS, params)?;
    finish(ctx.read("thread_labels", |c| {
        db::thread_label_list(c, &p.account_id, &p.thread_id)
    }))
}

#[derive(Deserialize)]
struct AccountParams {
    account_id: String,
}

/// The account's send-as aliases from Gmail.
fn list_aliases(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AccountParams = parse(LIST_ALIASES, params)?;
    finish(aliases(ctx, &p.account_id))
}

fn aliases(ctx: &EngineCtx, account_id: &str) -> Result<Vec<crate::gmail::SendAsInfo>, String> {
    let (cid, secret, refresh) = workspace_creds(ctx, account_id)?;
    block_on(crate::gmail::list_send_as(&cid, &secret, &refresh))
}

#[derive(Deserialize)]
struct SnoozeParams {
    account_id: String,
    thread_id: String,
    until_ms: i64,
}

fn snooze_thread(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: SnoozeParams = parse(SNOOZE_THREAD, params)?;
    let started = Instant::now();
    let out = ctx.write(|c| db::snooze_thread(c, &p.account_id, &p.thread_id, p.until_ms));
    record(OP_SNOOZE_THREAD, started);
    finish(out)
}

fn unsnooze_thread(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ThreadRef = parse(UNSNOOZE_THREAD, params)?;
    let started = Instant::now();
    let out = ctx.write(|c| db::unsnooze_thread(c, &p.account_id, &p.thread_id));
    record(OP_UNSNOOZE_THREAD, started);
    finish(out)
}
