//! Engine behaviour for `forward` and `delete`: input checks before any
//! request, pass-through of the JSON object, the single permitted account,
//! stdin, the doctor capability list, and how the app's refusals map to codes.
//! Both kinds always wait for the user; the engine has no flag that skips it.

use super::*;
use crate::execute::{FORWARD_JSON_MAX, SMALL_JSON_MAX};

fn forward(json: &str) -> Command {
    Command::Forward {
        json: Some(json.into()),
    }
}

fn delete(json: &str) -> Command {
    Command::Delete {
        json: Some(json.into()),
    }
}

const FORWARD_OK: &str =
    r#"{"account":"agent@example.com","message_id":"m1","to":["other@example.com"],"note":"hi"}"#;
const DELETE_OK: &str = r#"{"account":"agent@example.com","thread_id":"t1"}"#;

#[test]
fn forward_and_delete_pass_their_object_through_and_return_the_result() {
    for (cmd, method, input) in [
        (forward(FORWARD_OK), "forward", FORWARD_OK),
        (delete(DELETE_OK), "delete", DELETE_OK),
    ] {
        let pending = json!({"status": "approval_pending", "kind": method, "approval_id": "a1"});
        let link = Fake::with(vec![Ok(pending.clone())]);
        let out = execute(&cmd, false, &paired(), &link, PRODUCT).unwrap();
        assert_eq!(out, pending);
        let seen = link.seen.borrow();
        assert_eq!((seen[0].0.as_str(), seen[0].1.as_str()), (method, KEY));
        assert_eq!(seen[0].2, serde_json::from_str::<Value>(input).unwrap());
        assert_clean(&out);
    }
}

