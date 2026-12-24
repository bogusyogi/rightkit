//! `trigger.evaluate`: turns the rules of an account and the comment events the store holds into proposals, one per
//! matching comment. Nothing is sent and no platform is called.
//!
//! The keyword is applied before the limit: the scan reads open comments page by page, newest first, and keeps the
//! ones that hold the keyword, until `limit` of them are found or the comments run out. A comment that does not hold
//! the keyword never uses up the limit.
use rightkit_social_inbox::keywords::keyword_matches;
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{in_txn, parse_input, require_channel};
use serde_json::{json, Value};

use crate::protocol::{ActionSpec, TriggerEvaluateInput, TriggerRule, TriggerSpec};
use crate::rules::{limit_of, load_rules, scope_json, COMMENT_KEYWORD};
use crate::store::{CommentRow, NewProposal, PrivateReplyLedger, TriggerStore};
use crate::Fail;

const EVALUATE_DEFAULT_LIMIT: u32 = 200;
const EVALUATE_MAX_LIMIT: u32 = 500;
/// Comment rows read per store call while the scan looks for matches.
const SCAN_PAGE: i64 = 200;
const EVIDENCE_TEXT_MAX_CHARS: usize = 500;
/// Outcomes that mean a private reply to the comment is sent, in flight or of unknown state.
pub(crate) const DM_BLOCKING_OUTCOMES: [&str; 3] = ["sending", "sent", "unknown"];

/// One comment that fired a rule.
struct Candidate {
    subject_kind: &'static str,
    subject_id: String,
    subject_time: Option<String>,
    evidence: Value,
}

fn truncated(text: &str) -> String {
    text.chars().take(EVIDENCE_TEXT_MAX_CHARS).collect()
}

/// True when a private reply to this comment is already sent or in flight, or the sender opted out of private replies.
/// The private-reply ledger is the DM automation's own; it is read here, never written.
pub(crate) fn dm_blocked(
    dm: &dyn PrivateReplyLedger,
    scope: &Scope,
    event_id: &str,
    sender: &str,
) -> Result<bool, Fail> {
    if let Some(outcome) = dm.outcome_of(event_id)? {
        if DM_BLOCKING_OUTCOMES.contains(&outcome.as_str()) {
            return Ok(true);
        }
    }
    dm.opted_out(scope, sender)
}

/// The candidate a comment makes for the rule, or `None` when it does not qualify: no sender, the sender is the
/// account itself, no keyword, or (for a `dm` rule) a private reply is blocked.
fn candidate_of(
    dm: &dyn PrivateReplyLedger,
    scope: &Scope,
    action: &ActionSpec,
    keyword: &str,
    row: CommentRow,
) -> Result<Option<Candidate>, Fail> {
    let Some(sender) = row.sender.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if row.recipient.as_deref() == Some(sender.as_str()) {
        return Ok(None);
    }
    let Some(text) = row.text.filter(|t| keyword_matches(keyword, t)) else {
        return Ok(None);
    };
    if matches!(action, ActionSpec::Dm { .. }) && dm_blocked(dm, scope, &row.event_id, &sender)? {
        return Ok(None);
    }
    Ok(Some(Candidate {
        subject_kind: "inbox_event",
        subject_id: row.event_id,
        subject_time: row.event_time,
        evidence: json!({ "comment_text": truncated(&text), "sender_id": sender }),
    }))
}

/// The newest `limit` comments of the rule that hold the keyword and have no proposal for the rule yet. A `dm` rule
/// skips a comment that already has a private reply sent or in flight, and a sender who opted out.
fn comment_candidates(
    store: &dyn TriggerStore,
    dm: &dyn PrivateReplyLedger,
    rule: &TriggerRule,
    keyword: &str,
    limit: i64,
) -> Result<Vec<Candidate>, Fail> {
    let scope = &rule.scope;
    let mut found: Vec<Candidate> = Vec::new();
    let mut after: Option<(String, String)> = None;
    loop {
        let cursor = after.as_ref().map(|(at, id)| (at.as_str(), id.as_str()));
        let rows = store.open_comments(scope, &rule.platform, &rule.rule_id, cursor, SCAN_PAGE)?;
        let page_len = rows.len() as i64;
        let Some(last) = rows.last() else {
            break;
        };
        let next = (last.received_at.clone(), last.event_id.clone());
        for row in rows {
            if found.len() as i64 >= limit {
                break;
            }
            if let Some(candidate) = candidate_of(dm, scope, &rule.action, keyword, row)? {
                found.push(candidate);
            }
        }
        if found.len() as i64 >= limit || page_len < SCAN_PAGE {
            break;
        }
        after = Some(next);
    }
    Ok(found)
}

