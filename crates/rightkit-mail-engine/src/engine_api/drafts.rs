//! Group 5, drafts, outbox and send: `send_email`, `schedule_send`,
//! `save_draft`, `find_draft_id`, `delete_drafts`, `list_outbox`,
//! `cancel_outbox` and `outbox_send_again`. All but the last moved from the command layer with
//! the same gate, guard class, audit lines, outbox state machine and error strings.
//!
//! Nothing here sends on its own: every send path starts from an explicit
//! command (a Send click, a scheduled row the user created). Agent-originated
//! sends never reach this group; they stay behind the in-app approval in the
//! agent service.
//!
//! The Gmail calls and the credential store go through `ctx.remote()`, so tests substitute a
//! fake.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::creds::read_creds_from_conn;
use super::settings::workspace_creds;
use super::{finish, guard_on_writer, new_id, parse, EngineCtx, EngineError, Handler, MailRemote};
use crate::db;
use crate::gmail::{self, OutgoingAttachment};
use crate::runtime::timing::record;
use crate::safety::{self, MutationClass};

pub(crate) const SEND_EMAIL: &str = "drafts.send_email";
/// `send_email` refused by the app lock before the outbox row exists, so the caller still holds the
/// only copy and may send it again. A lock that lands later keeps the plain locked text, which must
/// never be retried: the message may be queued or already sent. `useSend` matches this string.
const SEND_NOT_ACCEPTED: &str = "not sent: the app locked before the message was accepted";
pub(crate) const SCHEDULE_SEND: &str = "drafts.schedule_send";
pub(crate) const SAVE_DRAFT: &str = "drafts.save_draft";
pub(crate) const FIND_DRAFT_ID: &str = "drafts.find_draft_id";
pub(crate) const DELETE_DRAFTS: &str = "drafts.delete_drafts";
pub(crate) const LIST_OUTBOX: &str = "drafts.list_outbox";
pub(crate) const CANCEL_OUTBOX: &str = "drafts.cancel_outbox";
pub(crate) const OUTBOX_SEND_AGAIN: &str = "drafts.outbox_send_again";

// Timing labels match the repository layer's, so existing timing greps hold.
const OP_LIST_OUTBOX: &str = "list_outbox";
const OP_OUTBOX_SCHEDULE: &str = "outbox_schedule";
const OP_OUTBOX_CANCEL: &str = "outbox_cancel";
const OP_OUTBOX_SEND_AGAIN: &str = "outbox_send_again";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 8] = [
        (SEND_EMAIL, send_email as Handler),
        (SCHEDULE_SEND, schedule_send as Handler),
        (SAVE_DRAFT, save_draft as Handler),
        (FIND_DRAFT_ID, find_draft_id as Handler),
        (DELETE_DRAFTS, delete_drafts as Handler),
        (LIST_OUTBOX, list_outbox as Handler),
        (CANCEL_OUTBOX, cancel_outbox as Handler),
        (OUTBOX_SEND_AGAIN, outbox_send_again as Handler),
    ];
    super::register_methods(table, methods);
}

/// A compose/send request from the UI (camelCase, as the webview sends it).
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendReq {
    pub account_id: String,
    /// Chosen send-as ("Name <addr>" or addr); defaults to the account.
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub bcc: String,
    pub subject: String,
    pub body: String,
    /// Body is sanitized text/html (rich-text compose) vs text/plain.
    #[serde(default)]
    pub is_html: bool,
    /// Reply: thread to attach to.
    #[serde(default)]
    pub thread_id: Option<String>,
    /// Reply: original Message-ID.
    #[serde(default)]
    pub in_reply_to: Option<String>,
    /// Local files, base64 from the webview.
    #[serde(default)]
    pub attachments: Vec<OutgoingAttachment>,
}

