//! Signed approvals from the owner's phone, in order: held one-time requests, unconfirmed schedules and rule
//! revisions not yet approved. Each approval re-reads what waits, recomputes the digest, checks the phone's
//! signature and only then decides. The host owns the queue, the schedules and rules, the signature check and
//! the words of its own settings; [`ApprovalLists`] and [`PhoneApprovals`] are what it hands over.

use serde_json::{Value, json};

use crate::admin_sig;
use crate::phone_challenge as pc;

/// One held request as the host's queue lists it. `digest` is the queue's own digest of the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldItem {
    pub id: String,
    pub kind: String,
    pub scope: String,
    pub origin: String,
    pub bind: String,
    pub summary: String,
    pub created: u64,
    pub digest: String,
}

/// What waits for the owner: enough to list it.
pub trait ApprovalLists {
    type Error;

    fn refuse(&self, code: &str, message: &str) -> Self::Error;
    /// The scopes of held acts a phone may approve.
    fn held_scopes(&self) -> &[&str];
    /// Every held request.
    fn pending_held(&self) -> Result<Vec<HeldItem>, Self::Error>;
    /// Whether the host's switch allows schedules and rules; the refusal while it does not. Asked
    /// before every read of either list.
    fn ready(&self) -> Result<(), Self::Error> {
        Ok(())
    }
    /// The schedule list reply (`schedules`).
    fn schedules(&self) -> Result<Value, Self::Error>;
    /// The rule list reply (`rules`).
    fn rules(&self) -> Result<Value, Self::Error>;
}

/// What the host provides for one call of one paired phone.
pub trait PhoneApprovals {
    type Error;

    fn phone_error(&self, error: crate::PhoneError) -> Self::Error;
    /// Approves after this module checked the signature.
    fn decide_held_verified(&self, id: &str, digest: &str) -> Result<bool, Self::Error>;
    fn deny_held(&self, id: &str, digest: &str) -> Result<bool, Self::Error>;
    /// A nonce for this phone under `request_id`.
    fn act_challenge(&self, request_id: &str) -> Result<Value, Self::Error>;
    /// The signature of this phone over `request_id` and `digest`; the key id that signed.
    fn signed_check(
        &self,
        tag: &str,
        request_id: &str,
        digest: &str,
        params: &Value,
    ) -> Result<String, Self::Error>;
    fn confirm_schedule(&self, id: &str, digest: &Value) -> Result<Value, Self::Error>;
    fn approve_rule(&self, id: &str, revision: u64) -> Result<Value, Self::Error>;
    /// A held request was approved (scope, the start of the key id): for the host's log.
    fn held_approved(&self, scope: &str, key: &str);
}

/// A challenge answer with the request id and digest the phone signs.
pub fn challenge<H: PhoneApprovals>(
    host: &H,
    request_id: &str,
    digest: &str,
) -> Result<Value, H::Error> {
    let mut answer = host.act_challenge(request_id)?;
    answer["requestId"] = json!(request_id);
    answer["digest"] = json!(digest);
    Ok(answer)
}

fn id_param<L: ApprovalLists>(lists: &L, params: &Value) -> Result<String, L::Error> {
    pc::id_param(params, "id").map_err(|message| lists.refuse("bad_input", &message))
}

fn gone<L: ApprovalLists>(lists: &L) -> L::Error {
    lists.refuse("not_found", "that request is gone, answered or expired")
}

fn held_items<L: ApprovalLists>(lists: &L) -> Result<Vec<HeldItem>, L::Error> {
    let all = lists.pending_held()?;
    Ok(all
        .into_iter()
        .filter(|i| i.kind == "act" && lists.held_scopes().contains(&i.scope.as_str()))
        .collect())
}

fn held_find<L: ApprovalLists>(lists: &L, id: &str) -> Result<HeldItem, L::Error> {
    held_items(lists)?
        .into_iter()
        .find(|i| i.id == id)
        .ok_or_else(|| gone(lists))
}

fn held_unchanged<L: ApprovalLists>(
    lists: &L,
    item: &HeldItem,
    params: &Value,
) -> Result<String, L::Error> {
    let digest = item.digest.clone();
    if let Some(signed) = params.get("digest").and_then(Value::as_str) {
        if signed != digest {
            return Err(lists.refuse(
                "digest_changed",
                "the draft changed after it was shown, so the approval is void; review it again",
            ));
        }
    }
    Ok(digest)
}

/// `held.list`.
pub fn held_list<L: ApprovalLists>(lists: &L) -> Result<Value, L::Error> {
    let rows: Vec<Value> = held_items(lists)?
        .iter()
        .map(|i| {
            json!({
                "id": i.id,
                "kind": i.kind,
                "scope": i.scope,
                "origin": i.origin,
                "bind": i.bind,
                "summary": i.summary,
                "created": i.created,
                "digest": i.digest,
                "answers": pc::ONE_TIME_ANSWERS,
            })
        })
        .collect();
    Ok(json!({ "approvals": rows }))
}

