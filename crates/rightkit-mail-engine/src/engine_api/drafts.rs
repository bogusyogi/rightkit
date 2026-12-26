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
/// Prefix of every other `send_email` error after which the outbox holds nothing, so the caller may
/// give the message back to its writer. An error without it may mean queued or sent. `useSend` matches
/// and strips it.
const SEND_NOT_QUEUED: &str = "not queued: ";
pub(crate) const SCHEDULE_SEND: &str = "drafts.schedule_send";
pub(crate) const SAVE_DRAFT: &str = "drafts.save_draft";
pub(crate) const FIND_DRAFT_ID: &str = "drafts.find_draft_id";
pub(crate) const DELETE_DRAFTS: &str = "drafts.delete_drafts";
pub(crate) const LIST_OUTBOX: &str = "drafts.list_outbox";
pub(crate) const CANCEL_OUTBOX: &str = "drafts.cancel_outbox";
pub(crate) const OUTBOX_SEND_AGAIN: &str = "drafts.outbox_send_again";

pub(crate) const DISCARD_GMAIL_DRAFT: &str = "drafts.discard_gmail_draft";
pub(crate) const LOCAL_PUT: &str = "drafts.local_put";
pub(crate) const LOCAL_LIST: &str = "drafts.local_list";
pub(crate) const LOCAL_GET: &str = "drafts.local_get";
pub(crate) const LOCAL_DELETE: &str = "drafts.local_delete";

// Timing labels match the repository layer's, so existing timing greps hold.
const OP_LIST_OUTBOX: &str = "list_outbox";
const OP_OUTBOX_SCHEDULE: &str = "outbox_schedule";
const OP_OUTBOX_CANCEL: &str = "outbox_cancel";
const OP_OUTBOX_SEND_AGAIN: &str = "outbox_send_again";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 13] = [
        (DISCARD_GMAIL_DRAFT, discard_gmail_draft as Handler),
        (LOCAL_PUT, local_put as Handler),
        (LOCAL_LIST, local_list as Handler),
        (LOCAL_GET, local_get as Handler),
        (LOCAL_DELETE, local_delete as Handler),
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
    /// Chosen send-as (`"Name <addr>"` or addr); defaults to the account.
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
    /// `references` is the reply chain for In-Reply-To and References (`reference_chain`).
    fn raw_mime(&self, references: Option<&str>) -> String {
        gmail::build_raw_mime(
            &self.from,
            &self.to,
            &self.cc,
            &self.bcc,
            &self.subject,
            &self.body,
            self.is_html,
            references,
            &self.attachments,
        )
    }
}

#[derive(Deserialize)]
struct ReqParams {
    req: SendReq,
    /// The locally kept draft this send takes over: removed once the send is in the outbox.
    #[serde(default)]
    local_draft_id: Option<String>,
    /// The Gmail draft of this message: deleted once the message is sent.
    #[serde(default)]
    gmail_draft_id: Option<String>,
}

#[derive(Deserialize)]
struct ScheduleParams {
    req: SendReq,
    send_at: i64,
    #[serde(default)]
    local_draft_id: Option<String>,
    #[serde(default)]
    gmail_draft_id: Option<String>,
}

#[derive(Deserialize)]
struct GmailDraftParams {
    account_id: String,
    draft_id: String,
}

#[derive(Deserialize)]
struct LocalDraftParams {
    account_id: String,
    id: String,
}

#[derive(Deserialize)]
struct LocalPutParams {
    account_id: String,
    id: String,
    /// The compose state as the webview wrote it; opaque here.
    draft: String,
}

#[derive(Serialize)]
struct LocalDraftKey {
    account_id: String,
    id: String,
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
    finish(send(
        ctx,
        &p.req,
        p.local_draft_id.as_deref(),
        p.gmail_draft_id.as_deref(),
    ))
}

