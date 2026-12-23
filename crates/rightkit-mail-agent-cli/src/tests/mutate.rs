//! Engine behaviour for `label`, `archive`, `move` and `attachment`: input
//! checks before any request, pass-through of the JSON object, the single
//! permitted account, stdin, and how the app's refusals map to codes.

use super::*;
use crate::execute::MUTATE_JSON_MAX;

fn cmd(name: &str, json: &str) -> Command {
    let json = Some(json.to_string());
    match name {
        "label" => Command::Label { json },
        "archive" => Command::Archive { json },
        "move" => Command::Move { json },
        _ => Command::Attachment { json },
    }
}

fn empty(name: &str) -> Command {
    match name {
        "label" => Command::Label { json: None },
        "archive" => Command::Archive { json: None },
        "move" => Command::Move { json: None },
        _ => Command::Attachment { json: None },
    }
}

const NAMES: [&str; 4] = ["label", "archive", "move", "attachment"];

fn good(name: &str) -> Value {
    match name {
        "attachment" => json!({"account": "agent@example.com", "message_id": "m1", "index": 0}),
        "label" => {
            json!({"account": "agent@example.com", "thread_ids": ["t1", "t2"], "add": ["Label_1"]})
        }
        "move" => {
            json!({"account": "agent@example.com", "thread_ids": ["t1"], "target": "Label_1"})
        }
        _ => json!({"account": "agent@example.com", "thread_ids": ["t1"]}),
    }
}

#[test]
fn each_command_sends_its_object_unchanged_and_returns_the_result() {
    for name in NAMES {
        let result = json!({"threads": 2, "note": "done"});
        let link = Fake::with(vec![Ok(result.clone())]);
        let input = good(name);
        let out = execute(
            &cmd(name, &input.to_string()),
            false,
            &paired(),
            &link,
            PRODUCT,
        )
        .unwrap();
        assert_eq!(out, result, "{name}");
        let seen = link.seen.borrow();
        assert_eq!((seen[0].0.as_str(), seen[0].1.as_str()), (name, KEY));
        assert_eq!(seen[0].2, input);
        assert_clean(&out);
    }
}

#[test]
fn a_missing_account_uses_the_only_permitted_account() {
    for name in NAMES {
        let mut input = good(name);
        input.as_object_mut().unwrap().remove("account");
        let link = Fake::with(vec![
            Ok(json!({"accounts": [{"id": "agent@example.com"}]})),
            Ok(json!({"ok": true})),
        ]);
        execute(
            &cmd(name, &input.to_string()),
            false,
            &paired(),
            &link,
            PRODUCT,
        )
        .unwrap();
        let seen = link.seen.borrow();
        assert_eq!(seen[1].0, name);
        assert_eq!(seen[1].2["account"], "agent@example.com");
    }
}

#[test]
fn bad_input_is_bad_usage_before_any_request() {
    let many: Vec<String> = (0..51).map(|i| format!("t{i}")).collect();
    let mut cases: Vec<(&str, String)> = Vec::new();
    for name in ["label", "archive", "move"] {
        for text in [
            "not json".to_string(),
            "[]".to_string(),
            "{}".to_string(),
            r#"{"thread_ids":[]}"#.to_string(),
            r#"{"thread_ids":"t1"}"#.to_string(),
            json!({ "thread_ids": many }).to_string(),
        ] {
            cases.push((name, text));
        }
    }
    for text in [
        "not json",
        "[]",
        "{}",
        r#"{"message_id":5}"#,
        r#"{"message_id":""}"#,
    ] {
        cases.push(("attachment", text.to_string()));
    }
    for (name, text) in cases {
        let link = Fake::with(vec![]);
        let e = execute(&cmd(name, &text), false, &paired(), &link, PRODUCT).unwrap_err();
        assert_eq!((e.code, e.exit_code()), ("bad_usage", 2), "{name} {text}");
        assert!(link.seen.borrow().is_empty());
    }
}

#[test]
fn an_unpaired_engine_sends_nothing() {
    for name in NAMES {
        let link = Fake::with(vec![]);
        let input = good(name).to_string();
        let e = execute(&cmd(name, &input), false, &Keys(Ok(None)), &link, PRODUCT).unwrap_err();
        assert_eq!(e.code, "not_paired");
        assert!(link.seen.borrow().is_empty());
    }
}

