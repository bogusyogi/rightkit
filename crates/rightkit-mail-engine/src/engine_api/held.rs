//! Held work: mail and label changes that the previous version left in its queues. Nothing sends
//! them until the person decides. This is the one place the app names the store's hold functions;
//! the store owns which rows are held and keeps every drain off them.
//!
//! The hold is put on inside the open that the core and the unlock hook share, so no database is
//! published, and no job can drain it, before the old rows are marked. UI-free.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::db;
use crate::sync::send_claimed;

const LIST: &str = "held.list";
const SEND_AGAIN: &str = "held.send_again";
const DISCARD: &str = "held.discard";

pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    super::register_methods(
        table,
        [
            (LIST, list as Handler),
            (SEND_AGAIN, send_again as Handler),
            (DISCARD, discard as Handler),
        ],
    );
}

/// `db::open_default`, then the hold on a store that was carried over. The store marks once, so
/// later opens change nothing. A failure means the database did not open.
pub(crate) fn open_database() -> Result<db::OpenResult, String> {
    let mut opened = db::open_default()?;
    // Every key is still stored and the next open tries again. A held process never repairs it.
    if let Some(reason) = opened.degraded.as_ref().filter(|_| !crate::outside::held()) {
        crate::write_perf_diag(&format!("database opened degraded: {reason}"));
    }
    if crate::data_move::carried_over_at()?.is_some() {
        db::hold_carried_over(&mut opened.conn)
            .map_err(|e| format!("older unsent mail could not be held: {e}"))?;
    }
    Ok(opened)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Message,
    Change,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Message => "message",
            Kind::Change => "change",
        }
    }
}

#[derive(Deserialize)]
struct Item {
    kind: Kind,
    id: String,
}

fn list(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(ctx.write(db::held_list))
}

fn discard(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let item: Item = parse(DISCARD, params)?;
    finish(crate::db_gate::with_writer_mut_gated(ctx.state(), |c| {
        db::held_discard(c, item.kind.as_str(), &item.id)
    }))
}

/// A label change goes out with the next sync pass. A message is sent now: the store hands it over
/// already claimed, so no drain can send it as well.
fn send_again(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let item: Item = parse(SEND_AGAIN, params)?;
    let released = crate::db_gate::with_writer_mut_gated(ctx.state(), |c| {
        db::held_send_again(c, item.kind.as_str(), &item.id)
    });
    finish(released.and_then(|message| match message {
        Some(message) => send_released(ctx, &message),
        None => Ok(()),
    }))
}

/// `Ok` only when the message was sent. A failure is recorded on the row like any clicked send,
/// so it stays in the Outbox with its reason.
pub(super) fn send_released(ctx: &EngineCtx, message: &db::HeldSend) -> Result<(), String> {
    let state = ctx.state_provider();
    let creds = crate::sync::snapshot_creds_and_accounts(&state);
    let refresh = crate::credential_store::read_named(&crate::credential_store::oauth_name(
        &message.account_id,
    ));
    let (Some((client_id, client_secret, _)), Some(refresh)) = (creds, refresh) else {
        const WHY: &str = "this account is not signed in";
        let repos = crate::runtime::repos::build_repos(state);
        db::outbox_record_outcome(&message.id, "unsent", || {
            repos
                .write
                .outbox_update_status(&message.id, "unsent", Some(WHY))
        })?;
        return Err(format!("Not sent: {WHY}. The message is in the Outbox."));
    };
    super::block_on(send_claimed(
        &state,
        (&client_id, &client_secret, &refresh),
        (&message.id, &message.account_id, &message.rfc822),
        true,
    ))
}
