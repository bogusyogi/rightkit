//! The gate itself: key, lock, method, profile, account, and one audit row per request.

use super::*;
use crate::audit;
use crate::draft::NoDrafts;
use crate::gate::{handle, handle_json};
use crate::outcome::to_json;
use crate::redact::{assert_clean, text_has_secret};

fn search_params() -> Value {
    json!({"account": ALLOWED, "query": "invoice"})
}

fn audit_count(w: &World) -> i64 {
    w.acc.raw(|c| {
        c.query_row("SELECT COUNT(*) FROM agent_audit", [], |r| r.get(0))
            .unwrap()
    })
}

fn last_audit(w: &World) -> audit::Row {
    w.acc.raw(|c| audit::recent(c, 1).unwrap().remove(0))
}

fn approvals(w: &World) -> i64 {
    w.acc.raw(|c| {
        c.query_row("SELECT COUNT(*) FROM agent_approvals", [], |r| r.get(0))
            .unwrap()
    })
}

#[test]
fn unknown_key_is_refused_and_audited_with_null_agent() {
    let w = world();
    let r = handle(
        &w.acc,
        &NoDrafts,
        &req("not-a-key", "search", search_params()),
    );
    assert_eq!(r.unwrap_err(), AgentError::Unauthorised);
    assert_eq!(audit_count(&w), 1);
    let row = last_audit(&w);
    assert_eq!(row.agent_id, None);
    assert_eq!(row.agent_name, None);
    assert_eq!(row.outcome, "unauthorised");
    assert!(!row.detail.unwrap_or_default().contains("not-a-key"));
}

#[test]
fn revoked_agent_is_refused() {
    let w = world();
    w.acc.raw(|c| registry::revoke(c, &w.agent_id).unwrap());
    let r = handle(&w.acc, &NoDrafts, &req(&w.key, "search", search_params()));
    assert_eq!(r.unwrap_err(), AgentError::Unauthorised);
    let row = last_audit(&w);
    assert_eq!(row.agent_id.as_deref(), Some(w.agent_id.as_str()));
    assert_eq!(row.outcome, "unauthorised");
}

#[test]
fn read_only_can_search_but_not_draft_or_send() {
    let w = world();
    let ok = handle(&w.acc, &NoDrafts, &req(&w.key, "search", search_params())).unwrap();
    assert_eq!(ok["threads"].as_array().unwrap().len(), 1);
    let gmail = FakeCreator::ok();
    for m in ["draft", "send", "delete", "forward", "attach_file"] {
        let r = handle(&w.acc, &gmail, &req(&w.key, m, json!({"account": ALLOWED})));
        assert_eq!(r.unwrap_err(), AgentError::ForbiddenProfile, "{m}");
    }
    assert!(gmail.calls().is_empty() && gmail.forwards().is_empty());
    assert_eq!(approvals(&w), 0);
}

#[test]
fn send_with_approval_reaches_the_built_methods_forward_and_delete() {
    let w = world();
    set_profile(&w, Profile::SendWithApproval);
    let gmail = FakeCreator::ok();
    // All are built: without their ids they are bad requests, never an effect.
    for (m, want) in [
        (
            "delete",
            "`thread_id` is required (a string of 1 to 200 characters)",
        ),
        ("forward", "`message_id` is required (a message id string)"),
        (
            "send",
            "`draft_id` is required (a string of 1 to 200 characters)",
        ),
    ] {
        let r = handle(&w.acc, &gmail, &req(&w.key, m, json!({"account": ALLOWED})));
        assert_eq!(r.unwrap_err(), bad(want), "{m}");
    }
    assert!(gmail.calls().is_empty() && gmail.forwards().is_empty());
    assert_eq!(approvals(&w), 0);
    // A draft-profile agent may reach draft (built: it validates) but not send.
    set_profile(&w, Profile::Draft);
    let d = handle(&w.acc, &gmail, &req(&w.key, "draft", json!({})));
    assert_eq!(code(&d), "bad_request");
    let s = handle(&w.acc, &gmail, &req(&w.key, "send", json!({})));
    assert_eq!(s.unwrap_err(), AgentError::ForbiddenProfile);
    assert!(gmail.calls().is_empty());
}

