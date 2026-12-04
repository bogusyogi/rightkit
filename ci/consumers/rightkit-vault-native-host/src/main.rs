// Offline consumer of rightkit-vault-native-host: frame parsing, extension-id refusal, matcher-decided fill.
// State: in-memory upstream, fixed fixtures. No network, no files, no real user data.
use std::cell::RefCell;
use std::io::Cursor;

use rightkit_vault_native_host::frame::{
    read_frame, write_frame, FrameError, MAX_INBOUND_BYTES, MAX_OUTBOUND_BYTES,
};
use rightkit_vault_native_host::identity::{
    admit, parse_caller, Allowlist, Browser, Caller, IdentityError,
};
use rightkit_vault_native_host::protocol::Host;
use rightkit_vault_native_host::upstream::{Upstream, UpstreamError};
use serde_json::{json, Value};

const CHROME_ID: &str = "abcdefghijklmnopabcdefghijklmnop";
const OTHER_ID: &str = "ponmlkjihgfedcbaponmlkjihgfedcba";

struct Fake {
    calls: RefCell<Vec<String>>,
    // What vault.matches returns, regardless of the url (a hostile or buggy engine).
    items: Vec<Value>,
    fail: Option<UpstreamError>,
}

impl Upstream for Fake {
    fn call(&self, method: &str, params: Value) -> Result<Value, UpstreamError> {
        self.calls.borrow_mut().push(method.to_string());
        LOG.with(|l| l.borrow_mut().push(method.to_string()));
        if let Some(e) = self.fail {
            return Err(e);
        }
        match method {
            "vault.matches" => Ok(json!({ "items": self.items })),
            "vault.reveal" => {
                assert_eq!(params["field"], "password");
                Ok(json!({ "value": "hunter2-fixture" }))
            }
            "vault.capture" => Ok(json!({ "queued": true })),
            "vault.status" => Ok(json!({ "exists": true, "unlocked": true, "account": "x" })),
            _ => Err(UpstreamError::Refused),
        }
    }
}

fn item(id: &str, origins: &[&str]) -> Value {
    json!({ "id": id, "kind": "login", "title": "Example", "username": "ann", "origins": origins })
}

fn host(items: Vec<Value>, fail: Option<UpstreamError>) -> Host<Fake> {
    Host::new(
        Fake {
            calls: RefCell::new(Vec::new()),
            items,
            fail,
        },
        Caller {
            browser: Browser::Chromium,
            extension_id: CHROME_ID.to_string(),
        },
    )
}

fn ask(h: &Host<Fake>, method: &str, params: Value) -> Value {
    let request = json!({ "v": 1, "id": "r1", "method": method, "params": params });
    let bytes = serde_json::to_vec(&request).unwrap();
    serde_json::from_slice(&h.handle(&bytes)).unwrap()
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn take_log() -> Vec<String> {
    LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
}

fn page(origin: &str) -> Value {
    json!({ "origin": origin, "top_origin": origin, "frame_id": 0 })
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(b), Some(e)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            b.insert(k.clone(), v.clone());
        }
    }
    base
}

fn frames() -> Result<(), String> {
    let mut wire = Vec::new();
    write_frame(&mut wire, b"{\"a\":1}", MAX_OUTBOUND_BYTES).map_err(|e| e.to_string())?;
    let got =
        read_frame(&mut Cursor::new(wire.clone()), MAX_INBOUND_BYTES).map_err(|e| e.to_string())?;
    assert_eq!(got, b"{\"a\":1}");
    assert!(matches!(
        read_frame(&mut Cursor::new(Vec::new()), 64),
        Err(FrameError::Closed)
    ));
    assert!(matches!(
        read_frame(&mut Cursor::new(vec![1u8, 0]), 64),
        Err(FrameError::Truncated)
    ));
    let mut cut = wire.clone();
    cut.truncate(cut.len() - 1);
    assert!(matches!(
        read_frame(&mut Cursor::new(cut), 64),
        Err(FrameError::Truncated)
    ));
    assert!(matches!(
        read_frame(&mut Cursor::new(0u32.to_ne_bytes().to_vec()), 64),
        Err(FrameError::Empty)
    ));
    // A header claiming more than the cap, with no body at all: refused as too large, not read.
    let huge = u32::try_from(MAX_INBOUND_BYTES + 1)
        .unwrap()
        .to_ne_bytes()
        .to_vec();
    assert!(matches!(
        read_frame(&mut Cursor::new(huge), MAX_INBOUND_BYTES),
        Err(FrameError::TooLarge(_))
    ));
    let mut sink = Vec::new();
    assert!(write_frame(
        &mut sink,
        &vec![b'x'; MAX_OUTBOUND_BYTES + 1],
        MAX_OUTBOUND_BYTES
    )
    .is_err());
    assert!(sink.is_empty());
    Ok(())
}

