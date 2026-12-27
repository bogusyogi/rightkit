//! What the host passes on, against an engine double that answers more than it should.

use std::cell::RefCell;

use serde_json::{json, Value};

use super::Host;
use crate::identity::{Browser, Caller};
use crate::upstream::{Upstream, UpstreamError};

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
            "vault.fill.list" => Ok(
                json!({ "items": [{ "id": "c", "title": "Card", "label": "4242", "number": "no" }] }),
            ),
            "vault.fill.reveal" => Ok(json!({ "holder": "A", "number": "4242424242424242",
                "expiry_month": "04", "expiry_year": "2031", "cvc": "123", "pin": "no" })),
            _ => Err(UpstreamError::Refused),
        }
    }
}

fn ask(engine: &Engine, method: &str, params: Value) -> Value {
    let caller = Caller {
        browser: Browser::Chromium,
        extension_id: "synthetic".to_string(),
    };
    let request = json!({ "v": 1, "id": "1", "method": method, "params": params });
    let reply =
        Host::new("com.example.vault", engine, caller).handle(request.to_string().as_bytes());
    serde_json::from_slice(&reply).unwrap_or_default()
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