impl SendReq {
    fn raw_mime(&self) -> String {
        gmail::build_raw_mime(
            &self.from,
            &self.to,
            &self.cc,
            &self.bcc,
            &self.subject,
            &self.body,
            self.is_html,
            self.in_reply_to.as_deref(),
            &self.attachments,
        )
    }
}

#[derive(Deserialize)]
struct ReqParams {
    req: SendReq,
}

#[derive(Deserialize)]
struct ScheduleParams {
    req: SendReq,
    send_at: i64,
}

#[derive(Deserialize)]
struct SaveDraftParams {
    req: SendReq,
    #[serde(default)]
    gmail_draft_id: Option<String>,
}

#[derive(Deserialize)]
struct FindDraftParams {
    account_id: String,
    message_id: String,
}

#[derive(Deserialize)]
struct ThreadRef {
    account_id: String,
    thread_id: String,
}

#[derive(Deserialize)]
struct DeleteDraftsParams {
    refs: Vec<ThreadRef>,
}

#[derive(Deserialize)]
struct CancelParams {
    id: String,
}

// ─── send_email ────────────────────────────────────────────────────────────

/// Send a message. Only ever called from an explicit Send click. Guard
/// (ReversibleMutation) and the durable outbox row (idempotency key) land in
/// one writer step before any network call, so a failed send is tracked, not
/// lost. The audit detail is body-free; the API error stays in the local
/// outbox row only. One call makes at most one Gmail send; retry is the
/// outbox scheduler's job, never this handler's.
fn send_email(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ReqParams = parse(SEND_EMAIL, params)?;
    finish(send(ctx, &p.req))
}

fn mark(ctx: &EngineCtx, id: &str, status: &str, err: Option<&str>) -> Result<(), String> {
    // For "uncertain" and "sent" the id is held in memory until the write is confirmed, and a
    // failure is returned, never swallowed.
    db::outbox_record_outcome(id, status, || {
        ctx.write(|c| db::outbox_update_status(c, id, status, err))
    })
}

/// Mark a row that was never sent as failed, using up no attempt. When that cannot be written the row is still
/// queued, so it is withdrawn, and the error says whether it could be.
fn fail_unsent(ctx: &EngineCtx, id: &str, reason: &str) -> Result<(), String> {
    mark(ctx, id, "unsent", Some(reason)).map_err(|e| {
        let withdrawn = ctx.write(|c| db::cancel_outbox(c, id));
        unclaimed_send_error(&e, withdrawn)
    })
}

fn require_recipient(req: &SendReq) -> Result<(), String> {
    if req.to.trim().is_empty() {
        return Err("a recipient (To) is required".into());
    }
    Ok(())
}

/// The claim write failed, so nothing was sent. A row that could not be withdrawn stays queued
/// and a later drain would send it: say so, or the user resends and it goes twice.
fn unclaimed_send_error(claim: &str, withdrawn: Result<(), String>) -> String {
    let base = format!("not sent: could not record the send before starting it ({claim})");
    match withdrawn {
        Ok(()) => base,
        Err(e) => format!(
            "{base}; it is still in the outbox and may be sent later ({e}), check the outbox before resending"
        ),
    }
}

/// The error for a send Gmail did not confirm, given whether the outbox recorded the outcome.
fn send_failure(error: String, uncertain: bool, parked: Result<(), String>) -> String {
    match parked {
        Ok(()) => error,
        // Not persisted: the id is held in memory so no drain re-sends it. Say so instead of
        // reporting a plain failure the user would retry.
        Err(park) if uncertain => format!(
            "send outcome unknown and could not be recorded ({park}); do not resend: check Sent"
        ),
        Err(park) => format!(
            "{error}; the failure could not be recorded ({park}), so the outbox may show this message as outcome unknown"
        ),
    }
}

