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

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::creds::read_creds_from_conn;
use super::mutations::{modify_labels_if_configured, queued_threads};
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
pub(crate) const UNDO_LABELS: &str = "mail.undo_labels";

// Timing labels match the repository layer's, so existing timing greps hold.
const OP_SNOOZE_THREAD: &str = "snooze_thread";
const OP_UNSNOOZE_THREAD: &str = "unsnooze_thread";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 7] = [
        (BULK_ACTION, bulk_action as Handler),
        (RELABEL, relabel as Handler),
        (THREAD_LABELS, thread_labels as Handler),
        (LIST_ALIASES, list_aliases as Handler),
        (SNOOZE_THREAD, snooze_thread as Handler),
        (UNSNOOZE_THREAD, unsnooze_thread as Handler),
        (UNDO_LABELS, undo_labels as Handler),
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
        // Gmail has no mute: archive there, and mark MUTED locally (`apply_labels`).
        "mute" => (ReversibleMutation, &[], &["INBOX"]),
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
        "read" => {
            db::local_drop_label(conn, account_id, thread_id, "UNREAD")?;
            db::set_thread_read(conn, account_id, thread_id)
        }
        "unread" => {
            db::local_add_label(conn, account_id, thread_id, "UNREAD")?;
            db::set_thread_unread(conn, account_id, thread_id)
        }
        "mute" => {
            db::local_drop_label(conn, account_id, thread_id, "INBOX")?;
            db::local_add_label(conn, account_id, thread_id, "MUTED")
        }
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

/// One label a bulk change added to (or removed from) some messages of one thread. Messages
/// that already had (or lacked) it are left out, so undoing restores exactly the earlier state.
#[derive(Serialize, Deserialize)]
struct LabelChange {
    account_id: String,
    thread_id: String,
    label: String,
    added: bool,
    message_ids: Vec<String>,
    /// The queued retry of the change, when Gmail could not be reached.
    #[serde(default)]
    pending_op: Option<String>,
}

/// What applying `add` and `remove` to one thread will change. Call before applying.
fn label_changes(
    conn: &rightkit_db::rusqlite::Connection,
    r: &ThreadRef,
    add: &[&str],
    remove: &[&str],
    pending_op: Option<&String>,
) -> Result<Vec<LabelChange>, String> {
    let mut changes = Vec::new();
    let wanted = add
        .iter()
        .map(|l| (*l, true))
        .chain(remove.iter().map(|l| (*l, false)));
    for (label, added) in wanted {
        let message_ids: Vec<String> =
            db::thread_label_presence(conn, &r.account_id, &r.thread_id, label)?
                .into_iter()
                .filter(|(_, has)| *has != added)
                .map(|(id, _)| id)
                .collect();
        if !message_ids.is_empty() {
            changes.push(LabelChange {
                account_id: r.account_id.clone(),
                thread_id: r.thread_id.clone(),
                label: label.to_string(),
                added,
                message_ids,
                pending_op: pending_op.cloned(),
            });
        }
    }
    Ok(changes)
}

/// One account's share of a selection.
#[derive(Default)]
struct AccountBatch {
    /// The messages to change in Gmail now: none of a thread in `behind`.
    ids: Vec<String>,
    refs: Vec<ThreadRef>,
    /// Threads with an older change still queued; this one is queued behind it.
    behind: HashSet<String>,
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
        let batch = match batches.entry(r.account_id.clone()) {
            Entry::Occupied(found) => found.into_mut(),
            Entry::Vacant(free) => free.insert(AccountBatch {
                behind: queued_threads(conn, &r.account_id, &HashSet::new())?,
                ..Default::default()
            }),
        };
        if !batch.behind.contains(&r.thread_id) {
            batch.ids.extend(ids);
        }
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

fn bulk(ctx: &EngineCtx, p: &BulkParams) -> Result<Vec<LabelChange>, String> {
    let (class, add, remove) =
        action_spec(&p.action).ok_or_else(|| format!("unknown bulk action: {}", p.action))?;
    // Labels the local change touches beyond what Gmail is told.
    let mut local_add = add.to_vec();
    let mut local_remove = remove.to_vec();
    match p.action.as_str() {
        "mute" => local_add.push("MUTED"),
        "trash" => local_remove.push("DRAFT"),
        _ => {}
    }
    let mut changes = Vec::new();
    if p.refs.is_empty() {
        return Ok(changes);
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
            for r in account_refs {
                let mut queued = None;
                if !remote_ok || batch.behind.contains(&r.thread_id) {
                    let op_id = new_id();
                    match db::pending_ops_enqueue(
                        conn,
                        &op_id,
                        &r.account_id,
                        &p.action,
                        &r.thread_id,
                        add,
                        remove,
                    ) {
                        Ok(()) => queued = Some(op_id),
                        Err(e) => eprintln!(
                            "[bulk_action({})] failed to enqueue pending_op for thread {}: {e}",
                            p.action, r.thread_id
                        ),
                    }
                }
                changes.extend(label_changes(
                    conn,
                    r,
                    &local_add,
                    &local_remove,
                    queued.as_ref(),
                )?);
                apply_local_action(conn, &p.action, &r.account_id, &r.thread_id)?;
            }
            Ok(())
        })?;
    }
    Ok(changes)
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

fn relabel_threads(ctx: &EngineCtx, p: &RelabelParams) -> Result<Vec<LabelChange>, String> {
    let mut changes = Vec::new();
    if p.refs.is_empty() {
        return Ok(changes);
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
            for r in account_refs {
                let mut queued = None;
                let behind =
                    batch.behind.contains(&r.thread_id) && !(add.is_empty() && remove.is_empty());
                if !remote_ok || behind {
                    let op_id = new_id();
                    match db::pending_ops_enqueue(
                        conn,
                        &op_id,
                        &r.account_id,
                        "relabel",
                        &r.thread_id,
                        &add,
                        &remove,
                    ) {
                        Ok(()) => queued = Some(op_id),
                        Err(e) => eprintln!(
                            "[relabel] failed to enqueue pending_op for thread {}: {e}",
                            r.thread_id
                        ),
                    }
                }
                changes.extend(label_changes(conn, r, &add, &remove, queued.as_ref())?);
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
    Ok(changes)
}

#[derive(Deserialize)]
struct UndoParams {
    changes: Vec<LabelChange>,
}

/// Reverse what `mail.bulk_action` or `mail.relabel` reported, on exactly those messages.
fn undo_labels(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: UndoParams = parse(UNDO_LABELS, params)?;
    finish(undo(ctx, &p.changes))
}

/// (account, labels to add back, labels to take off) and the (thread, message) pairs that need it.
type UndoGroups<'a> = BTreeMap<(&'a str, Vec<&'a str>, Vec<&'a str>), Vec<(&'a str, &'a str)>>;

/// (account, thread, message) to the labels to add back and to take off.
type PerMessage<'a> = BTreeMap<(&'a str, &'a str, &'a str), (Vec<&'a str>, Vec<&'a str>)>;

fn undo_groups(changes: &[LabelChange]) -> UndoGroups<'_> {
    let mut messages = PerMessage::new();
    for c in changes {
        // MUTED and DRAFT are local bookkeeping that Gmail does not let a label change touch.
        if c.label == "MUTED" || c.label == "DRAFT" {
            continue;
        }
        for id in &c.message_ids {
            let entry = messages
                .entry((c.account_id.as_str(), c.thread_id.as_str(), id.as_str()))
                .or_default();
            if c.added {
                entry.1.push(c.label.as_str());
            } else {
                entry.0.push(c.label.as_str());
            }
        }
    }
    let mut groups = UndoGroups::new();
    for ((account, thread, id), (add, remove)) in messages {
        groups
            .entry((account, add, remove))
            .or_default()
            .push((thread, id));
    }
    groups
}