fn identities() -> Result<(), String> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let origin = format!("chrome-extension://{CHROME_ID}/");
    let chrome = format!("{{\"name\":\"com.rightpass.vault\",\"allowed_origins\":[\"{origin}\"]}}");
    let firefox = "{\"name\":\"com.rightpass.vault\",\"allowed_extensions\":[\"rp@example.test\"]}";
    let list =
        Allowlist::from_manifests(Some(&chrome), Some(firefox)).map_err(|e| e.to_string())?;

    assert!(admit(&s(&[&origin]), &list).is_ok());
    assert!(admit(&s(&[&origin, "--parent-window=1234"]), &list).is_ok());
    assert!(admit(&s(&["C:\\x\\m.json", "rp@example.test"]), &list).is_ok());
    let other = format!("chrome-extension://{OTHER_ID}/");
    assert_eq!(
        admit(&s(&[&other]), &list).unwrap_err(),
        IdentityError::NotAllowed
    );
    // Malformed ways of naming a caller.
    for bad in [
        "chrome-extension://short/",
        "chrome-extension://ABCDEFGHIJKLMNOPABCDEFGHIJKLMNOP/",
        "chrome-extension://abcdefghijklmnopabcdefghijklmnoq/",
        &format!("chrome-extension://{CHROME_ID}"),
        &format!("chrome-extension://{CHROME_ID}/extra"),
    ] {
        assert_eq!(
            parse_caller(&s(&[bad])).unwrap_err(),
            IdentityError::Malformed
        );
    }
    assert_eq!(
        parse_caller(&s(&[&origin, "--evil"])).unwrap_err(),
        IdentityError::Malformed
    );
    assert_eq!(parse_caller(&[]).unwrap_err(), IdentityError::NoCaller);
    // A Chromium id in the Firefox list does not admit a Chromium caller, and the reverse.
    let ff_only =
        format!("{{\"name\":\"com.rightpass.vault\",\"allowed_extensions\":[\"{CHROME_ID}\"]}}");
    let l2 = Allowlist::from_manifests(None, Some(&ff_only)).map_err(|e| e.to_string())?;
    assert!(!l2.admits(&parse_caller(&s(&[&origin])).unwrap()));
    // Bad manifests fail closed.
    let wildcard =
        "{\"name\":\"com.rightpass.vault\",\"allowed_origins\":[\"chrome-extension://*/\"]}";
    assert_eq!(
        Allowlist::from_manifests(Some(wildcard), None).unwrap_err(),
        IdentityError::BadManifest
    );
    let empty = "{\"name\":\"com.rightpass.vault\",\"allowed_origins\":[]}";
    assert_eq!(
        Allowlist::from_manifests(Some(empty), None).unwrap_err(),
        IdentityError::EmptyAllowlist
    );
    let wrong_host = format!("{{\"name\":\"other\",\"allowed_origins\":[\"{origin}\"]}}");
    assert_eq!(
        Allowlist::from_manifests(Some(&wrong_host), None).unwrap_err(),
        IdentityError::BadManifest
    );
    assert_eq!(
        Allowlist::from_manifests(None, None).unwrap_err(),
        IdentityError::NoManifest
    );
    Ok(())
}