/// The In-Reply-To chain of a reply: the RFC 822 Message-IDs of the thread up to the message
/// replied to. The webview names that message by its Gmail id, which no other client knows. A
/// value that already is a Message-ID passes through; with nothing stored there is no header.
fn reference_chain(ctx: &EngineCtx, req: &SendReq) -> Option<String> {
    let parent = req.in_reply_to.as_deref().filter(|p| !p.trim().is_empty());
    if let Some(id) = parent.filter(|p| p.contains('@')) {
        return Some(id.to_string());
    }
    let thread = req.thread_id.as_deref()?;
    let ids = ctx
        .read("reply_references", |c| {
            db::reply_reference_ids(c, &req.account_id, thread, parent)
        })
        .ok()?;
    let chain: Vec<String> = ids
        .into_iter()
        .filter_map(|id| rightkit_google_apis::compose::reply_header(Some(id)))
        .collect();
    (!chain.is_empty()).then(|| chain.join(" "))
}

fn local_key(account_id: &str, id: &str) -> String {
    format!("{}{account_id}:{id}", db::COMPOSE_DRAFT_PREFIX)
}

fn outbox_draft_key(outbox_id: &str) -> String {
    format!("outbox_draft:{outbox_id}")
}

/// Queue a message and hand its drafts over, all or nothing: a local copy left beside a queued row
/// would be sent again by the next start.
fn queue_in_one_step<T>(
    conn: &rightkit_db::rusqlite::Connection,
    work: impl FnOnce(&rightkit_db::rusqlite::Connection) -> Result<T, String>,
) -> Result<T, String> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("queue message: {e}"))?;
    let done = work(&tx)?;
    tx.commit().map_err(|e| format!("queue message: {e}"))?;
    Ok(done)
}

/// Hand the drafts of a message over to its outbox row, in the transaction that queued it. A Gmail
/// draft that cannot be linked only stays in Drafts, so that is logged.
pub(crate) fn hand_over_drafts(
    conn: &rightkit_db::rusqlite::Connection,
    outbox_id: &str,
    account_id: &str,
    local_draft_id: Option<&str>,
    gmail_draft_id: Option<&str>,
) -> Result<(), String> {
    if let Some(local) = local_draft_id {
        db::remove_setting(conn, &local_key(account_id, local))?;
    }
    if let Some(draft) = gmail_draft_id {
        if let Err(e) = db::set_setting(conn, &outbox_draft_key(outbox_id), draft) {
            crate::write_perf_diag(&format!("send draft_not_recorded reason={e}"));
        }
    }
    Ok(())
}

