//! The `draft` method through the gate: validation, the label option, the reply target and
//! what reaches replies and audit rows.
use super::*;
use crate::audit;
use crate::draft::{self, valid_address};
use crate::gate::{handle, handle_json};
use crate::redact::{assert_clean, text_has_secret};

fn good() -> Value {
    json!({
        "account": ALLOWED,
        "to": [RCPT, "second@example.com"],
        "subject": SUBJECT,
        "body": BODY,
    })
}

fn with(key: &str, v: Value) -> Value {
    let mut p = good();
    p[key] = v;
    p
}

fn drafter() -> (World, FakeCreator) {
    let w = world();
    set_profile(&w, Profile::Draft);
    (w, FakeCreator::ok())
}

fn run(w: &World, c: &dyn DraftCreator, params: Value) -> Result<Value, AgentError> {
    handle(&w.acc, c, &req(&w.key, "draft", params))
}

fn rows(w: &World) -> Vec<audit::Row> {
    w.acc.raw(|c| audit::recent(c, 100).unwrap())
}

/// Gmail refusing every draft, counting the attempts.
struct Failing(DraftFailure, AtomicUsize);

impl DraftCreator for Failing {
    fn create(&self, _req: &DraftRequest, _label: bool) -> Result<DraftCreated, DraftFailure> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Err(self.0)
    }
}

#[test]
fn invalid_input_is_a_bad_request_and_never_reaches_the_creator() {
    let (w, c) = drafter();
    let many: Vec<String> = (0..51).map(|i| format!("u{i}@example.com")).collect();
    let cases = [
        with("body", json!("x".repeat(draft::BODY_MAX + 1))),
        with("subject", json!("s".repeat(draft::SUBJECT_MAX + 1))),
        with("subject", json!("hi\r\nBcc: evil@example.com")),
        with("subject", json!("hi\nthere")),
        with("to", json!(["a@example.com\r\nBcc: evil@example.com"])),
        with("to", json!(["not an address"])),
        with("to", json!(["Name <a@example.com>"])),
        with("to", json!([])),
        with("to", json!("a@example.com")),
        with("to", json!(many)),
        with("cc", json!(["bad"])),
        with("bcc", json!([5])),
        with("body", json!("a\u{0}b")),
        with("body", json!(7)),
        with("reply_to_thread", json!("no-such-thread")),
        with("reply_to_thread", json!("t1\r\nX: y")),
        with("attachments", json!([{"path": "C:/x"}])),
        with("surprise", json!(1)),
        json!({"account": ALLOWED, "to": ["a@example.com"], "body": "x"}),
    ];
    let n = cases.len();
    for p in cases {
        let r = run(&w, &c, p.clone());
        assert_eq!(code(&r), "bad_request", "{p}");
    }
    assert!(c.calls().is_empty());
    let all = rows(&w);
    assert_eq!(all.len(), n, "one audit row per refused request");
    for r in all {
        assert_eq!(r.outcome, "bad_request");
        assert_eq!(r.detail, None);
    }
}

#[test]
fn creator_failure_is_audited_and_returns_a_clean_error() {
    for why in [
        DraftFailure::Timeout,
        DraftFailure::Gmail,
        DraftFailure::NoCredentials,
    ] {
        let w = world();
        set_profile(&w, Profile::Draft);
        let c = Failing(why, AtomicUsize::new(0));
        let r = run(&w, &c, good());
        assert_eq!(code(&r), "draft_failed");
        assert_eq!(c.1.load(Ordering::SeqCst), 1, "no retry");
        let all = rows(&w);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].outcome, "draft_failed");
        let d = all[0].detail.clone().unwrap();
        assert!(d.starts_with("to=2 cc=0 bcc=0 body_chars="), "{d}");
        assert!(d.ends_with(&format!("reason={}", why.as_str())), "{d}");
    }
}

#[test]
fn label_option_is_off_by_default_and_passed_through_when_on() {
    let (w, c) = drafter();
    assert_eq!(run(&w, &c, good()).unwrap()["labelled"], false);
    w.acc.raw(|x| draft::set_label_option(x, true).unwrap());
    assert_eq!(run(&w, &c, good()).unwrap()["labelled"], true);
    w.acc.raw(|x| draft::set_label_option(x, false).unwrap());
    assert_eq!(run(&w, &c, good()).unwrap()["labelled"], false);
    let flags: Vec<bool> = c.calls().iter().map(|x| x.1).collect();
    assert_eq!(flags, vec![false, true, false]);
}

