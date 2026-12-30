use std::sync::Arc;
use std::time::Instant;

use p256::ecdsa::signature::Signer;
use p256::ecdsa::SigningKey;

use super::*;

/// The record lives in memory; a clone sees what the other wrote, as a restarted engine would.
#[derive(Clone, Default)]
struct Memory(Arc<Mutex<Option<Vec<u8>>>>);

impl PairingStore for Memory {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        Ok(lock(&self.0).clone())
    }

    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        *lock(&self.0) = Some(bytes.to_vec());
        Ok(())
    }
}

struct Extension {
    key: SigningKey,
    public: String,
    counter: u64,
}

impl Extension {
    fn new(byte: u8) -> Extension {
        let Ok(key) = SigningKey::from_slice(&[byte; 32]) else {
            unreachable!("a small repeated byte is a valid scalar")
        };
        let public = Base64::encode_string(key.verifying_key().to_sec1_point(false).as_bytes());
        Extension {
            key,
            public,
            counter: 0,
        }
    }

    fn signed(&self, body: &str) -> Value {
        let signature: Signature = self.key.sign(body.as_bytes());
        json!({ "key": self.public, "body": body,
            "signature": Base64::encode_string(&signature.to_bytes()) })
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.counter += 1;
        self.signed(
            &json!({ "method": method, "params": params, "counter": self.counter }).to_string(),
        )
    }
}

/// Approves the pending key without a vault; the unlock rule has its own test.
fn approve(pairing: &BrowserPairing, key: &str) {
    let mut paired = pairing.paired().unwrap_or_default();
    paired.push(Paired {
        key: key.to_string(),
        counter: 0,
        paired_at: 0,
    });
    assert!(pairing.keep(&paired).is_ok());
}

fn code(result: JobResult<Value>) -> String {
    result.err().map(|e| e.code.to_string()).unwrap_or_default()
}

fn paired() -> (Arc<BrowserPairing>, Extension, Memory) {
    let store = Memory::default();
    let pairing = BrowserPairing::new(Box::new(store.clone()));
    let extension = Extension::new(7);
    approve(&pairing, &extension.public);
    (pairing, extension, store)
}

const PAGE: &str = "https://shop.example";