#[test]
fn forward_and_delete_without_account_use_the_only_permitted_account() {
    for (cmd, method, input) in [
        (
            forward(r#"{"message_id":"m1","to":["other@example.com"]}"#),
            "forward",
            "message_id",
        ),
        (delete(r#"{"thread_id":"t1"}"#), "delete", "thread_id"),
    ] {
        let link = Fake::with(vec![
            Ok(json!({"accounts": [{"id": "only@example.com"}]})),
            Ok(json!({"status": "approval_pending"})),
        ]);
        execute(&cmd, false, &paired(), &link, PRODUCT).unwrap();
        let seen = link.seen.borrow();
        assert_eq!(seen[1].0, method);
        assert_eq!(seen[1].2["account"], "only@example.com");
        assert!(seen[1].2.get(input).is_some());
    }
}

#[test]
fn bad_input_is_bad_usage_before_any_request() {
    let big = format!(
        r#"{{"message_id":"m","to":["agent@example.com"],"note":"{}"}}"#,
        "x".repeat(FORWARD_JSON_MAX)
    );
    let cases = [
        forward("not json"),
        forward("[1]"),
        forward(r#"{"to":["other@example.com"]}"#),
        forward(r#"{"message_id":"m1"}"#),
        forward(r#"{"message_id":"m1","to":[]}"#),
        forward(r#"{"message_id":"m1","to":"other@example.com"}"#),
        forward(r#"{"message_id":"m1","to":[5]}"#),
        forward(&big),
        delete("not json"),
        delete(r#"{"account":"agent@example.com"}"#),
        delete(r#"{"thread_id":""}"#),
        delete(r#"{"thread_id":["t1","t2"]}"#),
        delete(r#"{"thread_ids":["t1"]}"#),
        // Nothing beyond one thread and its account is accepted: no flag asks
        // for a permanent delete or skips the user.
        delete(r#"{"thread_id":"t1","permanent":true}"#),
        delete(r#"{"thread_id":"t1","approve":true}"#),
        delete(&format!(
            r#"{{"thread_id":"{}"}}"#,
            "t".repeat(SMALL_JSON_MAX)
        )),
    ];
    for (i, cmd) in cases.iter().enumerate() {
        let link = Fake::with(vec![]);
        let e = execute(cmd, false, &paired(), &link, PRODUCT).unwrap_err();
        assert_eq!((e.code, e.exit_code()), ("bad_usage", 2), "case {i}");
        assert!(link.seen.borrow().is_empty(), "case {i}");
    }
}

#[test]
fn dry_run_contacts_nothing() {
    for (cmd, method) in [
        (forward(FORWARD_OK), "forward"),
        (delete(DELETE_OK), "delete"),
    ] {
        let link = Fake::with(vec![]);
        let out = execute(&cmd, true, &Keys(Ok(None)), &link, PRODUCT).unwrap();
        assert_eq!(out["would_call"]["method"], method);
        assert!(link.seen.borrow().is_empty());
        assert_clean(&out);
    }
}

#[test]
fn stdin_is_read_only_when_json_is_absent_and_is_bounded() {
    let mut input = FORWARD_OK.as_bytes();
    let cmd = fill_stdin(Command::Forward { json: None }, &mut input).unwrap();
    assert_eq!(cmd, forward(FORWARD_OK));
    let mut input = DELETE_OK.as_bytes();
    let cmd = fill_stdin(Command::Delete { json: None }, &mut input).unwrap();
    assert_eq!(cmd, delete(DELETE_OK));
    // With --json, stdin is not touched.
    let mut input = "ignored".as_bytes();
    let given = delete(DELETE_OK);
    assert_eq!(fill_stdin(given.clone(), &mut input).unwrap(), given);
    assert_eq!(input, "ignored".as_bytes());
    // Empty input is a usage error, and an oversized one is cut off and refused.
    let e = fill_stdin(Command::Delete { json: None }, &mut "  ".as_bytes()).unwrap_err();
    assert_eq!(e.code, "bad_usage");
    let huge = "x".repeat(SMALL_JSON_MAX * 2);
    let cmd = fill_stdin(Command::Delete { json: None }, &mut huge.as_bytes()).unwrap();
    let e = execute(&cmd, false, &paired(), &Fake::with(vec![]), PRODUCT).unwrap_err();
    assert_eq!(e.code, "bad_usage");
}

#[test]
fn doctor_lists_forward_and_delete() {
    let r = doctor::report(&config(), &paired(), &Fake::with(vec![]), false);
    let names: Vec<&str> = r["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    for want in [
        "label",
        "archive",
        "move",
        "attachment",
        "send",
        "forward",
        "delete",
        "approval",
    ] {
        assert!(names.contains(&want), "missing {want}");
    }
    for banned in ["trash", "purge", "empty_trash", "permanent_delete"] {
        assert!(!names.contains(&banned), "{banned}");
    }
}

#[test]
fn refusals_keep_their_code_and_a_known_reason() {
    let cases = [
        ("forbidden_profile", None, None),
        ("account_not_allowed", None, None),
        ("draft_failed", None, None),
        ("rate_limited", None, None),
        ("approval_denied", Some("user"), Some("user")),
        ("approval_denied", Some("timeout"), Some("timeout")),
        (
            "send_failed",
            Some("unknown_outcome"),
            Some("unknown_outcome"),
        ),
        (
            "trash_failed",
            Some("unknown_outcome"),
            Some("unknown_outcome"),
        ),
        (
            "trash_failed",
            Some("no_credentials"),
            Some("no_credentials"),
        ),
        ("trash_failed", Some("not_permitted"), Some("not_permitted")),
        (
            "trash_failed",
            Some("thread_missing"),
            Some("thread_missing"),
        ),
        // Free text in `reason` is dropped.
        ("trash_failed", Some("Bearer abc"), None),
    ];
    for (code, sent, kept) in cases {
        let mut err = json!({"code": code, "message": "m"});
        if let Some(r) = sent {
            err["reason"] = json!(r);
        }
        for cmd in [forward(FORWARD_OK), delete(DELETE_OK)] {
            let link = Fake::with(vec![Ok(json!({ "error": err }))]);
            let e = execute(&cmd, false, &paired(), &link, PRODUCT).unwrap_err();
            assert_eq!((e.code, e.reason), (code, kept));
            assert_eq!(e.exit_code(), 1);
            assert_clean(&e.to_json());
        }
    }
    // The Trash failure text never points at the Sent folder.
    let link = Fake::with(vec![Ok(
        json!({"error": {"code": "trash_failed", "message": "x"}}),
    )]);
    let e = execute(&delete(DELETE_OK), false, &paired(), &link, PRODUCT).unwrap_err();
    assert!(e.message.contains("Trash") && !e.message.contains("Sent"));
}

#[test]
fn the_status_command_reports_trashed_for_a_delete() {
    let done = json!({"status": "trashed", "kind": "delete", "approval_id": "a1"});
    let link = Fake::with(vec![Ok(done.clone())]);
    let out = execute(
        &approval(r#"{"approval_id":"a1"}"#),
        false,
        &paired(),
        &link,
        PRODUCT,
    )
    .unwrap();
    assert_eq!(out, done);
}
