//! Proposals: `trigger.proposal_list`, `trigger.proposal_decide` (a person approves or rejects a pending proposal, the
//! approval is paced per account) and `trigger.proposal_record` (the daemon records the outcome of an approved one).
//!
//! Approval of a `dm` proposal re-checks, at the moment of approval, what the proposal was made under: the 24 hour
//! window (counted from the comment's own time), that the sender has not opted out of private replies since, and that
//! no private reply to the comment has been sent or is in flight since. A failed re-check refuses the approval and the
//! proposal stays pending.
use rightkit_channel_memory::Author;
use rightkit_social_inbox::inbox::require_human;
use rightkit_social_inbox::webhook::event_secs;
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{
    bad, in_txn, internal, parse_input, require_channel, to_value,
};
use serde_json::{json, Value};

use crate::evaluate::DM_BLOCKING_OUTCOMES;
use crate::protocol::{
    TriggerProposal, TriggerProposalDecideInput, TriggerProposalListInput,
    TriggerProposalListOutput, TriggerProposalRecordInput, DM_WINDOW_SECS, TRIGGER_PROPOSAL_STATES,
};
use crate::rules::{gate_text, limit_of, note_of, per_hour};
use crate::store::{Decision, Outcome, PrivateReplyLedger, ProposalRow, TextGate, TriggerStore};
use crate::Fail;

const LIST_DEFAULT_LIMIT: u32 = 50;
const LIST_MAX_LIMIT: u32 = 200;

fn finish_proposal(row: ProposalRow) -> Result<TriggerProposal, Fail> {
    let mut proposal = row.proposal;
    proposal.evidence = serde_json::from_str(&row.evidence_json)
        .map_err(|e| internal(format!("stored proposal evidence does not decode: {e}")))?;
    Ok(proposal)
}

fn load_proposal(
    store: &dyn TriggerStore,
    scope: &Scope,
    proposal_id: &str,
) -> Result<Option<TriggerProposal>, Fail> {
    store
        .load_proposal(scope, proposal_id)?
        .map(finish_proposal)
        .transpose()
}

fn proposal_not_found(proposal_id: &str) -> Fail {
    (
        "proposal_not_found",
        format!("no trigger proposal {proposal_id} for this account"),
    )
}

fn invalid_transition(proposal: &TriggerProposal, to: &str) -> Fail {
    (
        "invalid_transition",
        format!(
            "proposal {} is {}: it cannot become {to}",
            proposal.proposal_id, proposal.state
        ),
    )
}

/// `trigger.proposal_list`: the account's proposals, oldest first, optionally one state.
pub(crate) fn proposal_list(store: &dyn TriggerStore, input: Value) -> Result<Value, Fail> {
    let req: TriggerProposalListInput = parse_input(input, "trigger.proposal_list")?;
    let limit = limit_of(req.limit, LIST_DEFAULT_LIMIT, LIST_MAX_LIMIT)?;
    if let Some(state) = req.state.as_deref() {
        if !TRIGGER_PROPOSAL_STATES.contains(&state) {
            return Err(bad(format!(
                "state must be one of {}",
                TRIGGER_PROPOSAL_STATES.join(", ")
            )));
        }
    }
    require_channel(store, &req.scope)?;
    let rows = store.list_proposals(&req.scope, req.state.as_deref(), limit)?;
    let proposals = rows
        .into_iter()
        .map(finish_proposal)
        .collect::<Result<Vec<_>, Fail>>()?;
    to_value(&TriggerProposalListOutput {
        scope: req.scope,
        proposals,
    })
}

/// Who may record an outcome: a person, or the daemon that acted. A skill may not.
fn record_author(by: &str) -> Result<String, Fail> {
    let name = by.trim();
    let author: Author = serde_json::from_value(Value::String(name.to_string()))
        .map_err(|_| bad("by must be adrian or daemon"))?;
    match author {
        Author::Skill => Err((
            "author_forbidden",
            "by is a skill: only adrian or the daemon records an outcome".to_string(),
        )),
        _ => Ok(name.to_string()),
    }
}

/// The private-reply checks a `dm` approval repeats at the moment of approval: the sender has not opted out since the
/// proposal was made, and no private reply to the comment is sent, in flight or of unknown state. The ledger is the
/// DM automation's; it is read here, never written.
fn dm_still_allowed(dm: &dyn PrivateReplyLedger, proposal: &TriggerProposal) -> Result<(), Fail> {
    let sender = proposal
        .evidence
        .get("sender_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or((
            "dm_blocked",
            "the proposal holds no sender, so its private reply cannot be checked".to_string(),
        ))?;
    if dm.opted_out(&proposal.scope, sender)? {
        return Err((
            "dm_blocked",
            format!(
                "the sender of comment {} opted out of private replies",
                proposal.subject_id
            ),
        ));
    }
    if let Some(outcome) = dm.outcome_of(&proposal.subject_id)? {
        if DM_BLOCKING_OUTCOMES.contains(&outcome.as_str()) {
            return Err((
                "dm_blocked",
                format!(
                    "a private reply to comment {} is already {outcome}: nothing is sent again",
                    proposal.subject_id
                ),
            ));
        }
    }
    Ok(())
}

