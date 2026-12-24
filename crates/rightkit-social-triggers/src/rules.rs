//! Trigger rules: `trigger.rule_put`, `trigger.rule_list`, `trigger.rule_delete`, and the per-account approval rate
//! (`trigger.rate_put`). A rule is checked when it is stored: ids, platform, keyword, action, the pairing of trigger and
//! action, the text gate, the scope, the rule limit.
use rightkit_social_inbox::keywords::keyword_matches;
use rightkit_social_inbox::protocol::{DM_PLATFORMS, INBOX_PLATFORMS};
use rightkit_social_publish::calendar_time as time;
use rightkit_social_publish::protocol::{Scope, PLATFORMS};
use rightkit_social_publish::util::{bad, in_txn, parse_input, require_channel, to_value};
use serde_json::{json, Value};

use crate::protocol::{
    ActionSpec, TriggerRatePutInput, TriggerRule, TriggerRuleDeleteInput, TriggerRuleListInput,
    TriggerRuleListOutput, TriggerRulePutInput, TriggerRulePutOutput, TriggerSpec,
    DEFAULT_APPROVALS_PER_HOUR, REPLY_PLATFORMS, REPOST_PLATFORMS,
};
use crate::store::{RuleRow, TextGate, TriggerStore};
use crate::Fail;

/// The one trigger kind a rule may hold.
pub(crate) const COMMENT_KEYWORD: &str = "comment_keyword";
const SLUG_MAX: usize = 64;
const KEYWORD_MAX_CHARS: usize = 64;
const TEXT_MAX_CHARS: usize = 700;
const NOTE_MAX_CHARS: usize = 500;
const MAX_RULES_PER_ACCOUNT: i64 = 50;
const MAX_PER_HOUR: u32 = 10_000;

pub(crate) fn scope_json(scope: &Scope) -> Value {
    json!({ "venture": scope.venture, "channel": scope.channel, "account": scope.account })
}

/// A lower-case slug: 1 to 64 characters from `a-z`, `0-9`, `_` and `-`.
pub(crate) fn slug(value: &str, name: &str) -> Result<(), Fail> {
    let ok = !value.is_empty()
        && value.len() <= SLUG_MAX
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(bad(format!(
            "{name} must be a lower-case slug of 1 to {SLUG_MAX} characters from a-z, 0-9, _ and -"
        )))
    }
}

/// An optional free-text note: trimmed, at most 500 characters, no control character other than a line feed.
pub(crate) fn note_of(raw: Option<&str>, name: &str) -> Result<Option<String>, Fail> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let text = raw.trim();
    if text.chars().count() > NOTE_MAX_CHARS || text.chars().any(|c| c.is_control() && c != '\n') {
        return Err(bad(format!(
            "{name} must be at most {NOTE_MAX_CHARS} characters with no control characters"
        )));
    }
    Ok((!text.is_empty()).then(|| text.to_string()))
}

/// A page size from an optional `limit`: the default when absent, `1..=max` otherwise.
pub(crate) fn limit_of(limit: Option<u32>, default: u32, max: u32) -> Result<i64, Fail> {
    match limit {
        None => Ok(i64::from(default)),
        Some(n) if (1..=max).contains(&n) => Ok(i64::from(n)),
        Some(_) => Err(bad(format!("limit must be 1 to {max}"))),
    }
}

/// The action text, checked: 1 to 700 characters, no control character other than a line feed.
pub(crate) fn action_text(raw: &str) -> Result<String, Fail> {
    let text = raw.trim();
    if text.is_empty() || text.chars().count() > TEXT_MAX_CHARS {
        return Err(bad(format!(
            "action text must be 1 to {TEXT_MAX_CHARS} characters"
        )));
    }
    if text.chars().any(|c| c.is_control() && c != '\n') {
        return Err(bad("action text must not contain control characters"));
    }
    Ok(text.to_string())
}

