//! Rule-level tests over in-memory stores of the host ports. Two faults are pinned here: the keyword filter applies
//! before the evaluate limit, and approving a `dm` proposal re-checks the opt-out and any sent or in-flight reply.
use std::cell::{Cell, RefCell};

use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::{ChannelLookup, WriteTxn};
use serde_json::{json, Value};

use crate::protocol::TriggerProposal;
use crate::store::{
    CommentRow, Decision, NewProposal, Outcome, PrivateReplyLedger, ProposalRow, RuleRow, TextGate,
    TriggerStore,
};
use crate::{dispatch, Fail};

const NOW: &str = "2026-12-24T10:05:00Z";

#[derive(Default)]
struct MemStore {
    rules: RefCell<Vec<RuleRow>>,
    comments: Vec<CommentRow>,
    /// (rule id, comment event id) pairs that already hold a proposal.
    proposed: RefCell<Vec<(String, String)>>,
    proposals: RefCell<Vec<ProposalRow>>,
    /// (proposal id, claimed_at) for approved proposals.
    claims: RefCell<Vec<(String, String)>>,
    rate: Cell<Option<i64>>,
}

impl ChannelLookup for MemStore {
    fn channel_known(
        &self,
        _venture: &str,
        _channel: &str,
        _account: Option<&str>,
    ) -> Result<bool, Fail> {
        Ok(true)
    }
}

impl WriteTxn for MemStore {
    fn write_txn(&self, body: &mut dyn FnMut() -> Result<(), Fail>) -> Result<(), Fail> {
        body()
    }
}

impl TriggerStore for MemStore {
    fn rule_rows(&self, _scope: &Scope) -> Result<Vec<RuleRow>, Fail> {
        Ok(self.rules.borrow().clone())
    }

    fn rule_created_at(&self, _scope: &Scope, rule_id: &str) -> Result<Option<String>, Fail> {
        Ok(self
            .rules
            .borrow()
            .iter()
            .find(|r| r.rule_id == rule_id)
            .map(|r| r.created_at.clone()))
    }

    fn rule_count(&self, _scope: &Scope) -> Result<i64, Fail> {
        Ok(self.rules.borrow().len() as i64)
    }

    fn upsert_rule(&self, rule: &RuleRow) -> Result<(), Fail> {
        let mut rules = self.rules.borrow_mut();
        let position = rules.iter().position(|r| r.rule_id == rule.rule_id);
        match position {
            Some(i) => {
                let existing = &mut rules[i];
                existing.platform = rule.platform.clone();
                existing.trigger_kind = rule.trigger_kind.clone();
                existing.keyword = rule.keyword.clone();
                existing.action_kind = rule.action_kind.clone();
                existing.action_text = rule.action_text.clone();
                existing.updated_at = rule.updated_at.clone();
            }
            None => rules.push(rule.clone()),
        }
        Ok(())
    }

    fn delete_rule(&self, _scope: &Scope, rule_id: &str) -> Result<bool, Fail> {
        let mut rules = self.rules.borrow_mut();
        let before = rules.len();
        rules.retain(|r| r.rule_id != rule_id);
        Ok(rules.len() != before)
    }

    fn put_rate(&self, _scope: &Scope, per_hour: u32, _stamp: &str) -> Result<(), Fail> {
        self.rate.set(Some(i64::from(per_hour)));
        Ok(())
    }

    fn rate(&self, _scope: &Scope) -> Result<Option<i64>, Fail> {
        Ok(self.rate.get())
    }