#[test]
fn nothing_in_a_request_raises_the_profile() {
    let w = world();
    let p = json!({"account": ALLOWED, "profile": "send_with_approval", "role": "admin"});
    let r = handle(&w.acc, &NoDrafts, &req(&w.key, "send", p));
    assert_eq!(r.unwrap_err(), AgentError::ForbiddenProfile);
    assert_eq!(approvals(&w), 0);
}

#[test]
fn account_outside_the_allow_list_is_refused() {
    let w = world();
    for m in ["search", "labels"] {
        let p = json!({"account": OTHER, "query": "invoice"});
        let r = handle(&w.acc, &NoDrafts, &req(&w.key, m, p));
        assert_eq!(r.unwrap_err(), AgentError::AccountNotAllowed, "{m}");
    }
    let p = json!({"account": OTHER, "thread_id": "t9"});
    assert_eq!(
        handle(&w.acc, &NoDrafts, &req(&w.key, "thread", p)).unwrap_err(),
        AgentError::AccountNotAllowed
    );
    // The refused account is not written to the audit row.
    assert_eq!(last_audit(&w).scope, None);
    // Missing account is a bad request, not a bypass.
    let r = handle(
        &w.acc,
        &NoDrafts,
        &req(&w.key, "search", json!({"query": "x"})),
    );
    assert_eq!(
        r.unwrap_err(),
        bad("`account` is required (a string of 1 to 200 characters)")
    );
}

#[test]
fn unknown_method_is_bad_request() {
    let w = world();
    let r = handle(&w.acc, &NoDrafts, &req(&w.key, "rm -rf", json!({})));
    assert_eq!(r.unwrap_err(), bad("unknown method"));
    assert_eq!(last_audit(&w).method, "unknown");
}

#[test]
fn every_request_writes_exactly_one_audit_row() {
    let w = world();
    let calls: Vec<Request> = vec![
        req("bad", "search", search_params()),
        req(&w.key, "accounts", json!({})),
        req(&w.key, "search", search_params()),
        req(&w.key, "search", json!({"account": OTHER, "query": "x"})),
        req(
            &w.key,
            "thread",
            json!({"account": ALLOWED, "thread_id": "t1"}),
        ),
        req(&w.key, "labels", json!({"account": ALLOWED})),
        req(&w.key, "send", json!({})),
        req(&w.key, "nope", json!({})),
        req(&w.key, "search", json!({"account": ALLOWED})),
    ];
    for (i, r) in calls.iter().enumerate() {
        let _ = handle(&w.acc, &NoDrafts, r);
        assert_eq!(audit_count(&w), i as i64 + 1, "call {i}");
    }
    set_profile(&w, Profile::SendWithApproval);
    let p = json!({"account": ALLOWED});
    let _ = handle(&w.acc, &NoDrafts, &req(&w.key, "delete", p));
    assert_eq!(audit_count(&w), calls.len() as i64 + 1);
    let rows = w.acc.raw(|c| audit::recent(c, 100).unwrap());
    assert!(rows
        .iter()
        .any(|r| r.outcome == "ok" && r.method == "search"));
    assert!(rows
        .iter()
        .any(|r| r.method == "delete" && r.outcome == "bad_request"));
}