/// The text gate on one text of the scope, never recorded. Only `pass` accepts; anything else, or no disposition, is
/// `text_gate_refused`.
pub(crate) fn gate_text(
    gate: &dyn TextGate,
    scope: &Scope,
    subject_id: &str,
    text: &str,
    now: &str,
) -> Result<(), Fail> {
    match gate.disposition(scope, subject_id, text, now)? {
        Some(disposition) if disposition == "pass" => Ok(()),
        other => {
            let disposition = other.unwrap_or_else(|| "block".to_string());
            Err((
                "text_gate_refused",
                format!("the text gate returned {disposition} for the text of {subject_id}"),
            ))
        }
    }
}

fn rule_invariant(rule_id: &str) -> Fail {
    (
        "db_error",
        format!("store invariant broken: trigger rule {rule_id} does not decode"),
    )
}

/// Decodes one stored rule. A stored word outside the vocabulary is a store invariant failure.
pub(crate) fn finish_rule(row: RuleRow) -> Result<TriggerRule, Fail> {
    let trigger = match row.trigger_kind.as_str() {
        COMMENT_KEYWORD => TriggerSpec::CommentKeyword {
            keyword: row.keyword,
        },
        _ => return Err(rule_invariant(&row.rule_id)),
    };
    let action = match row.action_kind.as_str() {
        "reply" => ActionSpec::Reply {
            text: row.action_text,
        },
        "dm" => ActionSpec::Dm {
            text: row.action_text,
        },
        "repost" => ActionSpec::Repost,
        _ => return Err(rule_invariant(&row.rule_id)),
    };
    Ok(TriggerRule {
        scope: row.scope,
        rule_id: row.rule_id,
        platform: row.platform,
        trigger,
        action,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

/// Every rule of the account, decoded, oldest first.
pub(crate) fn load_rules(
    store: &dyn TriggerStore,
    scope: &Scope,
) -> Result<Vec<TriggerRule>, Fail> {
    store
        .rule_rows(scope)?
        .into_iter()
        .map(finish_rule)
        .collect()
}

/// `trigger.rule_put`: create or replace one rule. Checks run in this order: ids and platform, the trigger, the
/// action, the pairing of trigger and action, the scope, the text gate (for a `reply` or `dm`), the rule limit.
pub(crate) fn rule_put(
    store: &dyn TriggerStore,
    gate: &dyn TextGate,
    input: Value,
) -> Result<Value, Fail> {
    let req: TriggerRulePutInput = parse_input(input, "trigger.rule_put")?;
    slug(&req.rule_id, "rule_id")?;
    if !PLATFORMS.contains(&req.platform.as_str()) {
        return Err(bad(format!(
            "platform must be one of {}, got {}",
            PLATFORMS.join(", "),
            req.platform
        )));
    }
    let platform = req.platform.as_str();
    let TriggerSpec::CommentKeyword { keyword } = &req.trigger;
    if !INBOX_PLATFORMS.contains(&platform) {
        return Err((
            "platform_unsupported",
            format!(
                "{platform} delivers no comment events: use one of {}",
                INBOX_PLATFORMS.join(", ")
            ),
        ));
    }
    let keyword = keyword.trim().to_string();
    if keyword.chars().count() > KEYWORD_MAX_CHARS || !keyword_matches(&keyword, &keyword) {
        return Err(bad(format!(
            "keyword must have at least one letter or digit and at most {KEYWORD_MAX_CHARS} characters"
        )));
    }
    let (action_kind, text) = match &req.action {
        ActionSpec::Reply { text } => {
            if !REPLY_PLATFORMS.contains(&platform) {
                return Err((
                    "platform_unsupported",
                    format!(
                        "{platform} has no public reply here: use one of {}",
                        REPLY_PLATFORMS.join(", ")
                    ),
                ));
            }
            ("reply", action_text(text)?)
        }
        ActionSpec::Dm { text } => {
            if !DM_PLATFORMS.contains(&platform) {
                return Err((
                    "platform_unsupported",
                    format!(
                        "{platform} has no private reply: use one of {}",
                        DM_PLATFORMS.join(", ")
                    ),
                ));
            }
            ("dm", action_text(text)?)
        }
        ActionSpec::Repost => {
            if !REPOST_PLATFORMS.contains(&platform) {
                return Err((
                    "platform_unsupported",
                    format!(
                        "{platform} has no repost here: use one of {}",
                        REPOST_PLATFORMS.join(", ")
                    ),
                ));
            }
            ("repost", String::new())
        }
    };
    if !matches!(action_kind, "reply" | "dm") {
        return Err(bad(format!(
            "a {COMMENT_KEYWORD} trigger cannot fire a {action_kind} action: a comment is answered with reply or dm (a repost needs a post trigger, which is blocked-publish on bogusyogi/rightkit#1498)"
        )));
    }
    let stamp = time::format_instant(time::now_secs(req.now.as_deref())?);

    // The scope is checked first, then the text gate, both before the write transaction.
    require_channel(store, &req.scope)?;
    if action_kind != "repost" {
        gate_text(gate, &req.scope, &req.rule_id, &text, &stamp)?;
    }
    let prior = in_txn(store, || -> Result<Option<String>, Fail> {
        let prior = store.rule_created_at(&req.scope, &req.rule_id)?;
        if prior.is_none() {
            let count = store.rule_count(&req.scope)?;
            if count >= MAX_RULES_PER_ACCOUNT {
                return Err((
                    "too_many_rules",
                    format!("an account holds at most {MAX_RULES_PER_ACCOUNT} trigger rules"),
                ));
            }
        }
        store.upsert_rule(&RuleRow {
            scope: req.scope.clone(),
            rule_id: req.rule_id.clone(),
            platform: req.platform.clone(),
            trigger_kind: COMMENT_KEYWORD.to_string(),
            keyword: keyword.clone(),
            action_kind: action_kind.to_string(),
            action_text: text.clone(),
            created_at: stamp.clone(),
            updated_at: stamp.clone(),
        })?;
        Ok(prior)
    })?;
    let created = prior.is_none();
    let rule = TriggerRule {
        scope: req.scope.clone(),
        rule_id: req.rule_id.clone(),
        platform: req.platform.clone(),
        trigger: req.trigger.clone(),
        action: req.action.clone(),
        created_at: prior.unwrap_or_else(|| stamp.clone()),
        updated_at: stamp,
    };
    to_value(&TriggerRulePutOutput { rule, created })
}

/// `trigger.rule_list`: every rule of the account.
pub(crate) fn rule_list(store: &dyn TriggerStore, input: Value) -> Result<Value, Fail> {
    let req: TriggerRuleListInput = parse_input(input, "trigger.rule_list")?;
    require_channel(store, &req.scope)?;
    let rules = load_rules(store, &req.scope)?;
    to_value(&TriggerRuleListOutput {
        scope: req.scope,
        rules,
    })
}

/// `trigger.rule_delete`: removes a rule. Proposals already made keep their snapshot.
pub(crate) fn rule_delete(store: &dyn TriggerStore, input: Value) -> Result<Value, Fail> {
    let req: TriggerRuleDeleteInput = parse_input(input, "trigger.rule_delete")?;
    require_channel(store, &req.scope)?;
    if !store.delete_rule(&req.scope, &req.rule_id)? {
        return Err((
            "rule_not_found",
            format!("no trigger rule {} for this account", req.rule_id),
        ));
    }
    Ok(json!({ "deleted": true, "rule_id": req.rule_id }))
}

/// `trigger.rate_put`: approvals one account may claim in any rolling hour.
pub(crate) fn rate_put(store: &dyn TriggerStore, input: Value) -> Result<Value, Fail> {
    let req: TriggerRatePutInput = parse_input(input, "trigger.rate_put")?;
    if req.per_hour == 0 || req.per_hour > MAX_PER_HOUR {
        return Err(bad(format!("per_hour must be 1 to {MAX_PER_HOUR}")));
    }
    let stamp = time::format_instant(time::now_secs(req.now.as_deref())?);
    require_channel(store, &req.scope)?;
    store.put_rate(&req.scope, req.per_hour, &stamp)?;
    Ok(json!({ "scope": scope_json(&req.scope), "per_hour": req.per_hour, "updated_at": stamp }))
}

/// The account's approvals per hour: the stored value, or [`DEFAULT_APPROVALS_PER_HOUR`] when none is set.
pub(crate) fn per_hour(store: &dyn TriggerStore, scope: &Scope) -> Result<i64, Fail> {
    Ok(store
        .rate(scope)?
        .unwrap_or(i64::from(DEFAULT_APPROVALS_PER_HOUR)))
}