fn protocol() -> Result<(), String> {
    let good = item("i1", &["https://example.com"]);
    let evil = item("i2", &["https://evil.test"]);
    let h = host(vec![good.clone(), evil.clone()], None);

    // The hostile upstream returned an extra item: the host's own matcher drops it.
    let m = ask(&h, "matches", page("https://example.com"));
    assert_eq!(m["ok"], true);
    assert_eq!(m["result"]["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(m["result"]["items"][0]["id"], "i1");
    assert!(m["result"]["items"][0].get("origins").is_none());

    // Fill: the matching item fills; the non-matching and unknown ids are the same refusal.
    let f = ask(
        &h,
        "fill",
        with(page("https://example.com"), json!({ "item_id": "i1" })),
    );
    assert_eq!(f["result"]["password"], "hunter2-fixture");
    assert_eq!(f["result"]["username"], "ann");
    for id in ["i2", "nope"] {
        let r = ask(
            &h,
            "fill",
            with(page("https://example.com"), json!({ "item_id": id })),
        );
        assert_eq!(code(&r), "no_match");
    }

    // Across the fills above, reveal ran exactly once: for the one item the matcher offered.
    assert_eq!(
        take_log().iter().filter(|c| *c == "vault.reveal").count(),
        1
    );

    // Frame and origin abuse never reaches the engine.
    let h2 = host(vec![good.clone()], None);
    let sub = ask(
        &h2,
        "fill",
        json!({"origin":"https://example.com","top_origin":"https://example.com","frame_id":3,"item_id":"i1"}),
    );
    assert_eq!(code(&sub), "frame_refused");
    let cross = ask(
        &h2,
        "fill",
        json!({"origin":"https://example.com","top_origin":"https://evil.test","frame_id":0,"item_id":"i1"}),
    );
    assert_eq!(code(&cross), "frame_refused");
    assert!(take_log().is_empty(), "a frame refusal reached the engine");
    for bad in [
        "http://example.com",
        "https://example.com@evil.test",
        "https://example.com.evil.test/x",
        "https://93.184.216.34",
        "https://example.com/login",
    ] {
        let r = ask(&h2, "fill", with(page(bad), json!({ "item_id": "i1" })));
        assert!(
            code(&r) == "origin_refused" || code(&r) == "no_match",
            "{bad}: {}",
            code(&r)
        );
        assert_eq!(r["ok"], false, "{bad}");
    }
    // A look-alike page the owner never saved: no match, so no reveal.
    let look = ask(
        &h2,
        "fill",
        with(page("https://examp1e.com"), json!({ "item_id": "i1" })),
    );
    assert_eq!(code(&look), "no_match");

    // Methods and fields outside the surface.
    for method in [
        "reveal",
        "list",
        "vault.reveal",
        "save",
        "delete",
        "unlock",
        "lock",
    ] {
        assert_eq!(code(&ask(&h2, method, json!({}))), "unknown_method");
    }
    let extra = ask(
        &h2,
        "matches",
        with(page("https://example.com"), json!({ "extra": 1 })),
    );
    assert_eq!(code(&extra), "bad_request");
    let bad_v =
        serde_json::from_slice::<Value>(&h2.handle(br#"{"v":2,"id":"a","method":"hello"}"#))
            .unwrap();
    assert_eq!(code(&bad_v), "unsupported_version");
    let junk = serde_json::from_slice::<Value>(&h2.handle(b"not json")).unwrap();
    assert_eq!(code(&junk), "bad_request");
    assert!(junk["id"].is_null());

    // Engine error text is never echoed; locked stays a fixed code.
    let locked = host(vec![], Some(UpstreamError::Locked));
    let r = ask(&locked, "matches", page("https://example.com"));
    assert_eq!(code(&r), "locked");
    assert!(!r.to_string().contains("secret"));

    // Capture: new login queues; update of a non-matching item and oversize passwords are refused.
    let cap = ask(
        &h2,
        "capture",
        with(
            page("https://example.com"),
            json!({"username":"ann","password":"p4ss-fixture"}),
        ),
    );
    assert_eq!(cap["result"]["queued"], true);
    let upd = ask(
        &h2,
        "capture",
        with(
            page("https://example.com"),
            json!({"username":"ann","password":"p","item_id":"i2"}),
        ),
    );
    assert_eq!(code(&upd), "no_match");
    let long = "x".repeat(2000);
    let big = ask(
        &h2,
        "capture",
        with(
            page("https://example.com"),
            json!({"username":"ann","password":long}),
        ),
    );
    assert_eq!(code(&big), "bad_request");
    assert!(
        !take_log().iter().any(|c| c == "vault.reveal"),
        "abuse reached reveal"
    );
    Ok(())
}

fn main() -> Result<(), String> {
    frames()?;
    identities()?;
    protocol()?;
    println!("OK rightkit-vault-native-host (path consumer)");
    Ok(())
}
