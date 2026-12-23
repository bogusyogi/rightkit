//! The agent-facing half of send: `send` and `approval` through the gate. A request only ever
//! creates a pending approval; nothing here can send.

use super::*;
use crate::approval_store as store;
use crate::redact::{assert_clean, text_has_secret};

const NOT_OWN: &str = "That draft was not created by this agent in this account.";

#[test]
fn read_only_and_draft_profiles_cannot_send() {
    let s = sender();
    s.own_draft("d1");
    for p in [Profile::ReadOnly, Profile::Draft] {
        set_profile(&s.w, p);
        let r = s.send("d1").result;
        assert_eq!(r.unwrap_err(), AgentError::ForbiddenProfile);
    }
    assert_eq!(s.approvals(), 0, "no approval was created");
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn approval_needs_the_draft_profile() {
    let s = sender();
    let id = s.request("d1");
    set_profile(&s.w, Profile::ReadOnly);
    assert_eq!(s.status(&id).unwrap_err(), AgentError::ForbiddenProfile);
    set_profile(&s.w, Profile::Draft);
    assert_eq!(s.status(&id).unwrap()["status"], "pending");
}

#[test]
fn a_disallowed_account_is_refused() {
    let s = sender();
    let p = json!({"account": OTHER, "draft_id": "d1"});
    let r = s.call(&s.w.key, "send", p).result;
    assert_eq!(r.unwrap_err(), AgentError::AccountNotAllowed);
    assert_eq!(s.approvals(), 0);
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn only_drafts_this_agent_created_in_this_account_can_be_sent() {
    let s = sender();
    // Never recorded.
    let r = s.send("nobody-made-this").result;
    assert_eq!(r.unwrap_err(), bad(NOT_OWN));
    // Recorded for another agent.
    let (other_id, _) = second_agent(&s.w, ALLOWED, Profile::SendWithApproval);
    s.w.acc.raw(|c| {
        store::record_draft(c, &other_id, ALLOWED, "theirs", "h", 1).unwrap();
    });
    assert_eq!(s.send("theirs").result.unwrap_err(), bad(NOT_OWN));
    // Recorded for this agent, but in another account.
    s.w.acc.raw(|c| {
        store::record_draft(c, &s.w.agent_id, OTHER, "elsewhere", "h", 1).unwrap();
    });
    assert_eq!(s.send("elsewhere").result.unwrap_err(), bad(NOT_OWN));
    assert_eq!(s.approvals(), 0);
    assert!(s.mailer.sent().is_empty());
    // A draft made through the agent `draft` command is recorded and sendable.
    let p = json!({"account": ALLOWED, "to": [RCPT], "subject": SUBJECT, "body": BODY});
    let made = s.call(&s.w.key, "draft", p).result.unwrap();
    let id = made["draft_id"].as_str().unwrap();
    assert_eq!(s.send(id).result.unwrap()["status"], "approval_pending");
}

#[test]
fn draft_records_the_hash_of_what_was_validated() {
    let s = sender();
    let p = json!({"account": ALLOWED, "to": [RCPT], "bcc": ["hidden-marker@example.com"],
                   "subject": SUBJECT, "body": BODY});
    s.call(&s.w.key, "draft", p).result.unwrap();
    let hash = s.w.acc.raw(|c| {
        store::draft_hash(c, &s.w.agent_id, ALLOWED, "d-1")
            .unwrap()
            .unwrap()
    });
    // The same content read back from Gmail hashes the same.
    assert_eq!(hash, sample_draft().creation_hash());
    let mut edited = sample_draft();
    edited.body.push_str(" and more");
    assert_ne!(hash, edited.creation_hash());
}

#[test]
fn send_returns_pending_at_once_and_sends_nothing() {
    let s = sender();
    s.own_draft("d1");
    let h = s.send("d1");
    let v = h.result.unwrap();
    assert_eq!(v["status"], "approval_pending");
    let id = v["approval_id"].as_str().unwrap();
    assert_eq!(h.new_approval.as_deref(), Some(id));
    assert_eq!(
        v["expires_at"].as_i64().unwrap(),
        s.clock.now_ms() + 15 * 60 * 1000
    );
    assert!(s.mailer.sent().is_empty());
    assert_eq!(s.mailer.fetches.load(Ordering::SeqCst), 0);
    assert_eq!(s.status(id).unwrap()["status"], "pending");
    // Asking again for the same draft returns the same approval and does not
    // alert the user a second time.
    let again = s.send("d1");
    assert_eq!(again.result.unwrap()["approval_id"], id);
    assert_eq!(again.new_approval, None);
}

#[test]
fn unknown_and_foreign_approval_ids_look_the_same() {
    let s = sender();
    let id = s.request("d1");
    let (_, other_key) = second_agent(&s.w, ALLOWED, Profile::Draft);
    let foreign = s.call(&other_key, "approval", json!({"approval_id": id}));
    let unknown = s.call(&other_key, "approval", json!({"approval_id": "nope"}));
    let (a, b) = (foreign.result.unwrap_err(), unknown.result.unwrap_err());
    assert_eq!(a, b);
    assert_eq!(a, bad("No such approval."));
    // Its creator still sees it.
    assert_eq!(s.status(&id).unwrap()["status"], "pending");
}

#[test]
fn unknown_parameters_are_refused() {
    let s = sender();
    s.own_draft("d1");
    let p = json!({"account": ALLOWED, "draft_id": "d1", "approve": true});
    let r = s.call(&s.w.key, "send", p).result;
    assert_eq!(r.unwrap_err(), bad("unknown parameter `approve`"));
    let p = json!({"approval_id": "x", "decision": "approve"});
    let r = s.call(&s.w.key, "approval", p).result;
    assert_eq!(r.unwrap_err(), bad("unknown parameter `decision`"));
    assert_eq!(s.approvals(), 0);
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn the_method_table_has_no_way_to_approve_or_deny() {
    let names: Vec<&str> = crate::gate::method_names().collect();
    for n in &names {
        for banned in ["approve", "deny", "decide", "confirm"] {
            assert!(!n.contains(banned), "{n}");
        }
    }
    let s = sender();
    let id = s.request("d1");
    for m in ["approve", "deny", "decide", "approval_approve", "approvals"] {
        let r = s.call(&s.w.key, m, json!({"approval_id": id})).result;
        assert_eq!(r.unwrap_err(), bad("unknown method"), "{m}");
    }
    assert_eq!(s.status(&id).unwrap()["status"], "pending");
    assert!(s.mailer.sent().is_empty());
}

#[test]
fn replies_and_audit_rows_carry_no_content() {
    let s = sender();
    let id = s.request("d1");
    let hash = s.card_hash(&id);
    s.approve(&id, &hash).unwrap();
    let id2 = s.request("d2");
    s.deny(&id2).unwrap();
    let id3 = s.request("d3");
    s.mailer.edit(|d| d.body.push('!'));
    s.approve(&id3, &hash).unwrap();
    let mut replies = Vec::new();
    for r in [
        s.status(&id),
        s.status(&id2),
        s.status(&id3),
        s.send("d1").result,
    ] {
        replies.push(crate::outcome::to_json(&r));
    }
    let key_hash = registry::hash_key(&s.w.key);
    let extra = [
        s.w.key.as_str(),
        key_hash.as_str(),
        "MARKER",
        "marker",
        hash.as_str(),
    ];
    for r in &replies {
        assert_clean(r, &extra);
    }
    let rows = s.audit();
    assert!(rows.iter().any(|r| r.outcome == "sent"));
    assert!(rows.iter().any(|r| r.outcome == "denied"));
    assert!(rows.iter().any(|r| r.outcome == "send_failed"));
    for r in rows {
        let cols = [r.detail, Some(r.method), Some(r.outcome), r.agent_name];
        for c in cols.into_iter().flatten() {
            assert!(!text_has_secret(&c, &extra), "audit column leaked content");
        }
    }
}