fn gesture(pairing: &BrowserPairing, extension: &mut Extension, now: Instant) -> String {
    let made = pairing.authorize(
        &extension.request(
            "gesture",
            json!({ "origin": PAGE, "item_id": "a", "document_id": "d1", "frame_id": 0 }),
        ),
        now,
    );
    made.ok()
        .and_then(|v| v.get("token").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

fn fill(extension: &mut Extension, token: &str, item: &str) -> Value {
    extension.request(
        "fill",
        json!({ "origin": PAGE, "item_id": item, "token": token, "document_id": "d1", "frame_id": 0 }),
    )
}

#[test]
fn a_key_the_owner_never_approved_is_refused_and_asking_approves_nothing() {
    let pairing = BrowserPairing::new(Box::new(Memory::default()));
    let mut stranger = Extension::new(9);
    let now = Instant::now();
    let asked = pairing.pair(&json!({ "key": stranger.public }), now);
    assert_eq!(
        asked.ok().and_then(|v| v.get("state").cloned()),
        Some(json!("pending"))
    );
    let request = stranger.request("status", json!({}));
    assert_eq!(code(pairing.authorize(&request, now)), "unpaired");
}

#[test]
fn a_request_passes_once_and_an_altered_or_borrowed_one_never() {
    let (pairing, mut extension, store) = paired();
    let now = Instant::now();
    let request = extension.request("status", json!({}));
    assert!(pairing.authorize(&request, now).is_ok());
    assert_eq!(code(pairing.authorize(&request, now)), "replayed");
    // A restarted engine still remembers the counter.
    let restarted = BrowserPairing::new(Box::new(store));
    assert_eq!(code(restarted.authorize(&request, now)), "replayed");

    let mut altered = extension.request("status", json!({}));
    altered["body"] = json!(r#"{"method":"matches","params":{},"counter":50}"#);
    assert_eq!(code(pairing.authorize(&altered, now)), "bad_signature");

    let mut other = Extension::new(11);
    let mut borrowed = other.request("status", json!({}));
    borrowed["key"] = json!(extension.public);
    assert_eq!(code(pairing.authorize(&borrowed, now)), "bad_signature");
}

#[test]
fn a_fill_spends_one_fresh_click_for_that_page_and_item() {
    let (pairing, mut extension, _) = paired();
    let now = Instant::now();

    let none = extension.request(
        "fill",
        json!({ "origin": PAGE, "item_id": "a", "document_id": "d1", "frame_id": 0 }),
    );
    assert_eq!(code(pairing.authorize(&none, now)), "no_gesture");

    let token = gesture(&pairing, &mut extension, now);
    let request = fill(&mut extension, &token, "a");
    assert!(pairing.authorize(&request, now).is_ok());
    let again = fill(&mut extension, &token, "a");
    assert_eq!(code(pairing.authorize(&again, now)), "no_gesture");

    let token = gesture(&pairing, &mut extension, now);
    let other = fill(&mut extension, &token, "b");
    assert_eq!(code(pairing.authorize(&other, now)), "no_gesture");

    let token = gesture(&pairing, &mut extension, now);
    let late = fill(&mut extension, &token, "a");
    assert_eq!(
        code(pairing.authorize(&late, now + TOKEN_LIFE)),
        "no_gesture"
    );
}

#[test]
fn unpairing_ends_a_key_and_approving_needs_a_vault() {
    let (pairing, mut extension, _) = paired();
    let now = Instant::now();
    assert!(pairing
        .call("vault.browser.unpair", &json!({ "key": extension.public }))
        .is_ok());
    let request = extension.request("status", json!({}));
    assert_eq!(code(pairing.authorize(&request, now)), "unpaired");

    assert!(pairing
        .pair(&json!({ "key": extension.public }), now)
        .is_ok());
    let approve = json!({ "key": extension.public, "approve": true });
    assert_eq!(code(pairing.decide(&approve, now)), "locked");
    let deny = json!({ "key": extension.public, "approve": false });
    assert!(pairing.decide(&deny, now).is_ok());
    assert_eq!(code(pairing.decide(&deny, now)), "unknown");
}

/// Made once by WebCrypto, as the extension signs: the raw public key, the body, and `r || s`.
#[test]
fn a_signature_the_browser_made_is_accepted() {
    let key =
        "BFzm7y/lHiwJqZIIlpBi764u0m9cK2sHBxidC6rzAu7fm0dfggKQFIYiJVeU5ohsaaEUopsiCEyG0zs3JG5kH6s=";
    let request = json!({
        "key": key,
        "body": r#"{"method":"status","params":{},"counter":1}"#,
        "signature": "1Y0QpEiuVh5gvcb6haXZ1HKHBMRf6GLXcGJbfkA0odd9Crr6ZnGXUqdUagdwR/vgQy+uWSFgFM1rvkyMkyXpOg==",
    });
    let pairing = BrowserPairing::new(Box::new(Memory::default()));
    approve(&pairing, key);
    assert!(pairing.authorize(&request, Instant::now()).is_ok());
}

#[test]
fn the_never_list_is_the_windows_alone_and_shut_while_no_vault_is_open() {
    let (pairing, mut extension, _) = paired();
    let now = Instant::now();
    for method in ["vault.browser.never_list", "vault.browser.never_remove"] {
        assert!(METHODS.contains(&method), "{method}");
        assert!(popup::lookup(method).is_none(), "{method}");
        assert_eq!(
            code(pairing.call(method, &json!({ "origin": PAGE }))),
            "locked",
            "{method}"
        );
        // Signed by a paired browser it is a name the pop-up does not have: it does nothing.
        let asked = extension.request(method, json!({ "origin": PAGE }));
        assert_eq!(pairing.authorize(&asked, now).ok(), Some(json!({})));
    }
}

#[test]
fn a_click_on_one_page_load_does_not_fill_the_next() {
    let (pairing, mut extension, _) = paired();
    let now = Instant::now();
    for (document, frame) in [("d2", 0), ("d1", 3)] {
        let token = gesture(&pairing, &mut extension, now);
        let elsewhere = extension.request(
            "fill",
            json!({ "origin": PAGE, "item_id": "a", "token": token, "document_id": document, "frame_id": frame }),
        );
        assert_eq!(
            code(pairing.authorize(&elsewhere, now)),
            "no_gesture",
            "{document} {frame}"
        );
    }
    let unnamed = extension.request("gesture", json!({ "origin": PAGE, "item_id": "a" }));
    assert_eq!(code(pairing.authorize(&unnamed, now)), "invalid");
}