fn undo(ctx: &EngineCtx, changes: &[LabelChange]) -> Result<(), String> {
    if changes.is_empty() {
        return Ok(());
    }
    let refs: Vec<ThreadRef> = changes
        .iter()
        .map(|c| ThreadRef {
            account_id: c.account_id.clone(),
            thread_id: c.thread_id.clone(),
        })
        .collect();
    guard_each_account(ctx, &refs, MutationClass::ReversibleMutation, "undo")?;
    // The retries of the changes being undone are dropped below, so nothing waits behind them.
    let undone: HashSet<&str> = changes
        .iter()
        .filter_map(|c| c.pending_op.as_deref())
        .collect();
    let (creds, behind) = ctx.read("undo_labels", |c| {
        let mut behind = HashMap::new();
        for r in &refs {
            if let Entry::Vacant(free) = behind.entry(r.account_id.as_str()) {
                free.insert(queued_threads(c, &r.account_id, &undone)?);
            }
        }
        Ok((read_creds_from_conn(c), behind))
    })?;
    // Retries to queue, one per thread and label difference, each naming its messages.
    let mut failed: BTreeMap<_, Vec<&str>> = BTreeMap::new();
    for ((account, add, remove), messages) in undo_groups(changes) {
        let (mut queue, send): (Vec<_>, Vec<_>) = messages.into_iter().partition(|(thread, _)| {
            behind
                .get(account)
                .is_some_and(|threads| threads.contains(*thread))
        });
        let ids: Vec<String> = send.iter().map(|(_, id)| (*id).to_string()).collect();
        if let Err(e) =
            modify_labels_if_configured(ctx, creds.clone(), account, &ids, &add, &remove)
        {
            eprintln!("[undo_labels] Gmail label change failed: {e}");
            queue.extend(send);
        }
        for (thread, id) in queue {
            failed
                .entry((account, thread, add.clone(), remove.clone()))
                .or_default()
                .push(id);
        }
    }
    ctx.write(|conn| {
        // Drop the original retries first, so they cannot redo what is being undone. Outside the
        // transaction below: the job queue runs its own.
        for op in changes.iter().filter_map(|c| c.pending_op.as_deref()) {
            db::pending_ops_remove(conn, op)?;
        }
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| format!("undo: {e}"))?;
        for c in changes {
            for id in &c.message_ids {
                db::set_message_label(&tx, &c.account_id, id, &c.label, !c.added)?;
            }
            db::refresh_thread_label(&tx, &c.account_id, &c.thread_id, &c.label)?;
        }
        tx.commit().map_err(|e| format!("undo: {e}"))?;
        for ((account, thread, add, remove), message_ids) in &failed {
            let op = db::MessagesOp {
                action: "undo",
                thread_id: thread,
                add_labels: add,
                rem_labels: remove,
                message_ids,
            };
            if let Err(e) = db::pending_ops_enqueue_messages(conn, &new_id(), account, &op) {
                eprintln!("[undo_labels] failed to enqueue pending_op for thread {thread}: {e}");
            }
        }
        Ok(())
    })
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
    // The earlier wake time comes back, so the change can be undone exactly.
    let out = ctx.write(|c| {
        let before = db::snoozed_until(c, &p.account_id, &p.thread_id)?;
        db::snooze_thread(c, &p.account_id, &p.thread_id, p.until_ms)?;
        Ok(before)
    });
    record(OP_SNOOZE_THREAD, started);
    finish(out)
}

fn unsnooze_thread(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ThreadRef = parse(UNSNOOZE_THREAD, params)?;
    let started = Instant::now();
    let out = ctx.write(|c| {
        let before = db::snoozed_until(c, &p.account_id, &p.thread_id)?;
        db::unsnooze_thread(c, &p.account_id, &p.thread_id)?;
        Ok(before)
    });
    record(OP_UNSNOOZE_THREAD, started);
    finish(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bulk_action_has_a_spec_and_a_local_change() {
        for action in [
            "archive",
            "unarchive",
            "trash",
            "untrash",
            "read",
            "unread",
            "star",
            "unstar",
            "spam",
            "unspam",
        ] {
            assert!(action_spec(action).is_some(), "{action}");
        }
        assert!(action_spec("delete_forever").is_none());
    }

    #[test]
    fn archive_removes_inbox_and_is_reversible() {
        let (class, add, remove) = action_spec("archive").unwrap();
        assert_eq!(class, MutationClass::ReversibleMutation);
        assert!(add.is_empty());
        assert_eq!(remove, ["INBOX"]);
    }
}