#[test]
fn reply_thread_resolves_a_header_safe_message_id() {
    let (w, c) = drafter();
    let p = with("reply_to_thread", json!("t1"));
    run(&w, &c, p.clone()).unwrap();
    assert_eq!(c.calls()[0].0.in_reply_to, None);
    assert_eq!(c.calls()[0].0.reply_thread.as_deref(), Some("t1"));
    let set = |id: &str| {
        w.acc.raw(|conn| {
            conn.execute("UPDATE messages SET rfc822_message_id = ?1", [id])
                .unwrap()
        })
    };
    set("<abc@mail.example.com>");
    run(&w, &c, p.clone()).unwrap();
    assert_eq!(
        c.calls()[1].0.in_reply_to.as_deref(),
        Some("<abc@mail.example.com>")
    );
    set("<abc@mail.example.com>\r\nBcc: evil@example.com");
    run(&w, &c, p).unwrap();
    assert_eq!(c.calls()[2].0.in_reply_to, None, "unsafe id is dropped");
    // A thread of another account is not reachable.
    let other = with("reply_to_thread", json!("t9"));
    assert_eq!(code(&run(&w, &c, other)), "bad_request");
}

#[test]
fn no_marker_reaches_any_reply_or_audit_row() {
    let (w, c) = drafter();
    let injected = with("subject", json!(format!("{SUBJECT}\r\nBcc: x@example.com")));
    let mut replies: Vec<Value> = Vec::new();
    for p in [good(), injected, with("attachments", json!([BODY]))] {
        replies.push(handle_json(&w.acc, &c, &req(&w.key, "draft", p)));
    }
    let failing = Failing(DraftFailure::Gmail, AtomicUsize::new(0));
    replies.push(handle_json(&w.acc, &failing, &req(&w.key, "draft", good())));
    let hash = registry::hash_key(&w.key);
    let extra = [
        w.key.as_str(),
        hash.as_str(),
        "MARKER",
        "marker",
        "@example.com",
    ];
    for r in &replies {
        assert_clean(r, &extra);
    }
    for r in rows(&w) {
        // The row's account column names the allowed account on purpose.
        assert!(r.scope.as_deref().is_none_or(|s| s == ALLOWED));
        let cols = [r.detail, Some(r.method), Some(r.outcome), r.agent_name];
        for s in cols.into_iter().flatten() {
            assert!(!text_has_secret(&s, &extra), "audit column leaked content");
        }
    }
}

#[test]
fn address_syntax() {
    for ok in [
        "a@example.com",
        "a.b+tag@sub.example.com",
        "o'neil@example.org",
    ] {
        assert!(valid_address(ok), "{ok}");
    }
    for bad in [
        "",
        "a",
        "a@",
        "@example.com",
        "a@example",
        "a@@example.com",
        "a b@example.com",
        "a@exa mple.com",
        ".a@example.com",
        "a..b@example.com",
        "a@-example.com",
        "a@example..com",
        "a@example.com\n",
        "a@exämple.com",
        "<a@example.com>",
        "a@example.com,b@example.com",
        "a;b@example.com",
    ] {
        assert!(!valid_address(bad), "{bad:?}");
    }
    assert!(!valid_address(&format!("{}@example.com", "a".repeat(65))));
}

#[test]
fn debug_of_a_request_prints_counts_only() {
    let dr = draft::validate(ALLOWED, &good()).unwrap();
    let shown = format!("{dr:?}");
    assert!(!shown.to_lowercase().contains("marker"), "{shown}");
    assert!(shown.contains("to=2"));
}

#[test]
fn subjects_with_bidi_or_invisible_characters_are_rejected() {
    for bad in [
        "a\u{202E}b",
        "a\u{200B}b",
        "a\u{FEFF}b",
        "a\u{2066}b",
        "a\u{00AD}b",
    ] {
        let p = json!({"to": ["a@example.com"], "subject": bad, "body": "b"});
        assert!(draft::validate(ALLOWED, &p).is_err(), "{bad:?}");
    }
    // Bodies are not rejected; the approval card marks these instead.
    let p = json!({"to": ["a@example.com"], "subject": "s", "body": "a\u{202E}b"});
    assert!(draft::validate(ALLOWED, &p).is_ok());
}
