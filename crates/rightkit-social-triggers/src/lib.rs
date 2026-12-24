//! `rightkit-social-triggers`: engagement-triggered actions, store- and transport-free.
//!
//! A rule (per account and platform) names a trigger and an action. Its only trigger is a comment keyword: an open
//! inbox comment whose text holds the keyword as whole words ([`rightkit_social_inbox::keywords`]), from someone other
//! than the account. Its actions are a public reply, a private reply and a repost. The rules turn what the store already
//! holds into PROPOSALS, once each. A person approves each proposal; the approval is paced per account; only an
//! approved proposal accepts an outcome. Nothing here calls a platform.
//!
//! Gates, in order. Evaluation is deterministic and idempotent: a proposal id is derived from the account, rule and
//! comment, so a repeat evaluation never makes a second proposal. A `dm` proposal is not made for a comment whose
//! private reply is sent or in flight, or whose sender opted out. Approval: only a person decides; the text gate
//! passes; a `dm` approval is refused after the 24 hour window ([`protocol::DM_WINDOW_SECS`], counted from the comment's
//! own time) and only while the private reply is still allowed (no opt-out since, no reply sent or in flight). Pacing:
//! at most `per_hour` approvals per account in any rolling hour; over it the approval is deferred and the proposal stays
//! pending. Only an approved proposal accepts an outcome.
//!
//! The host implements [`store::TriggerStore`] (the trigger tables and a write transaction), [`store::TextGate`] (the
//! scope's text gate, nothing recorded) and [`store::PrivateReplyLedger`] (a read-only view of the DM automation's
//! private-reply outcomes and opt-outs). The tables and the SQL are the host's.
//!
//! - [`protocol`]: the payload shapes and the vocabularies.
//! - [`store`]: the host ports and the row types.
//! - [`dispatch`]: routes one `trigger.*` method.

pub mod protocol;
pub mod store;

mod evaluate;
mod proposals;
mod rules;
#[cfg(test)]
mod tests;

use serde_json::Value;
use store::{PrivateReplyLedger, TextGate, TriggerStore};

/// An error: a stable machine-readable code and a human-readable message.
pub type Fail = (&'static str, String);

/// Methods that write. A dry run reports these and writes nothing.
pub const WRITE_METHODS: &[&str] = &[
    "trigger.rule_put",
    "trigger.rule_delete",
    "trigger.rate_put",
    "trigger.evaluate",
    "trigger.proposal_decide",
    "trigger.proposal_record",
];

/// Every method this crate routes.
pub const METHODS: &[&str] = &[
    "trigger.rule_put",
    "trigger.rule_list",
    "trigger.rule_delete",
    "trigger.rate_put",
    "trigger.evaluate",
    "trigger.proposal_list",
    "trigger.proposal_decide",
    "trigger.proposal_record",
];

/// Route one method. Unknown methods are `unknown_method`. `gate` serves the text checks; `dm` serves the private-reply
/// ledger that `trigger.evaluate` and an approval read.
pub fn dispatch(
    store: &dyn TriggerStore,
    gate: &dyn TextGate,
    dm: &dyn PrivateReplyLedger,
    method: &str,
    input: Value,
) -> Result<Value, Fail> {
    match method {
        "trigger.rule_put" => rules::rule_put(store, gate, input),
        "trigger.rule_list" => rules::rule_list(store, input),
        "trigger.rule_delete" => rules::rule_delete(store, input),
        "trigger.rate_put" => rules::rate_put(store, input),
        "trigger.evaluate" => evaluate::evaluate(store, dm, input),
        "trigger.proposal_list" => proposals::proposal_list(store, input),
        "trigger.proposal_decide" => proposals::proposal_decide(store, dm, gate, input),
        "trigger.proposal_record" => proposals::proposal_record(store, input),
        other => Err(("unknown_method", format!("unknown method: {other}"))),
    }
}