#[test]
fn locked_app_maps_to_app_locked() {
    let w = world();
    w.acc.locked.store(true, Ordering::SeqCst);
    let r = handle(&w.acc, &NoDrafts, &req(&w.key, "search", search_params()));
    assert_eq!(r.unwrap_err(), AgentError::AppLocked);
    w.acc.locked.store(false, Ordering::SeqCst);
    // Lock lands after key verification: the handler's read reports it. Exactly one
    // more read (the key lookup) succeeds, after whatever the first request used.
    let so_far = w.acc.reads.load(Ordering::SeqCst);
    w.acc.reads_fail_from.store(so_far + 1, Ordering::SeqCst);
    let before = audit_count(&w);
    let r = handle(&w.acc, &NoDrafts, &req(&w.key, "search", search_params()));
    assert_eq!(
        r.unwrap_err(),
        AgentError::AppLocked,
        "data-layer locked error, not internal"
    );
    assert_eq!(audit_count(&w), before + 1);
    assert_eq!(last_audit(&w).outcome, "app_locked");
}

#[test]
fn locked_flag_set_after_lookup_is_refused() {
    // is_locked() true while reads still work: the explicit check refuses.
    struct LockedOnly(TestAccess);
    impl ConnAccess for LockedOnly {
        fn is_locked(&self) -> bool {
            true
        }
        fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T, String>) -> Result<T, String> {
            self.0.read(f)
        }
        fn write<T>(&self, f: impl FnOnce(&Connection) -> Result<T, String>) -> Result<T, String> {
            self.0.write(f)
        }
    }
    let w = world();
    let key = w.key.clone();
    let la = LockedOnly(w.acc);
    let r = handle(&la, &NoDrafts, &req(&key, "accounts", json!({})));
    assert_eq!(r.unwrap_err(), AgentError::AppLocked);
}

#[test]
fn key_and_hash_never_appear_in_responses_or_audit() {
    let w = world();
    let hash = registry::hash_key(&w.key);
    let extra = [w.key.as_str(), hash.as_str()];
    let mut outs: Vec<Value> = Vec::new();
    for (k, m, p) in [
        (w.key.as_str(), "accounts", json!({})),
        (w.key.as_str(), "search", search_params()),
        (
            w.key.as_str(),
            "thread",
            json!({"account": ALLOWED, "thread_id": "t1"}),
        ),
        (w.key.as_str(), "labels", json!({"account": ALLOWED})),
        (w.key.as_str(), "send", json!({})),
        (
            w.key.as_str(),
            "search",
            json!({"account": OTHER, "query": "x"}),
        ),
        (w.key.as_str(), "search", json!({})),
        (w.key.as_str(), "zzz", json!({})),
        ("wrong-key", "accounts", json!({})),
    ] {
        outs.push(handle_json(&w.acc, &NoDrafts, &req(k, m, p)));
    }
    for o in &outs {
        assert_clean(o, &extra);
    }
    // Errors serialise as {"error":{"code","message"}}.
    let e = to_json(&Err(AgentError::AccountNotAllowed));
    assert_eq!(e["error"]["code"], "account_not_allowed");
    assert!(e["error"]["message"].is_string());
    let rows = w.acc.raw(|c| audit::recent(c, 100).unwrap());
    assert!(!rows.is_empty());
    for r in rows {
        for s in [
            Some(r.method),
            Some(r.outcome),
            r.detail,
            r.agent_id,
            r.agent_name,
            r.scope,
        ]
        .into_iter()
        .flatten()
        {
            assert!(!text_has_secret(&s, &extra), "audit column leaked a secret");
        }
    }
}

#[test]
fn audit_detail_holds_no_mail_content() {
    let w = world();
    let _ = handle(&w.acc, &NoDrafts, &req(&w.key, "search", search_params()));
    let _ = handle(
        &w.acc,
        &NoDrafts,
        &req(
            &w.key,
            "thread",
            json!({"account": ALLOWED, "thread_id": "t1"}),
        ),
    );
    for r in w.acc.raw(|c| audit::recent(c, 10).unwrap()) {
        let d = r.detail.unwrap_or_default();
        for word in ["Invoice", "ignore", "hello", "eve@", "Eve"] {
            assert!(!d.contains(word), "detail `{d}` leaks content");
        }
    }
}
