//! What the host passes on, against an engine double that answers more than it should.

use std::cell::RefCell;

use serde_json::{json, Value};

use super::Host;
use crate::identity::{Browser, Caller};
use crate::upstream::{Gate, Upstream, UpstreamError, AUTHORIZE};

/// Records every call. Its answers carry fields the host must not pass on.
#[derive(Default)]
struct Engine(RefCell<Vec<(String, Value)>>);

impl Upstream for &Engine {
    fn call(&self, method: &str, params: Value) -> Result<Value, UpstreamError> {
        self.0.borrow_mut().push((method.to_string(), params));
        match method {
            "vault.matches" => Ok(
                json!({ "items": [{ "id": "a", "kind": "login", "title": "T",
                "username": "u", "origins": ["https://shop.example"] }] }),
            ),
            "vault.totp" => {
                Ok(json!({ "code": "123456", "valid_for_seconds": 9, "period": 30, "seed": "no" }))
            }
            "vault.generate" => Ok(json!({ "value": "made-up", "entropy_bits": 90 })),
            "vault.status" => Ok(json!({ "exists": true, "unlocked": false, "account": "no",
                "device_unlock": { "state": "enrolled", "mechanism": "no" } })),
            "vault.fill.list" => Ok(
                json!({ "items": [{ "id": "c", "title": "Card", "label": "4242", "number": "no" }] }),
            ),
            "vault.fill.reveal" => Ok(json!({ "holder": "A", "number": "4242424242424242",
                "expiry_month": "04", "expiry_year": "2031", "cvc": "123", "pin": "no" })),
            _ => Err(UpstreamError::Refused),
        }
    }
}

/// Stands for the engine's pairing check, which has its own tests where it lives: `signature` "good" passes.
struct Check;

impl Gate for Check {
    fn ask_gate(&self, method: &str, params: Value) -> Result<Value, UpstreamError> {
        if method != AUTHORIZE {
            return Ok(json!({ "state": "pending", "code": "000000", "key": "no" }));
        }
        if params["signature"] != "good" {
            return Err(UpstreamError::Unpaired);
        }
        Ok(json!({ "token": "t", "expires_in": 15, "other": "no", "result": { "items": [] } }))
    }
}

/// An engine that has stopped.
struct Stopped;

impl Upstream for Stopped {
    fn call(&self, _: &str, _: Value) -> Result<Value, UpstreamError> {
        Err(UpstreamError::Unavailable)
    }
}

impl Gate for Stopped {
    fn ask_gate(&self, _: &str, _: Value) -> Result<Value, UpstreamError> {
        Err(UpstreamError::Unavailable)
    }
}

fn send(engine: &Engine, method: &str, params: Value, gate: bool) -> Value {
    let caller = Caller {
        browser: Browser::Chromium,
        extension_id: "synthetic".to_string(),
    };
    let request = json!({ "v": 1, "id": "1", "method": method, "params": params });
    let mut host = Host::new("com.example.vault", engine, caller);
    if gate {
        host = host.with_gate(Box::new(Check));
    }
    let reply = host.handle(request.to_string().as_bytes());
    serde_json::from_slice(&reply).unwrap_or_default()
}

fn signed(method: &str, params: Value, signature: &str) -> Value {
    let body = json!({ "method": method, "params": params, "counter": 1 }).to_string();
    json!({ "key": "k", "body": body, "signature": signature })
}

fn ask(engine: &Engine, method: &str, params: Value) -> Value {
    send(engine, "signed", signed(method, params, "good"), true)
}

fn page(extra: Value) -> Value {
    let mut page = json!({ "origin": "https://shop.example", "top_origin": "https://shop.example", "frame_id": 0 });
    if let (Some(page), Some(extra)) = (page.as_object_mut(), extra.as_object()) {
        page.extend(extra.clone());
    }
    page
}

fn result(reply: &Value) -> Value {
    reply.get("result").cloned().unwrap_or_default()
}

fn error(reply: &Value) -> Option<&str> {
    reply.pointer("/error/code")?.as_str()
}

#[test]
fn status_says_only_whether_the_device_unlock_is_ready() {
    let engine = Engine::default();
    let status = ask(&engine, "status", json!({}));
    assert_eq!(
        result(&status),
        json!({ "exists": true, "unlocked": false, "device_unlock_ready": true })
    );
}

#[test]
fn a_picked_card_is_rebuilt_field_by_field_and_its_code_only_when_asked() {
    let engine = Engine::default();
    let list = ask(&engine, "profiles", page(json!({ "kind": "card" })));
    assert_eq!(
        result(&list),
        json!({ "items": [{ "id": "c", "title": "Card", "label": "4242", "address": null }] })
    );
    let card = json!({ "holder": "A", "number": "4242424242424242", "expiry_month": "04", "expiry_year": "2031" });
    let plain = ask(
        &engine,
        "profile_fill",
        page(json!({ "kind": "card", "item_id": "c" })),
    );
    assert_eq!(result(&plain), card);
    let with = ask(
        &engine,
        "profile_fill",
        page(json!({ "kind": "card", "item_id": "c", "cvc": true })),
    );
    assert_eq!(result(&with).get("cvc"), Some(&json!("123")));
    assert_eq!(result(&with).get("pin"), None);
}