/// The Gmail draft to delete now that `outbox_id` is sent, if it had one.
pub(crate) fn take_outbox_draft(
    conn: &rightkit_db::rusqlite::Connection,
    outbox_id: &str,
) -> Result<Option<String>, String> {
    let key = outbox_draft_key(outbox_id);
    let draft = db::get_setting(conn, &key)?;
    if draft.is_some() {
        db::remove_setting(conn, &key)?;
    }
    Ok(draft)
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
fn fail_unsent(
    ctx: &EngineCtx,
    id: &str,
    reason: &str,
    kept: Option<&(String, String)>,
) -> Result<(), String> {
    mark(ctx, id, "unsent", Some(reason)).map_err(|e| {
        let withdrawn = withdraw(ctx, id, kept);
        unclaimed_send_error(&e, withdrawn)
    })
}

/// Withdraw a row that was never sent, and give the compose back the local draft (`kept`: its key
/// and text) that queuing removed: the webview restores a draft whose local copy is still there.
fn withdraw(ctx: &EngineCtx, id: &str, kept: Option<&(String, String)>) -> Result<(), String> {
    ctx.write(|c| {
        db::cancel_outbox(c, id)?;
        if let Some((key, text)) = kept {
            if let Err(e) = db::set_setting(c, key, text) {
                crate::write_perf_diag(&format!("send local_draft_not_restored reason={e}"));
            }
        }
        if let Err(e) = take_outbox_draft(c, id) {
            crate::write_perf_diag(&format!("send draft_link_kept reason={e}"));
        }
        Ok(())
    })
}

fn require_recipient(req: &SendReq) -> Result<(), String> {
    if req.to.trim().is_empty() {
        return Err("a recipient (To) is required".into());
    }
    for list in [&req.to, &req.cc, &req.bcc] {
        if let Some(entry) = gmail::invalid_recipient(list) {
            return Err(format!("\"{entry}\" is not a valid email address"));
        }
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

fn not_queued(error: String) -> String {
    format!("{SEND_NOT_QUEUED}{error}")
}

fn send(
    ctx: &EngineCtx,
    req: &SendReq,
    local_draft_id: Option<&str>,
    gmail_draft_id: Option<&str>,
) -> Result<(), String> {
    require_recipient(req).map_err(not_queued)?;
    let raw = req.raw_mime(reference_chain(ctx, req).as_deref());
    let id = new_id();
    let aid = req.account_id.as_str();

    let (creds, kept) = ctx
        .write(|c| {
            safety::guard(c, MutationClass::ReversibleMutation, "send", Some(aid))?;
            let kept = queue_in_one_step(c, |c| {
                db::outbox_enqueue(c, &id, aid, &raw)?;
                let kept = match local_draft_id.map(|local| local_key(aid, local)) {
                    Some(key) => db::get_setting(c, &key)?.map(|text| (key, text)),
                    None => None,
                };
                hand_over_drafts(c, &id, aid, local_draft_id, gmail_draft_id)?;
                Ok(kept)
            })?;
            Ok((read_creds_from_conn(c), kept))
        })
        .map_err(|e| {
            if crate::db_gate::is_locked_error(&e) {
                SEND_NOT_ACCEPTED.to_string()
            } else {
                not_queued(e)
            }
        })?;

    let Some((cid, secret)) = creds else {
        fail_unsent(ctx, &id, "no credentials", kept.as_ref())?;
        return Err("no Google credentials configured".into());
    };
    let Some(refresh) = ctx.remote().refresh_token(aid) else {
        fail_unsent(ctx, &id, "no refresh token", kept.as_ref())?;
        return Err("no stored refresh token for account".into());
    };

    // Durably claim the row (`sending`, never picked by a drain) BEFORE the network call. If the
    // claim cannot be written nothing is sent, and the still-unsent row is withdrawn.
    if let Err(claim) = ctx.write(|c| db::outbox_begin_send(c, &id)) {
        let withdrawn = withdraw(ctx, &id, kept.as_ref());
        let gone = withdrawn.is_ok();
        let error = unclaimed_send_error(&claim, withdrawn);
        return Err(if gone { not_queued(error) } else { error });
    }
    let remote = ctx.remote();
    match remote.send_message(&cid, &secret, &refresh, &raw, req.thread_id.as_deref()) {
        Ok(sent_id) => {
            db::outbox_record_outcome(&id, "sent", || {
                ctx.write(|c| {
                    db::outbox_update_status(c, &id, "sent", None)?;
                    // The message is out. The row must stay `sent` whatever happens to the record,
                    // or the message could go out twice.
                    if let Err(e) = db::audit(c, "send", Some(aid), "message sent") {
                        crate::write_perf_diag(&format!("send audit_failed reason={e}"));
                    }
                    Ok(())
                })
            })
            .map_err(|w| {
                format!(
                    "the message was sent but this could not be recorded ({w}); do not resend: check Sent and the Outbox"
                )
            })?;
            // The message is out: its Gmail draft must not stay behind. Best-effort.
            match ctx.write(|c| take_outbox_draft(c, &id)) {
                Ok(Some(draft)) => {
                    if let Err(e) = remote.delete_draft(&cid, &secret, &refresh, &draft) {
                        crate::write_perf_diag(&format!(
                            "send draft_not_deleted reason={}",
                            e.split(':').next().unwrap_or_default()
                        ));
                    }
                }
                Ok(None) => {}
                Err(e) => crate::write_perf_diag(&format!("send draft_lookup_failed reason={e}")),
            }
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
                )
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
    finish(schedule(ctx, &p))
}

fn schedule(ctx: &EngineCtx, p: &ScheduleParams) -> Result<(), String> {
    let (req, send_at) = (&p.req, p.send_at);
    require_recipient(req)?;
    let raw = req.raw_mime(reference_chain(ctx, req).as_deref());
    let id = new_id();
    guard_on_writer(
        ctx.state(),
        MutationClass::ReversibleMutation,
        "schedule_send",
        Some(&req.account_id),
    )?;
    let started = Instant::now();
    let res = ctx.write(|c| {
        queue_in_one_step(c, |c| {
            db::outbox_schedule(c, &id, &req.account_id, &raw, send_at)?;
            hand_over_drafts(
                c,
                &id,
                &req.account_id,
                p.local_draft_id.as_deref(),
                p.gmail_draft_id.as_deref(),
            )
        })
    });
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
    let res = ctx.write(|c| {
        db::cancel_outbox(c, &p.id)?;
        // The Gmail draft stays; only the link to the cancelled row goes.
        if let Err(e) = take_outbox_draft(c, &p.id) {
            crate::write_perf_diag(&format!("cancel_outbox draft_link_kept reason={e}"));
        }
        Ok(())
    });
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
    let raw = req.raw_mime(reference_chain(ctx, req).as_deref());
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

// ─── discard_gmail_draft, local drafts ─────────────────────────────────────

/// Delete one Gmail draft by its draft id: the compose window's Discard. A draft that is already
/// gone counts as deleted.
fn discard_gmail_draft(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: GmailDraftParams = parse(DISCARD_GMAIL_DRAFT, params)?;
    finish(discard(ctx, &p))
}

fn discard(ctx: &EngineCtx, p: &GmailDraftParams) -> Result<(), String> {
    if !rightkit_google_apis::compose::plain_id(&p.draft_id) {
        return Err("not a Gmail draft id".into());
    }
    guard_on_writer(
        ctx.state(),
        MutationClass::ReversibleMutation,
        "discard_gmail_draft",
        Some(&p.account_id),
    )?;
    let (cid, secret, refresh) = workspace_creds(ctx, &p.account_id)?;
    match ctx
        .remote()
        .delete_draft(&cid, &secret, &refresh, &p.draft_id)
    {
        Err(e) if !e.contains("404") => Err(e),
        _ => Ok(()),
    }
}

/// Keep a compose draft in the encrypted database, so typed text survives a refused Gmail save,
/// offline use and a restart. Never leaves the machine.
fn local_put(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: LocalPutParams = parse(LOCAL_PUT, params)?;
    finish(ctx.write(|c| db::set_setting(c, &local_key(&p.account_id, &p.id), &p.draft)))
}

fn local_list(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(ctx.read(LOCAL_LIST, |c| {
        let rows = db::list_settings(c, db::COMPOSE_DRAFT_PREFIX)?;
        Ok(rows
            .iter()
            .filter_map(|(key, _)| {
                let (account_id, id) = key
                    .strip_prefix(db::COMPOSE_DRAFT_PREFIX)?
                    .rsplit_once(':')?;
                Some(LocalDraftKey {
                    account_id: account_id.to_string(),
                    id: id.to_string(),
                })
            })
            .collect::<Vec<_>>())
    }))
}

fn local_get(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: LocalDraftParams = parse(LOCAL_GET, params)?;
    finish(ctx.read(LOCAL_GET, |c| {
        db::get_setting(c, &local_key(&p.account_id, &p.id))
    }))
}

fn local_delete(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: LocalDraftParams = parse(LOCAL_DELETE, params)?;
    finish(ctx.write(|c| db::remove_setting(c, &local_key(&p.account_id, &p.id))))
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