fn send(ctx: &EngineCtx, req: &SendReq) -> Result<(), String> {
    require_recipient(req)?;
    let raw = req.raw_mime();
    let id = new_id();
    let aid = req.account_id.as_str();

    let creds = ctx
        .write(|c| {
            safety::guard(c, MutationClass::ReversibleMutation, "send", Some(aid))?;
            db::outbox_enqueue(c, &id, aid, &raw)?;
            Ok(read_creds_from_conn(c))
        })
        .map_err(|e| {
            if crate::db_gate::is_locked_error(&e) {
                SEND_NOT_ACCEPTED.to_string()
            } else {
                e
            }
        })?;

    let Some((cid, secret)) = creds else {
        fail_unsent(ctx, &id, "no credentials")?;
        return Err("no Google credentials configured".into());
    };
    let Some(refresh) = ctx.remote().refresh_token(aid) else {
        fail_unsent(ctx, &id, "no refresh token")?;
        return Err("no stored refresh token for account".into());
    };

    // Durably claim the row (`sending`, never picked by a drain) BEFORE the network call. If the
    // claim cannot be written nothing is sent, and the still-unsent row is withdrawn.
    if let Err(claim) = ctx.write(|c| db::outbox_begin_send(c, &id)) {
        let withdrawn = ctx.write(|c| db::cancel_outbox(c, &id));
        return Err(unclaimed_send_error(&claim, withdrawn));
    }
    let remote = ctx.remote();
    match remote.send_message(&cid, &secret, &refresh, &raw, req.thread_id.as_deref()) {
        Ok(sent_id) => {
            db::outbox_record_outcome(&id, "sent", || {
                ctx.write(|c| {
                    db::outbox_update_status(c, &id, "sent", None)?;
                    db::audit(c, "send", Some(aid), "message sent");
                    Ok(())
                })
            })?;
            // Pull the sent message into the local mirror so it shows in Sent
            // without waiting for the next sync. Best-effort. No per-send WAL
            // truncate: pass-boundary and quit/lock/open checkpoints bound it.
            if !sent_id.is_empty() {
                let ids = [sent_id];
                match remote.fetch_metadata(&cid, &secret, &refresh, &ids) {
                    Ok(outcome) => {
                        if let Err(e) =
                            ctx.write(|c| db::apply_search_messages(c, aid, &outcome.messages))
                        {
                            crate::write_perf_diag(&format!("send mirror_apply_failed reason={e}"));
                        }
                    }
                    // The class or status only: the rest is Google's response body.
                    Err(e) => crate::write_perf_diag(&format!(
                        "send mirror_fetch_failed reason={}",
                        e.split(':').next().unwrap_or_default()
                    )),
                }
            }
            Ok(())
        }
        Err(e) => {
            // A send whose delivery is unknown is parked, not "failed": failed rows are retried
            // automatically, and a retry here could send the message twice.
            let uncertain = crate::gmail::is_uncertain_send(&e);
            let parked = mark(ctx, &id, crate::sync::failure_status(&e), Some(&e));
            let audited = ctx.write(|c| {
                db::audit(
                    c,
                    "send",
                    Some(aid),
                    if uncertain {
                        "send outcome unknown"
                    } else {
                        "send failed"
                    },
                );
                Ok(())
            });
            if let Err(w) = audited {
                crate::write_perf_diag(&format!("send audit_failed reason={w}"));
            }
            Err(send_failure(e, uncertain, parked))
        }
    }
}

// ─── schedule_send, list_outbox, cancel_outbox ─────────────────────────────

/// Schedule a message for `send_at` (epoch ms). The background scheduler
/// dispatches it once due while the app runs; nothing is sent here and no
/// network call happens. ReversibleMutation plus a durable outbox row.
fn schedule_send(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ScheduleParams = parse(SCHEDULE_SEND, params)?;
    finish(schedule(ctx, &p.req, p.send_at))
}