/// `held.challenge`.
pub fn held_challenge<L: ApprovalLists, H: PhoneApprovals<Error = L::Error>>(
    lists: &L,
    host: &H,
    params: &Value,
) -> Result<Value, H::Error> {
    let id = id_param(lists, params)?;
    let item = held_find(lists, &id)?;
    challenge(host, &pc::held_request_id(&id), &item.digest)
}

/// `held.approve`.
pub fn held_approve<L: ApprovalLists, H: PhoneApprovals<Error = L::Error>>(
    lists: &L,
    host: &H,
    params: &Value,
) -> Result<Value, H::Error> {
    if pc::one_time_answer(params).map_err(|e| host.phone_error(e))? == "deny" {
        return held_deny(lists, host, params);
    }
    let id = id_param(lists, params)?;
    let item = held_find(lists, &id)?;
    let digest = held_unchanged(lists, &item, params)?;
    let key = host.signed_check(
        admin_sig::HELD_APPROVE_TAG,
        &pc::held_request_id(&id),
        &digest,
        params,
    )?;
    let decided = host.decide_held_verified(&id, &digest)?;
    if !decided {
        return Err(gone(lists));
    }
    host.held_approved(&item.scope, &key[..key.len().min(8)]);
    Ok(json!({ "id": id, "state": "approved" }))
}

/// `held.deny`.
pub fn held_deny<L: ApprovalLists, H: PhoneApprovals<Error = L::Error>>(
    lists: &L,
    host: &H,
    params: &Value,
) -> Result<Value, H::Error> {
    let id = id_param(lists, params)?;
    let item = held_find(lists, &id)?;
    let decided = host.deny_held(&id, &item.digest)?;
    if !decided {
        return Err(gone(lists));
    }
    Ok(json!({ "id": id, "state": "denied" }))
}

fn schedules_unconfirmed<L: ApprovalLists>(lists: &L) -> Result<Vec<Value>, L::Error> {
    lists.ready()?;
    let listed = lists.schedules()?;
    Ok(listed["schedules"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row["confirmed"].as_bool() == Some(false))
        .collect())
}

fn schedule_find<L: ApprovalLists>(lists: &L, id: &str) -> Result<Value, L::Error> {
    schedules_unconfirmed(lists)?
        .into_iter()
        .find(|row| row["id"].as_str() == Some(id))
        .ok_or_else(|| lists.refuse("not_found", "no unconfirmed schedule has that id"))
}

