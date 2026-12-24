//! Group 2, mutations: `get_thread` (fetches missing bodies from Gmail and
//! writes them back) and the thread-state mutations (mark read/unread,
//! archive, trash, mute, unmute). Each moved from `commands/mail.rs` with the
//! same gate, guard, audit class, pending-op retry and timing labels.
//!
//! Handlers are synchronous and run on the blocking pool; the Gmail and
//! credential-store calls go through `ctx.remote()`, so tests substitute a fake.

use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use std::time::Instant;

use super::creds::read_creds_from_conn;
use super::{
    finish, guard_on_writer, new_id, parse, EngineCtx, EngineError, Handler,
    AUTO_CHECKPOINT_WAL_THRESHOLD_BYTES,
};
use crate::db;
use crate::runtime::timing::record;
use crate::safety::MutationClass;

pub(crate) const GET_THREAD: &str = "mail.get_thread";
pub(crate) const MARK_THREAD_READ: &str = "mail.mark_thread_read";
pub(crate) const MARK_THREAD_UNREAD: &str = "mail.mark_thread_unread";
pub(crate) const ARCHIVE_THREAD: &str = "mail.archive_thread";
pub(crate) const TRASH_THREAD: &str = "mail.trash_thread";
pub(crate) const MUTE_THREAD: &str = "mail.mute_thread";
pub(crate) const UNMUTE_THREAD: &str = "mail.unmute_thread";

// Timing labels match the repository layer's, so existing timing greps hold.
const OP_THREAD_MESSAGE_IDS: &str = "thread_message_ids";
const OP_MESSAGES_MISSING_BODY: &str = "messages_missing_body";
const OP_GET_SETTING: &str = "get_setting";
const OP_APPLY_SEARCH_MESSAGES: &str = "apply_search_messages";
const OP_CHECKPOINT_WAL_IF_LARGE: &str = "checkpoint_wal_if_large";
const OP_GET_THREAD_MESSAGES: &str = "get_thread_messages";
const OP_LOCAL_ADD_LABEL: &str = "local_add_label";
const OP_LOCAL_DROP_LABEL: &str = "local_drop_label";
const OP_SET_THREAD_READ: &str = "set_thread_read";
const OP_SET_THREAD_UNREAD: &str = "set_thread_unread";
const OP_PENDING_OPS_ENQUEUE: &str = "pending_ops_enqueue";

pub(super) fn methods() -> Vec<(&'static str, Handler)> {
    vec![
        (GET_THREAD, get_thread as Handler),
        (MARK_THREAD_READ, mark_thread_read as Handler),
        (MARK_THREAD_UNREAD, mark_thread_unread as Handler),
        (ARCHIVE_THREAD, archive_thread as Handler),
        (TRASH_THREAD, trash_thread as Handler),
        (MUTE_THREAD, mute_thread as Handler),
        (UNMUTE_THREAD, unmute_thread as Handler),
    ]
}

#[derive(Deserialize)]
struct ThreadRef {
    account_id: String,
    thread_id: String,
}

fn timed<T>(op: &'static str, f: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let out = f();
    record(op, started);
    out
}

// ─── Local writes (repository-layer labels) ────────────────────────────────

fn set_read(ctx: &EngineCtx, a: &str, t: &str) -> Result<(), String> {
    timed(OP_SET_THREAD_READ, || {
        ctx.write(|c| db::set_thread_read(c, a, t))
    })
}

fn set_unread(ctx: &EngineCtx, a: &str, t: &str) -> Result<(), String> {
    timed(OP_SET_THREAD_UNREAD, || {
        ctx.write(|c| db::set_thread_unread(c, a, t))
    })
}

fn drop_label(ctx: &EngineCtx, a: &str, t: &str, label: &str) -> Result<(), String> {
    timed(OP_LOCAL_DROP_LABEL, || {
        ctx.write(|c| db::local_drop_label(c, a, t, label))
    })
}

/// Swap INBOX for `marker` in one transaction, so a failure never leaves the
/// thread out of the Inbox without its marker.
fn swap_inbox_for(
    conn: &rightkit_db::rusqlite::Connection,
    a: &str,
    t: &str,
    marker: &str,
) -> Result<(), String> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("label change: {e}"))?;
    db::local_drop_label(&tx, a, t, "INBOX")?;
    db::local_add_label(&tx, a, t, marker)?;
    tx.commit().map_err(|e| format!("label change: {e}"))
}

fn move_out_of_inbox(ctx: &EngineCtx, a: &str, t: &str, marker: &str) -> Result<(), String> {
    timed(OP_LOCAL_ADD_LABEL, || {
        ctx.write(|c| swap_inbox_for(c, a, t, marker))
    })
}