#[test]
fn a_code_needs_a_match_and_a_password_is_made_with_the_site_rules() {
    let engine = Engine::default();
    let code = ask(&engine, "totp", page(json!({ "item_id": "a" })));
    assert_eq!(
        result(&code),
        json!({ "code": "123456", "valid_for_seconds": 9, "period": 30 })
    );
    let other = ask(&engine, "totp", page(json!({ "item_id": "b" })));
    assert_eq!(error(&other), Some("no_match"));

    let made = ask(
        &engine,
        "generate",
        json!({ "length": 20, "symbols": false }),
    );
    assert_eq!(result(&made), json!({ "value": "made-up" }));
    let sent = engine.0.borrow().last().cloned();
    assert_eq!(
        sent,
        Some((
            "vault.generate".to_string(),
            json!({ "length": 20, "symbols": false })
        ))
    );
}

#[test]
fn bad_pages_and_mixed_requests_never_reach_the_engine() {
    let engine = Engine::default();
    let mut framed = page(json!({ "kind": "card", "item_id": "c" }));
    if let Some(map) = framed.as_object_mut() {
        map.insert("frame_id".to_string(), json!(3));
    }
    assert_eq!(
        error(&ask(&engine, "profile_fill", framed)),
        Some("frame_refused")
    );
    let mixed = page(json!({ "kind": "identity", "item_id": "c", "cvc": true }));
    assert_eq!(
        error(&ask(&engine, "profile_fill", mixed)),
        Some("bad_request")
    );
    let unknown = page(json!({ "kind": "login" }));
    assert_eq!(
        error(&ask(&engine, "profiles", unknown)),
        Some("bad_request")
    );
    let extra = json!({ "length": 20, "exclude": "abc" });
    assert_eq!(error(&ask(&engine, "generate", extra)), Some("bad_request"));
    assert!(engine.0.borrow().is_empty());
}

#[test]
fn nothing_unsigned_and_nothing_the_engine_will_not_vouch_for_reaches_the_vault() {
    let engine = Engine::default();
    let fill = page(json!({ "item_id": "a" }));
    for method in [
        "status", "matches", "fill", "generate", "capture", "lockdown", "gesture",
    ] {
        let reply = send(&engine, method, fill.clone(), true);
        assert_eq!(error(&reply), Some("signature_required"), "{method}");
    }
    let forged = signed("fill", fill.clone(), "bad");
    assert_eq!(
        error(&send(&engine, "signed", forged, true)),
        Some("unpaired")
    );
    // A host that cannot ask passes nothing on, however the request is signed.
    let good = signed("fill", fill, "good");
    assert_eq!(
        error(&send(&engine, "signed", good, false)),
        Some("engine_unavailable")
    );
    assert!(engine.0.borrow().is_empty());
}

#[test]
fn a_click_token_and_a_pairing_answer_carry_nothing_else() {
    let engine = Engine::default();
    let token = ask(&engine, "gesture", page(json!({ "item_id": "a" })));
    assert_eq!(result(&token), json!({ "token": "t", "expires_in": 15 }));
    let pair = send(&engine, "pair", json!({ "key": "k" }), true);
    assert_eq!(
        result(&pair),
        json!({ "state": "pending", "code": "000000" })
    );
    assert!(engine.0.borrow().is_empty());
}

#[test]
fn a_popup_request_gets_the_engines_answer_and_the_host_calls_nothing_else() {
    let engine = Engine::default();
    let reply = ask(&engine, "popup.search", json!({ "text": "a" }));
    assert_eq!(result(&reply), json!({ "items": [] }));
    assert!(engine.0.borrow().is_empty());
}

#[test]
fn a_signed_request_the_host_does_not_know_reaches_nothing() {
    let engine = Engine::default();
    for method in ["vault.list", "vault.reveal", "hello", "pair", "signed", ""] {
        let reply = ask(&engine, method, json!({ "id": "a" }));
        assert!(error(&reply).is_some(), "{method}: {reply}");
    }
    let list = ask(&engine, "vault.list", json!({}));
    assert_eq!(error(&list), Some("unknown_method"));
    assert!(engine.0.borrow().is_empty());
}

#[test]
fn a_stopped_engine_is_said_to_be_stopped() {
    let caller = Caller {
        browser: Browser::Chromium,
        extension_id: "synthetic".to_string(),
    };
    let host = Host::new("com.example.vault", Stopped, caller).with_gate(Box::new(Stopped));
    let ask = |method: &str, params: Value| -> Value {
        let request = json!({ "v": 1, "id": "1", "method": "signed", "params": signed(method, params, "good") });
        serde_json::from_slice(&host.handle(request.to_string().as_bytes())).unwrap_or_default()
    };
    for (method, params) in [
        ("status", json!({})),
        ("matches", page(json!({}))),
        ("fill", page(json!({ "item_id": "a" }))),
    ] {
        assert_eq!(
            error(&ask(method, params)),
            Some("engine_unavailable"),
            "{method}"
        );
    }
}