    fn open_comments(
        &self,
        _scope: &Scope,
        _platform: &str,
        rule_id: &str,
        after: Option<(&str, &str)>,
        limit: i64,
    ) -> Result<Vec<CommentRow>, Fail> {
        let proposed = self.proposed.borrow();
        let mut rows: Vec<CommentRow> = self
            .comments
            .iter()
            .filter(|c| {
                !proposed
                    .iter()
                    .any(|(r, s)| r.as_str() == rule_id && s.as_str() == c.event_id.as_str())
            })
            .filter(|c| match after {
                None => true,
                Some((at, id)) => (c.received_at.as_str(), c.event_id.as_str()) < (at, id),
            })
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            (b.received_at.as_str(), b.event_id.as_str())
                .cmp(&(a.received_at.as_str(), a.event_id.as_str()))
        });
        rows.truncate(limit as usize);
        Ok(rows)
    }

    fn insert_proposal(&self, p: &NewProposal<'_>) -> Result<bool, Fail> {
        let mut proposals = self.proposals.borrow_mut();
        if proposals
            .iter()
            .any(|row| row.proposal.proposal_id == p.proposal_id)
        {
            return Ok(false);
        }
        let proposal = TriggerProposal {
            scope: p.scope.clone(),
            proposal_id: p.proposal_id.to_string(),
            rule_id: p.rule_id.to_string(),
            platform: p.platform.to_string(),
            trigger_kind: p.trigger_kind.to_string(),
            action_kind: p.action_kind.to_string(),
            subject_kind: p.subject_kind.to_string(),
            subject_id: p.subject_id.to_string(),
            subject_time: p.subject_time.map(str::to_string),
            text: p.text.to_string(),
            evidence: Value::Null,
            state: "pending".to_string(),
            decided_by: None,
            decided_at: None,
            decision_reason: None,
            outcome_detail: String::new(),
            created_at: p.stamp.to_string(),
            updated_at: p.stamp.to_string(),
        };
        proposals.push(ProposalRow {
            proposal,
            evidence_json: p.evidence_json.to_string(),
        });
        self.proposed
            .borrow_mut()
            .push((p.rule_id.to_string(), p.subject_id.to_string()));
        Ok(true)
    }

    fn load_proposal(
        &self,
        _scope: &Scope,
        proposal_id: &str,
    ) -> Result<Option<ProposalRow>, Fail> {
        Ok(self
            .proposals
            .borrow()
            .iter()
            .find(|r| r.proposal.proposal_id == proposal_id)
            .cloned())
    }

    fn list_proposals(
        &self,
        _scope: &Scope,
        state: Option<&str>,
        limit: i64,
    ) -> Result<Vec<ProposalRow>, Fail> {
        Ok(self
            .proposals
            .borrow()
            .iter()
            .filter(|r| state.map_or(true, |s| r.proposal.state == s))
            .take(limit as usize)
            .cloned()
            .collect())
    }

    fn claims_since(&self, _scope: &Scope, since: &str) -> Result<(i64, Option<String>), Fail> {
        let claims = self.claims.borrow();
        let mut count = 0_i64;
        let mut oldest: Option<String> = None;
        for (_, at) in claims.iter().filter(|(_, at)| at.as_str() > since) {
            count += 1;
            let older = match &oldest {
                None => true,
                Some(o) => at.as_str() < o.as_str(),
            };
            if older {
                oldest = Some(at.clone());
            }
        }
        Ok((count, oldest))
    }

    fn dm_claimed(
        &self,
        _scope: &Scope,
        platform: &str,
        subject_id: &str,
        except_proposal_id: &str,
    ) -> Result<bool, Fail> {
        Ok(self.proposals.borrow().iter().any(|r| {
            let p = &r.proposal;
            p.action_kind == "dm"
                && p.platform == platform
                && p.subject_id == subject_id
                && p.proposal_id != except_proposal_id
                && (p.state == "approved" || p.state == "executed")
        }))
    }

    fn set_decision(&self, d: &Decision<'_>) -> Result<usize, Fail> {
        let mut proposals = self.proposals.borrow_mut();
        let Some(row) = proposals
            .iter_mut()
            .find(|r| r.proposal.proposal_id == d.proposal_id && r.proposal.state == "pending")
        else {
            return Ok(0);
        };
        row.proposal.state = d.state.to_string();
        row.proposal.decided_by = Some(d.by.to_string());
        row.proposal.decided_at = Some(d.stamp.to_string());
        row.proposal.decision_reason = d.reason.map(str::to_string);
        row.proposal.updated_at = d.stamp.to_string();
        if let Some(at) = d.claimed_at {
            self.claims
                .borrow_mut()
                .push((d.proposal_id.to_string(), at.to_string()));
        }
        Ok(1)
    }

    fn set_outcome(&self, o: &Outcome<'_>) -> Result<usize, Fail> {
        let mut proposals = self.proposals.borrow_mut();
        let Some(row) = proposals
            .iter_mut()
            .find(|r| r.proposal.proposal_id == o.proposal_id && r.proposal.state == "approved")
        else {
            return Ok(0);
        };
        row.proposal.state = o.state.to_string();
        row.proposal.outcome_detail = o.detail.to_string();
        row.proposal.updated_at = o.stamp.to_string();
        Ok(1)
    }
}