#[test]
fn dry_run_contacts_nothing_and_shows_no_key() {
    for name in NAMES {
        let link = Fake::with(vec![]);
        let input = good(name);
        let out = execute(
            &cmd(name, &input.to_string()),
            true,
            &paired(),
            &link,
            PRODUCT,
        )
        .unwrap();
        assert_eq!(out["dry_run"], true);
        assert_eq!(out["would_call"]["method"], name);
        assert_eq!(out["would_call"]["params"], input);
        assert!(link.seen.borrow().is_empty());
        assert_clean(&out);
    }
}

#[test]
fn stdin_is_read_only_when_json_is_absent_and_is_bounded() {
    for name in NAMES {
        let text = good(name).to_string();
        let mut input = text.as_bytes();
        assert_eq!(
            fill_stdin(empty(name), &mut input).unwrap(),
            cmd(name, &text)
        );
        let mut unread: &[u8] = b"must not be read";
        let kept = fill_stdin(cmd(name, "{}"), &mut unread).unwrap();
        assert_eq!(kept, cmd(name, "{}"));
        assert_eq!(unread, b"must not be read");
        let mut blank: &[u8] = b"  ";
        let e = fill_stdin(empty(name), &mut blank).unwrap_err();
        assert_eq!(e.code, "bad_usage");
    }
}

#[test]
fn oversized_json_is_bad_usage() {
    let pad = "x".repeat(MUTATE_JSON_MAX);
    let text = json!({"thread_ids": ["t1"], "pad": pad}).to_string();
    let link = Fake::with(vec![]);
    let e = execute(&cmd("archive", &text), false, &paired(), &link, PRODUCT).unwrap_err();
    assert_eq!(e.code, "bad_usage");
    assert!(link.seen.borrow().is_empty());
}

#[test]
fn new_refusals_keep_their_code_and_a_known_reason() {
    let cases = [
        (
            "label",
            "mutation_failed",
            Some("gmail_error"),
            Some("gmail_error"),
        ),
        (
            "archive",
            "mutation_failed",
            Some("timeout"),
            Some("timeout"),
        ),
        (
            "move",
            "mutation_failed",
            Some("no_credentials"),
            Some("no_credentials"),
        ),
        (
            "attachment",
            "attachment_failed",
            Some("write_failed"),
            Some("write_failed"),
        ),
        (
            "attachment",
            "attachment_failed",
            Some("blocked"),
            Some("blocked"),
        ),
        (
            "attachment",
            "attachment_failed",
            Some("scan_incomplete"),
            Some("scan_incomplete"),
        ),
        ("label", "mutation_failed", Some("busy"), Some("busy")),
        ("attachment", "attachment_failed", Some("Bearer abc"), None),
        ("label", "rate_limited", None, None),
        ("label", "bad_request", None, None),
    ];
    for (name, code, sent, kept) in cases {
        let mut err = json!({"code": code, "message": "A fixed sentence."});
        if let Some(r) = sent {
            err["reason"] = json!(r);
        }
        let link = Fake::with(vec![Ok(json!({ "error": err }))]);
        let input = good(name).to_string();
        let e = execute(&cmd(name, &input), false, &paired(), &link, PRODUCT).unwrap_err();
        assert_eq!((e.code, e.reason), (code, kept), "{name} {code}");
        assert_eq!(e.exit_code(), 1);
        assert_clean(&e.to_json());
    }
}

#[test]
fn a_cap_message_from_the_app_reaches_the_caller_but_other_text_does_not() {
    let msg = "Hourly limit reached: an agent may change 200 threads per hour. Try again later.";
    let reply = json!({"error": {"code": "rate_limited", "message": msg}});
    let link = Fake::with(vec![Ok(reply)]);
    let input = good("label").to_string();
    let e = execute(&cmd("label", &input), false, &paired(), &link, PRODUCT).unwrap_err();
    assert_eq!(e.message, msg);
    // Other codes always get the engine's own fixed text.
    let reply = json!({"error": {"code": "mutation_failed", "message": "Bearer x"}});
    let link = Fake::with(vec![Ok(reply)]);
    let input = good("archive").to_string();
    let e = execute(&cmd("archive", &input), false, &paired(), &link, PRODUCT).unwrap_err();
    assert!(!e.message.contains("Bearer"));
    assert!(e.message.contains("partly applied"), "{}", e.message);
}