/// `trigger.proposal_decide`: a person approves or rejects one pending proposal. Approving checks, in order, the text
/// gate (for `reply` and `dm`), the 24 hour window and the private-reply re-checks (for `dm`), then the per-account
/// pacing inside one transaction. A repeat of the same decision is `duplicate` true and changes nothing.
pub(crate) fn proposal_decide(
    store: &dyn TriggerStore,
    dm: &dyn PrivateReplyLedger,
    gate: &dyn TextGate,
    input: Value,
) -> Result<Value, Fail> {
    let req: TriggerProposalDecideInput = parse_input(input, "trigger.proposal_decide")?;
    let by = require_human(&req.by)?;
    let approve = match req.decision.as_str() {
        "approve" => true,
        "reject" => false,
        other => {
            return Err(bad(format!(
                "decision must be approve or reject, got {other}"
            )));
        }
    };
    let reason = note_of(req.reason.as_deref(), "reason")?;
    let now = time::now_secs(req.now.as_deref())?;
    let stamp = time::format_instant(now);
    let target = if approve { "approved" } else { "rejected" };

    require_channel(store, &req.scope)?;
    let current = load_proposal(store, &req.scope, &req.proposal_id)?
        .ok_or_else(|| proposal_not_found(&req.proposal_id))?;
    if current.state == target {
        return Ok(json!({ "proposal": current, "duplicate": true, "deferred": false }));
    }
    if current.state != "pending" {
        return Err(invalid_transition(&current, target));
    }
    if approve {
        if current.action_kind != "repost" {
            gate_text(gate, &req.scope, &current.rule_id, &current.text, &stamp)?;
        }
        if current.action_kind == "dm" {
            let at = current
                .subject_time
                .as_deref()
                .and_then(event_secs)
                .ok_or((
                    "event_time_unreadable",
                    "the comment's time cannot be read, so the 24 hour window cannot be checked"
                        .to_string(),
                ))?;
            let age = now - at;
            if age > DM_WINDOW_SECS {
                return Err((
                    "window_expired",
                    format!("the comment is {age} seconds old; the window is {DM_WINDOW_SECS}"),
                ));
            }
        }
    }

    let limit = per_hour(store, &req.scope)?;
    let claimed: Option<&str> = approve.then_some(stamp.as_str());
    let deferred = in_txn(store, || -> Result<Option<Value>, Fail> {
        // Under the write lock: an opt-out or a claim made since the proposal was read is seen.
        if approve && current.action_kind == "dm" {
            dm_still_allowed(dm, &current)?;
            // Two rules can match one comment; only one of their messages may be approved.
            if store.dm_claimed(
                &req.scope,
                &current.platform,
                &current.subject_id,
                &req.proposal_id,
            )? {
                return Err((
                    "dm_blocked",
                    format!(
                        "another private reply to comment {} is already approved",
                        current.subject_id
                    ),
                ));
            }
        }
        if approve {
            let since = time::format_instant(now - 3600);
            let (used, oldest) = store.claims_since(&req.scope, &since)?;
            if used >= limit {
                let resets = oldest
                    .as_deref()
                    .and_then(|o| time::parse_instant(o, "claimed_at").ok())
                    .map(|s| time::format_instant(s + 3600));
                return Ok(Some(json!({
                    "proposal": current,
                    "duplicate": false,
                    "deferred": true,
                    "reason": "rate_limited",
                    "detail": format!("{used} of {limit} approvals this hour"),
                    "resets_at": resets,
                })));
            }
        }
        let changed = store.set_decision(&Decision {
            scope: &req.scope,
            proposal_id: &req.proposal_id,
            state: target,
            by: &by,
            stamp: &stamp,
            reason: reason.as_deref(),
            claimed_at: claimed,
        })?;
        if changed != 1 {
            return Err(invalid_transition(&current, target));
        }
        Ok(None)
    })?;
    if let Some(deferred) = deferred {
        return Ok(deferred);
    }
    let decided = load_proposal(store, &req.scope, &req.proposal_id)?
        .ok_or_else(|| proposal_not_found(&req.proposal_id))?;
    Ok(json!({ "proposal": decided, "duplicate": false, "deferred": false }))
}

/// `trigger.proposal_record`: the outcome (`executed` or `failed`) of acting on an APPROVED proposal. A repeat of the
/// same outcome is `duplicate` true; any other state is `invalid_transition`. It records what happened; it acts on
/// nothing.
pub(crate) fn proposal_record(store: &dyn TriggerStore, input: Value) -> Result<Value, Fail> {
    let req: TriggerProposalRecordInput = parse_input(input, "trigger.proposal_record")?;
    let by = record_author(&req.by)?;
    let outcome = match req.outcome.as_str() {
        "executed" => "executed",
        "failed" => "failed",
        other => {
            return Err(bad(format!(
                "outcome must be executed or failed, got {other}"
            )));
        }
    };
    let detail = note_of(req.detail.as_deref(), "detail")?.unwrap_or_default();
    let stamp = time::format_instant(time::now_secs(req.now.as_deref())?);
    require_channel(store, &req.scope)?;
    in_txn(store, || -> Result<Value, Fail> {
        let current = load_proposal(store, &req.scope, &req.proposal_id)?
            .ok_or_else(|| proposal_not_found(&req.proposal_id))?;
        if current.state == outcome {
            return Ok(json!({ "proposal": current, "duplicate": true }));
        }
        if current.state != "approved" {
            return Err(invalid_transition(&current, outcome));
        }
        let recorded = format!("{by}: {detail}").trim_end().to_string();
        store.set_outcome(&Outcome {
            scope: &req.scope,
            proposal_id: &req.proposal_id,
            state: outcome,
            detail: &recorded,
            stamp: &stamp,
        })?;
        let after = load_proposal(store, &req.scope, &req.proposal_id)?
            .ok_or_else(|| proposal_not_found(&req.proposal_id))?;
        Ok(json!({ "proposal": after, "duplicate": false }))
    })
}
