//! Group 8, approvals: `approvals.pending`, `approvals.card`, `approvals.approve` and
//! `approvals.deny`. The user's decision on an agent's send, forward or move to Trash. They moved
//! here from the shell commands in engine-split Move 7, because the approval store and the Gmail
//! sender now live in the core process with the database.
//!
//! Why this is not an open door. Nothing the agent service hosts reaches this
//! file: the agent tree never names the engine facade's method table (asserted by `agents_tests`),
//! the agent service has its own allowlist without these names, and the gate has no approval
//! method. Behind the UI service every frame must carry the per-launch session secret that only the
//! shell received on stdin (`core_ipc::host`), so a same-user process cannot call these methods
//! even if it claims the shell's label. The shell's commands (`commands/agent_approvals.rs`)
//! are the only callers, and only the app's own webview can invoke those. Approve still needs the
//! content hash the card showed and an unexpired pending approval; the decision functions are
//! called from this file alone (`no_send_tests`). Each method refuses while the app is locked.
//! UI-free.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::agent::access::LOCKED_MESSAGE;
use crate::agent::approval::{self, SystemClock};
use crate::agent::attach_path::FsFiles;
use crate::agent::export;
use crate::agent::send_gmail::GmailMailer;
use crate::agent::trash_gmail::GmailTrasher;

pub(crate) const PENDING: &str = "approvals.pending";
pub(crate) const CARD: &str = "approvals.card";
pub(crate) const APPROVE: &str = "approvals.approve";
pub(crate) const DENY: &str = "approvals.deny";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 4] = [
        (PENDING, pending as Handler),
        (CARD, card as Handler),
        (APPROVE, approve as Handler),
        (DENY, deny as Handler),
    ];
    super::register_methods(table, methods);
}

#[derive(Deserialize)]
struct IdParams {
    id: String,
}

#[derive(Deserialize)]
struct ApproveParams {
    id: String,
    /// The hash the card showed (a delete card has none and passes an empty string).
    content_hash: String,
}

/// The gateway names a locked app in generic words; the shell's user reads the app's own text,
/// the one every other engine method refuses with.
fn app_text(e: String) -> String {
    if e == LOCKED_MESSAGE {
        crate::host::host().labels.locked.to_string()
    } else {
        e
    }
}

/// Pending approvals for the queue (no content). Sweeps expired ones first.
fn pending(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(approval::pending(ctx.state(), &SystemClock).map_err(app_text))
}

/// The card for one approval: what Gmail holds for the draft right now (a delete: the thread,
/// read locally by id; an attach: the path and the file's size, from file metadata only).
fn card(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: IdParams = parse(CARD, params)?;
    let mailer = GmailMailer::new(ctx.state_provider());
    let files = FsFiles::new(export::root_in(ctx.data_dir()));
    let card = approval::card(ctx.state(), &mailer, &files, &SystemClock, &p.id);
    finish(card.map_err(app_text))
}

/// The user clicked Approve on the card that showed `content_hash`.
fn approve(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: ApproveParams = parse(APPROVE, params)?;
    let mailer = GmailMailer::new(ctx.state_provider());
    let trasher = GmailTrasher::new(ctx.state_provider());
    let files = FsFiles::new(export::root_in(ctx.data_dir()));
    let decided = approval::approve(
        ctx.state(),
        &mailer,
        &trasher,
        &files,
        &SystemClock,
        &p.id,
        &p.content_hash,
    );
    finish(decided.map_err(app_text))
}

/// The user clicked Deny.
fn deny(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: IdParams = parse(DENY, params)?;
    finish(approval::deny(ctx.state(), &SystemClock, &p.id).map_err(app_text))
}