/// A proposal id: `trg_` plus 32 lower-case hex digits, the first 128 bits of the SHA-256 of the parts joined with a
/// 0x1f separator. The same digest the other RightKit ids use (`rightkit_social_analytics::links::link_id_of`).
fn derived_id(prefix: &str, parts: &[&str]) -> String {
    let mut bytes = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            bytes.push(0x1f);
        }
        bytes.extend_from_slice(part.as_bytes());
    }
    format!(
        "{prefix}{}",
        &rightkit_fs::digest::sha256_bytes(&bytes)[..32]
    )
}

/// `trigger.evaluate`: every rule of the account against what the store holds, one proposal per comment. The
/// candidates are read first, then written in one transaction; the derived id keeps a repeat call from making a second
/// proposal.
pub(crate) fn evaluate(
    store: &dyn TriggerStore,
    dm: &dyn PrivateReplyLedger,
    input: Value,
) -> Result<Value, Fail> {
    let req: TriggerEvaluateInput = parse_input(input, "trigger.evaluate")?;
    let limit = limit_of(req.limit, EVALUATE_DEFAULT_LIMIT, EVALUATE_MAX_LIMIT)?;
    let stamp = time::format_instant(time::now_secs(req.now.as_deref())?);
    require_channel(store, &req.scope)?;
    let rules = load_rules(store, &req.scope)?;
    let mut work: Vec<(&TriggerRule, Vec<Candidate>)> = Vec::new();
    for rule in &rules {
        let TriggerSpec::CommentKeyword { keyword } = &rule.trigger;
        let candidates = comment_candidates(store, dm, rule, keyword, limit)?;
        work.push((rule, candidates));
    }

    let (created, existing) = in_txn(store, || -> Result<(Vec<Value>, u64), Fail> {
        let mut created: Vec<Value> = Vec::new();
        let mut existing: u64 = 0;
        for (rule, candidates) in &work {
            let (action_kind, text) = match &rule.action {
                ActionSpec::Reply { text } => ("reply", text.as_str()),
                ActionSpec::Dm { text } => ("dm", text.as_str()),
                ActionSpec::Repost => ("repost", ""),
            };
            for candidate in candidates {
                let proposal_id = derived_id(
                    "trg_",
                    &[
                        req.scope.venture.as_str(),
                        req.scope.channel.as_str(),
                        req.scope.account.as_str(),
                        rule.rule_id.as_str(),
                        candidate.subject_id.as_str(),
                    ],
                );
                let evidence_json = candidate.evidence.to_string();
                let inserted = store.insert_proposal(&NewProposal {
                    proposal_id: &proposal_id,
                    scope: &req.scope,
                    rule_id: &rule.rule_id,
                    platform: &rule.platform,
                    trigger_kind: COMMENT_KEYWORD,
                    action_kind,
                    subject_kind: candidate.subject_kind,
                    subject_id: &candidate.subject_id,
                    subject_time: candidate.subject_time.as_deref(),
                    text,
                    evidence_json: &evidence_json,
                    stamp: &stamp,
                })?;
                if inserted {
                    created.push(json!({
                        "proposal_id": proposal_id,
                        "rule_id": rule.rule_id,
                        "subject_id": candidate.subject_id,
                    }));
                } else {
                    existing += 1;
                }
            }
        }
        Ok((created, existing))
    })?;
    Ok(json!({
        "scope": scope_json(&req.scope),
        "rules": rules.len(),
        "created": created.len(),
        "existing": existing,
        "proposals": created,
    }))
}