/// A text gate with a fixed disposition (`None` gives none).
struct Gate(Option<&'static str>);

impl TextGate for Gate {
    fn disposition(
        &self,
        _scope: &Scope,
        _subject_id: &str,
        _text: &str,
        _now: &str,
    ) -> Result<Option<String>, Fail> {
        Ok(self.0.map(str::to_string))
    }
}

#[derive(Default)]
struct Ledger {
    /// (event id, outcome) pairs.
    outcomes: RefCell<Vec<(String, String)>>,
    /// Sender ids that opted out.
    opted_out: RefCell<Vec<String>>,
}

impl PrivateReplyLedger for Ledger {
    fn outcome_of(&self, event_id: &str) -> Result<Option<String>, Fail> {
        Ok(self
            .outcomes
            .borrow()
            .iter()
            .find(|(e, _)| e.as_str() == event_id)
            .map(|(_, o)| o.clone()))
    }

    fn opted_out(&self, _scope: &Scope, sender: &str) -> Result<bool, Fail> {
        Ok(self.opted_out.borrow().iter().any(|s| s.as_str() == sender))
    }
}

fn scope() -> Value {
    json!({ "venture": "v1", "channel": "c1", "account": "a1" })
}

fn comment(event_id: &str, received_at: &str, text: &str, sender: &str) -> CommentRow {
    CommentRow {
        event_id: event_id.to_string(),
        sender: Some(sender.to_string()),
        recipient: Some("a1".to_string()),
        text: Some(text.to_string()),
        event_time: Some(received_at.to_string()),
        received_at: received_at.to_string(),
    }
}

fn call(
    store: &MemStore,
    gate: &Gate,
    ledger: &Ledger,
    method: &str,
    input: Value,
) -> Result<Value, Fail> {
    dispatch(store, gate, ledger, method, input)
}

fn put_rule(store: &MemStore, gate: &Gate, ledger: &Ledger, action: Value) {
    let out = call(
        store,
        gate,
        ledger,
        "trigger.rule_put",
        json!({
            "scope": scope(),
            "rule_id": "r1",
            "platform": "instagram",
            "trigger": { "kind": "comment_keyword", "keyword": "price" },
            "action": action,
            "now": NOW,
        }),
    );
    assert!(out.is_ok(), "rule_put refused: {out:?}");
}

#[test]
fn keyword_filter_applies_before_the_limit() {
    // Three newer comments do not hold the keyword; two older ones do. A limit of two must still find both.
    let store = MemStore {
        comments: vec![
            comment("n1", "2026-12-24T10:03:00Z", "love it", "u1"),
            comment("n2", "2026-12-24T10:03:00Z", "nice", "u2"),
            comment("n3", "2026-12-24T10:03:00Z", "hello", "u3"),
            comment("m1", "2026-12-24T09:00:00Z", "price please", "u4"),
            comment("m2", "2026-12-24T09:00:00Z", "what is the price?", "u5"),
        ],
        ..Default::default()
    };
    let gate = Gate(Some("pass"));
    let ledger = Ledger::default();
    put_rule(
        &store,
        &gate,
        &ledger,
        json!({ "kind": "reply", "text": "Link in bio" }),
    );

    let out = call(
        &store,
        &gate,
        &ledger,
        "trigger.evaluate",
        json!({ "scope": scope(), "limit": 2, "now": NOW }),
    )
    .expect("evaluate");
    assert_eq!(out["created"], json!(2));
    let ids: Vec<&str> = out["proposals"]
        .as_array()
        .expect("proposals")
        .iter()
        .filter_map(|p| p["subject_id"].as_str())
        .collect();
    assert_eq!(ids, vec!["m2", "m1"]);
}

#[test]
fn keyword_filter_reads_past_the_first_page() {
    // 250 newer comments without the keyword come before the one match: the scan pages past them.
    let mut comments: Vec<CommentRow> = (0..250)
        .map(|i| comment(&format!("n{i:03}"), "2026-12-24T10:03:00Z", "love it", "u1"))
        .collect();
    comments.push(comment("m1", "2026-12-24T09:00:00Z", "price", "u2"));
    let store = MemStore {
        comments,
        ..Default::default()
    };
    let gate = Gate(Some("pass"));
    let ledger = Ledger::default();
    put_rule(
        &store,
        &gate,
        &ledger,
        json!({ "kind": "reply", "text": "Link in bio" }),
    );

    let out = call(
        &store,
        &gate,
        &ledger,
        "trigger.evaluate",
        json!({ "scope": scope(), "limit": 1, "now": NOW }),
    )
    .expect("evaluate");
    assert_eq!(out["created"], json!(1));
    assert_eq!(out["proposals"][0]["subject_id"], json!("m1"));
}

/// A `dm` rule with one matching comment from `u1`, proposed; returns the proposal id.
fn dm_proposal(store: &MemStore, gate: &Gate, ledger: &Ledger) -> String {
    put_rule(
        store,
        gate,
        ledger,
        json!({ "kind": "dm", "text": "Here is the link" }),
    );
    let out = call(
        store,
        gate,
        ledger,
        "trigger.evaluate",
        json!({ "scope": scope(), "now": NOW }),
    )
    .expect("evaluate");
    assert_eq!(out["created"], json!(1));
    out["proposals"][0]["proposal_id"]
        .as_str()
        .expect("proposal id")
        .to_string()
}

fn approve(
    store: &MemStore,
    gate: &Gate,
    ledger: &Ledger,
    proposal_id: &str,
) -> Result<Value, Fail> {
    call(
        store,
        gate,
        ledger,
        "trigger.proposal_decide",
        json!({
            "scope": scope(),
            "proposal_id": proposal_id,
            "decision": "approve",
            "by": "adrian",
            "now": NOW,
        }),
    )
}

fn seeded_dm_store() -> MemStore {
    MemStore {
        comments: vec![comment("ev1", "2026-12-24T10:00:00Z", "price please", "u1")],
        ..Default::default()
    }
}

fn state_of(store: &MemStore) -> String {
    store.proposals.borrow()[0].proposal.state.clone()
}

#[test]
fn dm_approval_proceeds_when_the_reply_is_still_allowed() {
    let store = seeded_dm_store();
    let gate = Gate(Some("pass"));
    let ledger = Ledger::default();
    let id = dm_proposal(&store, &gate, &ledger);
    let out = approve(&store, &gate, &ledger, &id).expect("approve");
    assert_eq!(out["deferred"], json!(false));
    assert_eq!(state_of(&store), "approved");
}

#[test]
fn dm_approval_refuses_a_sender_who_opted_out_after_the_proposal() {
    let store = seeded_dm_store();
    let gate = Gate(Some("pass"));
    let ledger = Ledger::default();
    let id = dm_proposal(&store, &gate, &ledger);
    ledger.opted_out.borrow_mut().push("u1".to_string());
    match approve(&store, &gate, &ledger, &id) {
        Err((code, _)) => assert_eq!(code, "dm_blocked"),
        Ok(v) => panic!("approval of an opted-out sender went through: {v}"),
    }
    assert_eq!(state_of(&store), "pending");
}

#[test]
fn dm_approval_refuses_a_reply_already_sent_or_in_flight() {
    for outcome in ["sending", "sent", "unknown"] {
        let store = seeded_dm_store();
        let gate = Gate(Some("pass"));
        let ledger = Ledger::default();
        let id = dm_proposal(&store, &gate, &ledger);
        ledger
            .outcomes
            .borrow_mut()
            .push(("ev1".to_string(), outcome.to_string()));
        match approve(&store, &gate, &ledger, &id) {
            Err((code, _)) => assert_eq!(code, "dm_blocked", "outcome {outcome}"),
            Ok(v) => panic!("approval after a {outcome} reply went through: {v}"),
        }
        assert_eq!(state_of(&store), "pending");
    }
}

#[test]
fn dm_approval_allows_a_refused_earlier_attempt() {
    // A refused attempt sent nothing, so it does not block the approval.
    let store = seeded_dm_store();
    let gate = Gate(Some("pass"));
    let ledger = Ledger::default();
    let id = dm_proposal(&store, &gate, &ledger);
    ledger
        .outcomes
        .borrow_mut()
        .push(("ev1".to_string(), "refused".to_string()));
    approve(&store, &gate, &ledger, &id).expect("approve after a refused attempt");
    assert_eq!(state_of(&store), "approved");
}

#[test]
fn only_one_of_two_replies_to_one_comment_can_be_approved() {
    let store = seeded_dm_store();
    let gate = Gate(Some("pass"));
    let ledger = Ledger::default();
    let first = dm_proposal(&store, &gate, &ledger);
    // What a second matching rule leaves behind: the same comment, another proposal.
    let mut second = store.proposals.borrow()[0].clone();
    second.proposal.proposal_id = "second".to_string();
    store.proposals.borrow_mut().push(second);
    approve(&store, &gate, &ledger, &first).expect("first approval");
    match approve(&store, &gate, &ledger, "second") {
        Err((code, _)) => assert_eq!(code, "dm_blocked"),
        Ok(v) => panic!("a second reply to the same comment was approved: {v}"),
    }
}