/// Queue a Gmail label change for retry. A failed enqueue is logged, never
/// surfaced: the local change still lands.
fn enqueue_retry(
    ctx: &EngineCtx,
    caller: &str,
    a: &str,
    action: &str,
    t: &str,
    add: &[&str],
    remove: &[&str],
) {
    let op_id = new_id();
    let queued = timed(OP_PENDING_OPS_ENQUEUE, || {
        ctx.write(|c| db::pending_ops_enqueue(c, &op_id, a, action, t, add, remove))
    });
    if let Err(e) = queued {
        eprintln!("[{caller}] failed to enqueue pending_op: {e}");
    }
}

/// The threads of `account_id` with a Gmail label change still queued, leaving out the ops in
/// `except`. A later change of such a thread is queued behind it: sent now, it would be undone
/// when the older one is replayed.
pub(super) fn queued_threads(
    conn: &rightkit_db::rusqlite::Connection,
    account_id: &str,
    except: &HashSet<&str>,
) -> Result<HashSet<String>, String> {
    let max = crate::sync::MAX_PENDING_OP_ATTEMPTS;
    Ok(db::pending_ops_due(conn, account_id, max, i64::MAX)?
        .into_iter()
        .filter(|op| !except.contains(op.id.as_str()))
        .map(|op| op.thread_id)
        .collect())
}

/// Send one thread's label change to Gmail, or queue it: when Gmail does not take it, or when an
/// older change of the thread is still queued.
fn send_or_queue(
    ctx: &EngineCtx,
    caller: &str,
    action: &str,
    p: &ThreadRef,
    add: &[&str],
    remove: &[&str],
    (creds, ids): CredsAndIds,
) -> Result<(), String> {
    let (a, t) = (p.account_id.as_str(), p.thread_id.as_str());
    let behind = !(add.is_empty() && remove.is_empty())
        && ctx
            .read("queued_threads", |c| queued_threads(c, a, &HashSet::new()))?
            .contains(t);
    if behind || modify_labels_if_configured(ctx, creds, a, &ids, add, remove).is_err() {
        enqueue_retry(ctx, caller, a, action, t, add, remove);
    }
    Ok(())
}

// ─── get_thread ────────────────────────────────────────────────────────────

fn get_thread(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ThreadRef = parse(GET_THREAD, params)?;
    finish(load_thread(ctx, &p))
}

fn load_thread(ctx: &EngineCtx, p: &ThreadRef) -> Result<Vec<db::MessageView>, String> {
    let (a, t) = (p.account_id.as_str(), p.thread_id.as_str());
    let ids = timed(OP_THREAD_MESSAGE_IDS, || {
        ctx.read(OP_THREAD_MESSAGE_IDS, |c| db::thread_message_ids(c, a, t))
    })?;
    let missing = timed(OP_MESSAGES_MISSING_BODY, || {
        ctx.read(OP_MESSAGES_MISSING_BODY, |c| {
            db::messages_missing_body(c, a, &ids)
        })
    })?;
    // Credential lookup ignores failures (no creds means no remote fetch).
    let creds = timed(OP_GET_SETTING, || {
        ctx.read(OP_GET_SETTING, |c| Ok(read_creds_from_conn(c)))
    })
    .unwrap_or(None);
    if !missing.is_empty() {
        let refresh = ctx.remote().refresh_token(a);
        if let (Some((client_id, client_secret)), Some(refresh)) = (creds, refresh) {
            let outcome =
                ctx.remote()
                    .fetch_full(&client_id, &client_secret, &refresh, &missing)?;
            let started = Instant::now();
            let applied = ctx.write(|c| db::apply_search_messages(c, a, &outcome.messages));
            if applied.is_ok() {
                let ckpt = Instant::now();
                ctx.request_checkpoint(AUTO_CHECKPOINT_WAL_THRESHOLD_BYTES);
                record(OP_CHECKPOINT_WAL_IF_LARGE, ckpt);
            }
            record(OP_APPLY_SEARCH_MESSAGES, started);
            applied?;
        }
    }
    timed(OP_GET_THREAD_MESSAGES, || {
        ctx.read(OP_GET_THREAD_MESSAGES, |c| db::get_thread_messages(c, a, t))
    })
}

// ─── mark read / modify_thread ─────────────────────────────────────────────

/// Gmail label change when credentials are configured. Skips (Ok) when there
/// is nothing to change; Err when remote credentials are missing, so the
/// caller queues a retry.
pub(super) fn modify_labels_if_configured(
    ctx: &EngineCtx,
    creds: Option<(String, String)>,
    account_id: &str,
    ids: &[String],
    add: &[&str],
    remove: &[&str],
) -> Result<(), String> {
    if ids.is_empty() || (add.is_empty() && remove.is_empty()) {
        return Ok(());
    }
    let refresh = ctx.remote().refresh_token(account_id);
    let (Some((cid, secret)), Some(refresh)) = (creds, refresh) else {
        return Err("no Google credentials configured for remote label mutation".into());
    };
    ctx.remote()
        .modify_labels(&cid, &secret, &refresh, ids, add, remove)
}