fn schedule(ctx: &EngineCtx, req: &SendReq, send_at: i64) -> Result<(), String> {
    require_recipient(req)?;
    let raw = req.raw_mime();
    let id = new_id();
    guard_on_writer(
        ctx.state(),
        MutationClass::ReversibleMutation,
        "schedule_send",
        Some(&req.account_id),
    )?;
    let started = Instant::now();
    let res = ctx.write(|c| db::outbox_schedule(c, &id, &req.account_id, &raw, send_at));
    record(OP_OUTBOX_SCHEDULE, started);
    res
}

fn list_outbox(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let started = Instant::now();
    let rows = ctx.read(OP_LIST_OUTBOX, db::list_outbox);
    record(OP_LIST_OUTBOX, started);
    finish(rows)
}

/// Cancel (undo) a scheduled or failed outbox row. A row already `sent` is
/// refused with the repository's message.
fn cancel_outbox(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: CancelParams = parse(CANCEL_OUTBOX, params)?;
    let started = Instant::now();
    let res = ctx.write(|c| db::cancel_outbox(c, &p.id));
    record(OP_OUTBOX_CANCEL, started);
    finish(res)
}

/// "Send again" for a send that used up its attempts. Refused while outside changes are held or
/// the app is locked, and for every other row. The store resets and claims the row in one write,
/// so no drain or second click can send it as well.
fn outbox_send_again(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: CancelParams = parse(OUTBOX_SEND_AGAIN, params)?;
    finish(send_given_up(ctx, &p.id))
}

fn send_given_up(ctx: &EngineCtx, id: &str) -> Result<(), String> {
    crate::outside::refuse("outbox send again")?;
    let started = Instant::now();
    let claimed = crate::db_gate::with_writer_mut_gated(ctx.state(), |c| {
        safety::guard(
            c,
            MutationClass::ReversibleMutation,
            "outbox_send_again",
            None,
        )?;
        db::outbox_send_again(c, id)
    });
    record(OP_OUTBOX_SEND_AGAIN, started);
    super::held::send_released(ctx, &claimed?)
}

// ─── save_draft, find_draft_id─────────────────────────────────────────────

/// Save the compose as a Gmail draft (create, or update when a draft id is
/// given). SafeMutation. Returns the Gmail draft id.
fn save_draft(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: SaveDraftParams = parse(SAVE_DRAFT, params)?;
    finish(save(ctx, &p.req, p.gmail_draft_id.as_deref()))
}

fn save(ctx: &EngineCtx, req: &SendReq, gmail_draft_id: Option<&str>) -> Result<String, String> {
    let raw = req.raw_mime();
    let aid = req.account_id.as_str();
    ctx.write(|c| safety::guard(c, MutationClass::SafeMutation, "save_draft", Some(aid)))?;
    let (cid, secret, refresh) = workspace_creds(ctx, aid)?;
    let (draft_id, message_id) =
        ctx.remote()
            .save_draft(&cid, &secret, &refresh, &raw, gmail_draft_id)?;
    // Pull the new draft into the local DB so it shows in Drafts at once.
    // Best-effort: the id is returned regardless and the next sync reconciles.
    if let Some(mid) = message_id {
        match ctx.remote().fetch_full(&cid, &secret, &refresh, &[mid]) {
            Ok(outcome) => {
                if let Err(e) = ctx.write(|c| db::apply_search_messages(c, aid, &outcome.messages))
                {
                    crate::write_perf_diag(&format!("save_draft mirror_apply_failed reason={e}"));
                }
            }
            // The class or status only: the rest is Google's response body.
            Err(e) => crate::write_perf_diag(&format!(
                "save_draft mirror_fetch_failed reason={}",
                e.split(':').next().unwrap_or_default()
            )),
        }
    }
    Ok(draft_id)
}

/// The Gmail draft id for a synced DRAFT message, so "Edit draft" can save in
/// place instead of duplicating.
fn find_draft_id(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: FindDraftParams = parse(FIND_DRAFT_ID, params)?;
    finish(find(ctx, &p))
}