fn schedule_digest(row: &Value) -> String {
    let runs: Vec<i64> = row["nextRuns"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    pc::schedule_digest(
        row["id"].as_str().unwrap_or(""),
        row["label"].as_str().unwrap_or(""),
        row["misfire"].as_str().unwrap_or(""),
        &runs,
        row["digest"].as_str().unwrap_or(""),
    )
}

/// `schedule.pending`.
pub fn schedule_pending<L: ApprovalLists>(lists: &L) -> Result<Value, L::Error> {
    let rows: Vec<Value> = schedules_unconfirmed(lists)?
        .iter()
        .map(|row| {
            json!({
                "id": row["id"],
                "label": row["label"],
                "misfire": row["misfire"],
                "nextRuns": row["nextRuns"],
                "engineDigest": row["digest"],
                "digest": schedule_digest(row),
            })
        })
        .collect();
    Ok(json!({ "schedules": rows }))
}

/// `schedule.confirm.challenge`.
pub fn schedule_challenge<L: ApprovalLists, H: PhoneApprovals<Error = L::Error>>(
    lists: &L,
    host: &H,
    params: &Value,
) -> Result<Value, H::Error> {
    let id = id_param(lists, params)?;
    let row = schedule_find(lists, &id)?;
    challenge(host, &pc::schedule_request_id(&id), &schedule_digest(&row))
}

/// `schedule.confirm`.
pub fn schedule_confirm<L: ApprovalLists, H: PhoneApprovals<Error = L::Error>>(
    lists: &L,
    host: &H,
    params: &Value,
) -> Result<Value, H::Error> {
    let id = id_param(lists, params)?;
    let row = schedule_find(lists, &id)?;
    host.signed_check(
        admin_sig::SCHEDULE_CONFIRM_TAG,
        &pc::schedule_request_id(&id),
        &schedule_digest(&row),
        params,
    )?;
    host.confirm_schedule(&id, &row["digest"])
}

fn rules_unapproved<L: ApprovalLists>(lists: &L) -> Result<Vec<Value>, L::Error> {
    lists.ready()?;
    let listed = lists.rules()?;
    Ok(listed["rules"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|rule| rule["approvedRevision"] != rule["revision"])
        .collect())
}

fn rule_summary(rule: &Value) -> String {
    pc::rule_summary(
        rule["sentence"].as_str(),
        &rule["trigger"],
        &rule["condition"],
        &rule["action"],
    )
}

fn rule_digest(rule: &Value) -> String {
    pc::rule_digest(
        rule["id"].as_str().unwrap_or(""),
        rule["revision"].as_u64().unwrap_or(0),
        &rule_summary(rule),
    )
}

fn rule_find<L: ApprovalLists>(lists: &L, id: &str) -> Result<Value, L::Error> {
    rules_unapproved(lists)?
        .into_iter()
        .find(|rule| rule["id"].as_str() == Some(id))
        .ok_or_else(|| lists.refuse("not_found", "no rule waiting for approval has that id"))
}

/// `rule.pending`.
pub fn rule_pending<L: ApprovalLists>(lists: &L) -> Result<Value, L::Error> {
    let rows: Vec<Value> = rules_unapproved(lists)?
        .iter()
        .map(|rule| {
            json!({
                "id": rule["id"],
                "revision": rule["revision"],
                "summary": rule_summary(rule),
                "digest": rule_digest(rule),
            })
        })
        .collect();
    Ok(json!({ "rules": rows }))
}

/// `rule.approve.challenge`.
pub fn rule_challenge<L: ApprovalLists, H: PhoneApprovals<Error = L::Error>>(
    lists: &L,
    host: &H,
    params: &Value,
) -> Result<Value, H::Error> {
    let id = id_param(lists, params)?;
    let rule = rule_find(lists, &id)?;
    challenge(host, &pc::rule_request_id(&id), &rule_digest(&rule))
}

/// `rule.approve`.
pub fn rule_approve<L: ApprovalLists, H: PhoneApprovals<Error = L::Error>>(
    lists: &L,
    host: &H,
    params: &Value,
) -> Result<Value, H::Error> {
    let id = id_param(lists, params)?;
    let rule = rule_find(lists, &id)?;
    let revision = rule["revision"].as_u64().unwrap_or(0);
    if params.get("revision").and_then(Value::as_u64) != Some(revision) {
        return Err(lists.refuse(
            "rule_changed",
            "that rule was revised since you looked at it; look at it again",
        ));
    }
    host.signed_check(
        admin_sig::RULE_APPROVE_TAG,
        &pc::rule_request_id(&id),
        &rule_digest(&rule),
        params,
    )?;
    host.approve_rule(&id, revision)
}

/// The ids of everything waiting for the phone's approval, each made alert-safe by `safe`. A list that cannot
/// be read adds nothing.
pub fn waiting_ids<L: ApprovalLists>(lists: &L, safe: impl Fn(&str) -> String) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    if let Ok(items) = held_items(lists) {
        for item in items {
            ids.push(safe(&format!("approve:held:{}", item.id)));
        }
    }
    if let Ok(rows) = schedules_unconfirmed(lists) {
        for row in rows {
            if let Some(id) = row["id"].as_str() {
                ids.push(safe(&format!("approve:schedule:{id}")));
            }
        }
    }
    if let Ok(rows) = rules_unapproved(lists) {
        for rule in rows {
            if let (Some(id), Some(revision)) = (rule["id"].as_str(), rule["revision"].as_u64()) {
                ids.push(safe(&format!("approve:rule:{id}:{revision}")));
            }
        }
    }
    ids
}

/// Answers one of the held, schedule or rule methods; `None` for any other method.
pub fn route<L: ApprovalLists, H: PhoneApprovals<Error = L::Error>>(
    lists: &L,
    host: &H,
    method: &str,
    params: &Value,
) -> Option<Result<Value, L::Error>> {
    Some(match method {
        "held.list" => held_list(lists),
        "held.challenge" => held_challenge(lists, host, params),
        "held.approve" => held_approve(lists, host, params),
        "held.deny" => held_deny(lists, host, params),
        "schedule.pending" => schedule_pending(lists),
        "schedule.confirm.challenge" => schedule_challenge(lists, host, params),
        "schedule.confirm" => schedule_confirm(lists, host, params),
        "rule.pending" => rule_pending(lists),
        "rule.approve.challenge" => rule_challenge(lists, host, params),
        "rule.approve" => rule_approve(lists, host, params),
        _ => return None,
    })
}

#[cfg(test)]
mod ready_tests {
    use super::*;

    struct Off;

    impl ApprovalLists for Off {
        type Error = String;
        fn refuse(&self, code: &str, _message: &str) -> String {
            code.to_string()
        }
        fn held_scopes(&self) -> &[&str] {
            &[]
        }
        fn pending_held(&self) -> Result<Vec<HeldItem>, String> {
            Ok(Vec::new())
        }
        fn ready(&self) -> Result<(), String> {
            Err("off".to_string())
        }
        fn schedules(&self) -> Result<Value, String> {
            Ok(json!({"schedules": [{"id": "a", "confirmed": false}]}))
        }
        fn rules(&self) -> Result<Value, String> {
            Ok(json!({"rules": [{"id": "b", "revision": 1}]}))
        }
    }

    #[test]
    fn a_switched_off_host_lists_no_schedule_or_rule() {
        assert_eq!(schedule_pending(&Off), Err("off".to_string()));
        assert_eq!(rule_pending(&Off), Err("off".to_string()));
        assert_eq!(waiting_ids(&Off, str::to_string), Vec::<String>::new());
    }
}
