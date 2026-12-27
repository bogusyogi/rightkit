// Offline consumer of rightkit-vault-native-host: frame parsing, extension-id refusal, matcher-decided fill.
// State: in-memory upstream, fixed fixtures. No network, no files, no real user data.
use std::cell::RefCell;
use std::io::Cursor;

use rightkit_vault_native_host::frame::{
    read_frame, write_frame, FrameError, MAX_INBOUND_BYTES, MAX_OUTBOUND_BYTES,
};
use rightkit_vault_native_host::identity::{
    admit, lockdown_from_manifests, parse_caller, Allowlist, Browser, Caller, IdentityError,
};
use rightkit_vault_native_host::protocol::Host;
use rightkit_vault_native_host::upstream::{
    BrokerLockdown, LockdownProbe, LockdownTarget, Upstream, UpstreamError,
};
use serde_json::{json, Value};

const HOST_NAME: &str = "com.example.vault";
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
                assert_eq!(
                    params["url"], "https://example.com",
                    "reveal names the page"
                );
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
        HOST_NAME,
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
    let chrome = format!("{{\"name\":\"{HOST_NAME}\",\"allowed_origins\":[\"{origin}\"]}}");
    let firefox =
        format!("{{\"name\":\"{HOST_NAME}\",\"allowed_extensions\":[\"ext@example.test\"]}}");
    let list = Allowlist::from_manifests(HOST_NAME, Some(&chrome), Some(&firefox))
        .map_err(|e| e.to_string())?;

    assert!(admit(&s(&[&origin]), &list).is_ok());
    assert!(admit(&s(&[&origin, "--parent-window=1234"]), &list).is_ok());
    assert!(admit(&s(&["C:\\x\\m.json", "ext@example.test"]), &list).is_ok());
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
    let ff_only = format!("{{\"name\":\"{HOST_NAME}\",\"allowed_extensions\":[\"{CHROME_ID}\"]}}");
    let l2 =
        Allowlist::from_manifests(HOST_NAME, None, Some(&ff_only)).map_err(|e| e.to_string())?;
    assert!(!l2.admits(&parse_caller(&s(&[&origin])).unwrap()));
    // Bad manifests fail closed.
    let wildcard =
        format!("{{\"name\":\"{HOST_NAME}\",\"allowed_origins\":[\"chrome-extension://*/\"]}}");
    assert_eq!(
        Allowlist::from_manifests(HOST_NAME, Some(&wildcard), None).unwrap_err(),
        IdentityError::BadManifest
    );
    let empty = format!("{{\"name\":\"{HOST_NAME}\",\"allowed_origins\":[]}}");
    assert_eq!(
        Allowlist::from_manifests(HOST_NAME, Some(&empty), None).unwrap_err(),
        IdentityError::EmptyAllowlist
    );
    let wrong_host = format!("{{\"name\":\"other\",\"allowed_origins\":[\"{origin}\"]}}");
    assert_eq!(
        Allowlist::from_manifests(HOST_NAME, Some(&wrong_host), None).unwrap_err(),
        IdentityError::BadManifest
    );
    assert_eq!(
        Allowlist::from_manifests(HOST_NAME, None, None).unwrap_err(),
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

// A stand-in for the engine's lockdown service: one fixed answer.
struct Probe(Result<Value, UpstreamError>);

impl LockdownProbe for Probe {
    fn ask(&self) -> Result<Value, UpstreamError> {
        self.0.clone()
    }
}

fn locked_reply(v: &Value) -> bool {
    v["ok"] == true && v["result"] == json!({ "locked": true, "agent_sessions": 0, "epoch": 0 })
}

fn lockdown() -> Result<(), String> {
    let with_probe = |answer: Result<Value, UpstreamError>| {
        host(vec![], None).with_lockdown(Box::new(Probe(answer)))
    };
    take_log();

    // The engine's whole, consistent answer is returned as it is, and only that.
    let open = ask(
        &with_probe(Ok(
            json!({ "locked": false, "agent_sessions": 0, "epoch": 4 }),
        )),
        "lockdown",
        json!({}),
    );
    assert_eq!(open["ok"], true);
    assert_eq!(
        open["result"],
        json!({ "locked": false, "agent_sessions": 0, "epoch": 4 })
    );
    let shut = ask(
        &with_probe(Ok(
            json!({ "locked": true, "agent_sessions": 2, "epoch": 9 }),
        )),
        "lockdown",
        Value::Null,
    );
    assert_eq!(
        shut["result"],
        json!({ "locked": true, "agent_sessions": 2, "epoch": 9 })
    );

    // No target configured: the host cannot ask, so it answers locked.
    assert!(locked_reply(&ask(
        &host(vec![], None),
        "lockdown",
        json!({})
    )));

    // Every upstream failure is locked, never an error code and never `locked: false`.
    for error in [
        UpstreamError::Locked,
        UpstreamError::NoVault,
        UpstreamError::Unavailable,
        UpstreamError::Refused,
        UpstreamError::Identity,
        UpstreamError::Invalid,
        UpstreamError::Internal,
    ] {
        assert!(
            locked_reply(&ask(&with_probe(Err(error)), "lockdown", json!({}))),
            "{error:?}"
        );
    }

    // An answer that is not exactly the three consistent fields is locked.
    for bad in [
        json!({ "locked": false, "agent_sessions": 0, "epoch": 4, "extra": 1 }),
        json!({ "locked": false, "agent_sessions": 0 }),
        json!({ "locked": false, "epoch": 4 }),
        json!({ "agent_sessions": 0, "epoch": 4 }),
        json!({ "locked": "false", "agent_sessions": 0, "epoch": 4 }),
        json!({ "locked": false, "agent_sessions": "0", "epoch": 4 }),
        json!({ "locked": false, "agent_sessions": 0, "epoch": -1 }),
        json!({ "locked": false, "agent_sessions": 0.5, "epoch": 4 }),
        json!({ "locked": false, "agent_sessions": 1, "epoch": 4 }),
        json!({ "locked": true, "agent_sessions": 0, "epoch": 4 }),
        json!({ "locked": true, "agent_sessions": 4294967296u64, "epoch": 4 }),
        json!({ "locked": false, "agent_sessions": 0, "epoch": 9007199254740992u64 }),
        json!([false, 0, 4]),
        json!("open"),
        Value::Null,
    ] {
        assert!(
            locked_reply(&ask(&with_probe(Ok(bad.clone())), "lockdown", json!({}))),
            "{bad}"
        );
    }

    // `lockdown` takes no params and never reaches the vault upstream.
    let h = with_probe(Ok(
        json!({ "locked": false, "agent_sessions": 0, "epoch": 4 }),
    ));
    assert_eq!(code(&ask(&h, "lockdown", json!({ "x": 1 }))), "bad_request");
    assert!(take_log().is_empty(), "lockdown reached the vault upstream");

    // A real broker connection to a service and an engine that are not there fails closed.
    let target = LockdownTarget::new(
        "rk-consumer-no-such-service",
        "rk-consumer-app",
        "x.lockdown",
    )
    .ok_or("a well-formed target")?;
    let absent = BrokerLockdown::new(target, "rk-consumer-no-such-engine");
    assert!(absent.ask().is_err(), "an absent engine answered");
    let h = host(vec![], None).with_lockdown(Box::new(absent));
    assert!(locked_reply(&ask(&h, "lockdown", json!({}))));
    assert!(take_log().is_empty());

    // The target: from the manifests only, no default, well formed, never a vault method, one answer.
    let name = HOST_NAME;
    let chrome = |extra: &str| {
        format!("{{\"name\":\"{name}\",\"allowed_origins\":[\"chrome-extension://{CHROME_ID}/\"]{extra}}}")
    };
    let firefox = |extra: &str| {
        format!("{{\"name\":\"{name}\",\"allowed_extensions\":[\"ext@example.test\"]{extra}}}")
    };
    let key = |service: &str, app: &str, method: &str| {
        format!(
            ",\"rightkit_lockdown\":{{\"service\":\"{service}\",\"app\":\"{app}\",\"method\":\"{method}\"}}"
        )
    };
    let named = key("svc-a", "app-a", "x.lockdown");
    assert_eq!(
        lockdown_from_manifests(name, Some(&chrome("")), Some(&firefox(""))),
        Ok(None)
    );
    let expected = LockdownTarget::new("svc-a", "app-a", "x.lockdown");
    assert!(expected.is_some());
    assert_eq!(
        lockdown_from_manifests(name, Some(&chrome(&named)), None),
        Ok(expected.clone())
    );
    assert_eq!(
        lockdown_from_manifests(name, None, Some(&firefox(&named))),
        Ok(expected.clone())
    );
    assert_eq!(
        lockdown_from_manifests(name, Some(&chrome(&named)), Some(&firefox(&named))),
        Ok(expected.clone())
    );
    assert_eq!(
        lockdown_from_manifests(name, Some(&chrome(&named)), Some(&firefox(""))),
        Ok(expected)
    );
    assert_eq!(
        lockdown_from_manifests(
            name,
            Some(&chrome(&named)),
            Some(&firefox(&key("svc-b", "app-a", "x.lockdown")))
        ),
        Err(IdentityError::BadManifest)
    );
    for bad in [
        key("", "app-a", "x.lockdown"),
        key("svc-a", "", "x.lockdown"),
        key("svc-a", "app-a", ""),
        key("svc a", "app-a", "x.lockdown"),
        key("svc-a", "app/a", "x.lockdown"),
        key("svc-a", "app-a", "x.lock down"),
        key(&"s".repeat(65), "app-a", "x.lockdown"),
        // A vault method is never the lockdown question.
        key("svc-a", "app-a", "vault.reveal"),
        key("svc-a", "app-a", "vault.capture"),
        String::from(",\"rightkit_lockdown\":{\"service\":\"svc-a\",\"app\":\"app-a\"}"),
        String::from(
            ",\"rightkit_lockdown\":{\"service\":\"a\",\"app\":\"b\",\"method\":\"c\",\"d\":\"e\"}",
        ),
        String::from(",\"rightkit_lockdown\":\"svc-a\""),
    ] {
        assert_eq!(
            lockdown_from_manifests(name, Some(&chrome(&bad)), None),
            Err(IdentityError::BadManifest),
            "{bad}"
        );
    }
    // A manifest naming a target changes nothing about who is admitted.
    let list =
        Allowlist::from_manifests(name, Some(&chrome(&named)), None).map_err(|e| e.to_string())?;
    assert!(list.admits(
        &parse_caller(&[format!("chrome-extension://{CHROME_ID}/")]).map_err(|e| e.to_string())?
    ));

    // A sub-frame fill is still refused: only frame 0 is served.
    let h = host(vec![item("i1", &["https://example.com"])], None);
    let sub = ask(
        &h,
        "fill",
        json!({"origin":"https://example.com","top_origin":"https://example.com","frame_id":1,"item_id":"i1"}),
    );
    assert_eq!(code(&sub), "frame_refused");
    assert!(take_log().is_empty());
    Ok(())
}

fn main() -> Result<(), String> {
    frames()?;
    identities()?;
    protocol()?;
    lockdown()?;
    println!("OK rightkit-vault-native-host (path consumer)");
    Ok(())
}