fn find(ctx: &EngineCtx, p: &FindDraftParams) -> Result<Option<String>, String> {
    let (cid, secret, refresh) = workspace_creds(ctx, &p.account_id)?;
    let pairs = ctx.remote().list_drafts(&cid, &secret, &refresh)?;
    Ok(pairs
        .into_iter()
        .find(|(_, mid)| *mid == p.message_id)
        .map(|(did, _)| did))
}

// ─── delete_drafts ─────────────────────────────────────────────────────────

fn diag(message: &str) {
    eprintln!("{message}");
}

/// Permanently delete drafts. Per thread: find the Gmail drafts whose message
/// belongs to the thread (the server is the source of truth; a later reply may
/// be newer than the draft), delete them, then drop the local DRAFT label so
/// the row leaves Drafts.
/// ReversibleMutation. A thread with no Gmail draft (sent or trashed upstream)
/// only drops the label. When Gmail cannot list or delete, the row stays and
/// the error is returned: the pending-op queue only replays label changes, so
/// it cannot finish a draft deletion.
fn delete_drafts(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: DeleteDraftsParams = parse(DELETE_DRAFTS, params)?;
    finish(delete_all(ctx, &p.refs))
}

fn delete_all(ctx: &EngineCtx, refs: &[ThreadRef]) -> Result<(), String> {
    if refs.is_empty() {
        return Ok(());
    }
    // Guard once per distinct account (writer only for the audit INSERT).
    let mut guarded: HashSet<&str> = HashSet::new();
    for r in refs {
        if guarded.insert(r.account_id.as_str()) {
            guard_on_writer(
                ctx.state(),
                MutationClass::ReversibleMutation,
                &format!("delete_drafts x{}", refs.len()),
                Some(&r.account_id),
            )?;
        }
    }
    let mut by_account: HashMap<&str, Vec<&ThreadRef>> = HashMap::new();
    for r in refs {
        by_account.entry(r.account_id.as_str()).or_default().push(r);
    }
    let remote = ctx.remote();
    let mut failures: Vec<String> = Vec::new();
    for (account_id, account_refs) in &by_account {
        let (cid, secret, refresh) = workspace_creds(ctx, account_id)?;
        let pairs = match remote.list_drafts(&cid, &secret, &refresh) {
            Ok(pairs) => pairs,
            Err(e) => {
                diag(&format!(
                    "[delete_drafts] list_drafts failed for account={account_id}: {e}"
                ));
                failures.push(e);
                continue;
            }
        };
        for r in account_refs {
            if let Err(e) = delete_one(ctx, remote, (&cid, &secret, &refresh), &pairs, r) {
                diag(&format!(
                    "[delete_drafts] thread {} not deleted: {e}",
                    r.thread_id
                ));
                failures.push(e);
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "draft not deleted, try again: {}",
            failures.join("; ")
        ))
    }
}

fn delete_one(
    ctx: &EngineCtx,
    remote: &dyn MailRemote,
    (cid, secret, refresh): (&str, &str, &str),
    pairs: &[(String, String)],
    r: &ThreadRef,
) -> Result<(), String> {
    let message_ids = ctx.read("delete_drafts", |c| {
        db::thread_message_ids(c, &r.account_id, &r.thread_id)
    })?;
    for (draft_id, _) in pairs.iter().filter(|(_, mid)| message_ids.contains(mid)) {
        remote.delete_draft(cid, secret, refresh, draft_id)?;
    }
    ctx.write(|c| drop_draft_label(c, &r.account_id, &r.thread_id))
}

/// Drop the local DRAFT label from the thread and its messages in one transaction.
fn drop_draft_label(
    conn: &rightkit_db::rusqlite::Connection,
    account_id: &str,
    thread_id: &str,
) -> Result<(), String> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("delete draft: {e}"))?;
    db::local_drop_label(&tx, account_id, thread_id, "DRAFT")?;
    tx.commit().map_err(|e| format!("delete draft: {e}"))
}