/// The account's client credentials, when it has any, and a thread's message ids.
type CredsAndIds = (Option<(String, String)>, Vec<String>);

/// Credentials and the thread's message ids, off the reader so the writer is
/// never held across the network round-trip.
fn creds_and_ids(ctx: &EngineCtx, op: &'static str, p: &ThreadRef) -> Result<CredsAndIds, String> {
    ctx.read(op, |c| read_creds_and_ids(c, &p.account_id, &p.thread_id))
}

/// A failed id lookup is an error: an empty list would read as "nothing to
/// change" and skip both the Gmail call and its retry.
fn read_creds_and_ids(
    conn: &rightkit_db::rusqlite::Connection,
    a: &str,
    t: &str,
) -> Result<CredsAndIds, String> {
    let ids = db::thread_message_ids(conn, a, t)?;
    Ok((read_creds_from_conn(conn), ids))
}

fn mark_thread_read(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ThreadRef = parse(MARK_THREAD_READ, params)?;
    finish(mark_read(ctx, &p))
}

fn mark_read(ctx: &EngineCtx, p: &ThreadRef) -> Result<(), String> {
    let (a, t) = (p.account_id.as_str(), p.thread_id.as_str());
    // The guard's audit INSERT needs the writer; creds and ids come off the
    // reader (see `guard_on_writer`).
    guard_on_writer(
        ctx.state(),
        MutationClass::SafeMutation,
        "mark_read",
        Some(a),
    )?;
    let found = creds_and_ids(ctx, "mark_thread_read", p)?;
    send_or_queue(ctx, "mark_thread_read", "read", p, &[], &["UNREAD"], found)?;
    set_read(ctx, a, t)
}

/// Shared backend for label mutations with durable retry and optimistic local
/// state: guard, resolve creds and ids, best-effort Gmail, queue a retry on
/// remote failure, then the local write.
fn modify_thread(
    ctx: &EngineCtx,
    p: &ThreadRef,
    class: MutationClass,
    action: &'static str,
    add: &[&str],
    remove: &[&str],
    local: impl FnOnce(&EngineCtx, &str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let (a, t) = (p.account_id.as_str(), p.thread_id.as_str());
    guard_on_writer(ctx.state(), class, action, Some(a))?;
    let found = creds_and_ids(ctx, action, p)?;
    let caller = format!("modify_thread({action})");
    send_or_queue(ctx, &caller, action, p, add, remove, found)?;
    local(ctx, a, t)
}

fn mark_thread_unread(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ThreadRef = parse(MARK_THREAD_UNREAD, params)?;
    finish(modify_thread(
        ctx,
        &p,
        MutationClass::SafeMutation,
        "mark_unread",
        &["UNREAD"],
        &[],
        set_unread,
    ))
}

/// Archive: remove INBOX (reversible, stays in All Mail).
fn archive_thread(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ThreadRef = parse(ARCHIVE_THREAD, params)?;
    finish(modify_thread(
        ctx,
        &p,
        MutationClass::ReversibleMutation,
        "archive",
        &[],
        &["INBOX"],
        |ctx, a, t| drop_label(ctx, a, t, "INBOX"),
    ))
}

/// Trash: move to Trash (reversible, recoverable for 30 days; not a permanent
/// delete).
fn trash_thread(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ThreadRef = parse(TRASH_THREAD, params)?;
    finish(modify_thread(
        ctx,
        &p,
        MutationClass::ReversibleMutation,
        "trash",
        &["TRASH"],
        &["INBOX"],
        |ctx, a, t| move_out_of_inbox(ctx, a, t, "TRASH"),
    ))
}

/// Mute: Gmail exposes no true mute, so archive (remove INBOX) and tag with a
/// local-only "MUTED" marker so the UI can tell muted from plain-archived.
fn mute_thread(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ThreadRef = parse(MUTE_THREAD, params)?;
    finish(modify_thread(
        ctx,
        &p,
        MutationClass::ReversibleMutation,
        "mute",
        &[],
        &["INBOX"],
        |ctx, a, t| move_out_of_inbox(ctx, a, t, "MUTED"),
    ))
}

/// Unmute: drop the local "MUTED" marker. Local only (MUTED is never sent to
/// Gmail) and does not re-add INBOX.
fn unmute_thread(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ThreadRef = parse(UNMUTE_THREAD, params)?;
    finish(modify_thread(
        ctx,
        &p,
        MutationClass::SafeMutation,
        "unmute",
        &[],
        &[],
        |ctx, a, t| drop_label(ctx, a, t, "MUTED"),
    ))
}
