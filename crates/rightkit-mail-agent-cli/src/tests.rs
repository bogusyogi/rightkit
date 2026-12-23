//! Client behaviour with a fake key source and a fake link: pure functions,
//! no process spawn, no OS credential store, no running app.

use crate::cli::Command;
use crate::doctor;
use crate::execute::{execute, fill_stdin, DRAFT_JSON_MAX};
use crate::keystore::KeySource;
use crate::link::Link;
use crate::AgentCliConfig;
use rightkit_daemon::ServiceError;
use rightkit_roots::mode::AppId;
use serde_json::{json, Value};
use std::cell::RefCell;

#[cfg(test)]
mod kinds;
#[cfg(test)]
mod mutate;

const PRODUCT: &str = "ExampleMail";

pub(crate) fn config() -> AgentCliConfig {
    AgentCliConfig {
        app: AppId::with_dir("examplemail", "ExampleMail"),
        product_name: PRODUCT,
        binary_name: "examplemail-agent",
        version: "1.2.3",
        service: "examplemail-agent",
        caller: "agent-cli",
        host_stems: &["examplemail-core"],
        keychain_service: "com.example.mail",
        key_item: "agent-pairing",
        key_windows_account: "agent",
        windows_prefix: "ExampleMail",
    }
}

const KEY: &str = "fake-pairing-key-0123456789";

struct Keys(Result<Option<String>, String>);
impl KeySource for Keys {
    fn pairing_key(&self) -> Result<Option<String>, String> {
        self.0.clone()
    }
}
fn paired() -> Keys {
    Keys(Ok(Some(KEY.into())))
}

/// Replies with queued results and records (method, key, params).
struct Fake {
    replies: RefCell<Vec<Result<Value, Box<ServiceError>>>>,
    seen: RefCell<Vec<(String, String, Value)>>,
    probe: Result<(), Box<ServiceError>>,
}
impl Fake {
    fn with(replies: Vec<Result<Value, Box<ServiceError>>>) -> Self {
        Fake {
            replies: RefCell::new(replies),
            seen: RefCell::new(Vec::new()),
            probe: Ok(()),
        }
    }
}
impl Link for Fake {
    fn probe(&self) -> Result<(), Box<ServiceError>> {
        self.probe.clone()
    }
    fn call(&self, method: &str, key: &str, params: Value) -> Result<Value, Box<ServiceError>> {
        self.seen
            .borrow_mut()
            .push((method.into(), key.into(), params));
        self.replies.borrow_mut().remove(0)
    }
}

/// Same markers as the app's `agent::redact` (the engine cannot link the app crate).
fn assert_clean(v: &Value) {
    let s = v.to_string();
    for m in [
        "ya29.",
        "1//",
        "Bearer ",
        "refresh_token",
        "client_secret",
        KEY,
    ] {
        assert!(!s.contains(m), "output contains a secret-looking string");
    }
}

fn search(account: Option<&str>) -> Command {
    Command::Search {
        query: "invoice".into(),
        account: account.map(str::to_string),
        cursor: None,
    }
}

#[test]
fn unpaired_engine_reports_not_paired_and_sends_nothing() {
    let link = Fake::with(vec![]);
    let e = execute(
        &search(Some("agent@example.com")),
        false,
        &Keys(Ok(None)),
        &link,
        PRODUCT,
    )
    .unwrap_err();
    assert_eq!(e.code, "not_paired");
    assert_eq!(e.exit_code(), 1);
    assert!(link.seen.borrow().is_empty());
    assert_clean(&e.to_json());
}

#[test]
fn credential_store_failure_is_internal() {
    let link = Fake::with(vec![]);
    let e = execute(
        &Command::Accounts,
        false,
        &Keys(Err("x".into())),
        &link,
        PRODUCT,
    )
    .unwrap_err();
    assert_eq!(e.code, "internal");
}

#[test]
fn search_sends_key_and_params_and_returns_the_result() {
    let result = json!({"threads": [], "next_cursor": null});
    let link = Fake::with(vec![Ok(result.clone())]);
    let out = execute(
        &search(Some("agent@example.com")),
        false,
        &paired(),
        &link,
        PRODUCT,
    )
    .unwrap();
    assert_eq!(out, result);
    let seen = link.seen.borrow();
    assert_eq!(seen[0].0, "search");
    assert_eq!(seen[0].1, KEY);
    assert_eq!(
        seen[0].2,
        json!({"query": "invoice", "account": "agent@example.com"})
    );
    assert_clean(&out);
}

#[test]
fn search_without_account_uses_the_only_permitted_account() {
    let link = Fake::with(vec![
        Ok(json!({"accounts": [{"id": "agent@example.com", "display_name": "A"}]})),
        Ok(json!({"threads": [], "next_cursor": null})),
    ]);
    execute(&search(None), false, &paired(), &link, PRODUCT).unwrap();
    let seen = link.seen.borrow();
    assert_eq!(seen[0].0, "accounts");
    assert_eq!(seen[1].2["account"], "agent@example.com");
}

#[test]
fn search_without_account_refuses_when_ambiguous() {
    let link = Fake::with(vec![Ok(json!({"accounts": [{"id": "a"}, {"id": "b"}]}))]);
    let e = execute(&search(None), false, &paired(), &link, PRODUCT).unwrap_err();
    assert_eq!(e.code, "bad_request");
    assert_eq!(link.seen.borrow().len(), 1);
}

#[test]
fn gate_refusals_and_transport_failures_map_to_codes() {
    for code in [
        "unauthorised",
        "app_locked",
        "forbidden_profile",
        "account_not_allowed",
        "bad_request",
        "internal",
    ] {
        let link = Fake::with(vec![Ok(json!({"error": {"code": code, "message": "m"}}))]);
        let e = execute(&Command::Accounts, false, &paired(), &link, PRODUCT).unwrap_err();
        assert_eq!(e.code, code);
        assert_eq!(e.exit_code(), 1);
        assert_clean(&e.to_json());
    }
    let link = Fake::with(vec![Err(Box::new(ServiceError::retryable(
        "service_unavailable",
        "no service.json",
    )))]);
    let e = execute(&Command::Accounts, false, &paired(), &link, PRODUCT).unwrap_err();
    assert_eq!(e.code, "app_not_running");
}

#[test]
fn bad_input_is_bad_usage_before_any_request() {
    let link = Fake::with(vec![]);
    let long = Command::Search {
        query: "x".repeat(501),
        account: Some("a".into()),
        cursor: None,
    };
    for cmd in [
        Command::Search {
            query: "  ".into(),
            account: Some("a".into()),
            cursor: None,
        },
        long,
        Command::Labels { account: "".into() },
    ] {
        let e = execute(&cmd, false, &paired(), &link, PRODUCT).unwrap_err();
        assert_eq!(e.code, "bad_usage");
        assert_eq!(e.exit_code(), 2);
    }
    assert!(link.seen.borrow().is_empty());
}

#[test]
fn dry_run_contacts_nothing_and_shows_no_key() {
    let link = Fake::with(vec![]);
    let cmd = Command::Thread {
        thread_id: "t1".into(),
        account: "agent@example.com".into(),
    };
    let out = execute(&cmd, true, &Keys(Ok(None)), &link, PRODUCT).unwrap();
    assert_eq!(out["dry_run"], true);
    assert_eq!(out["would_call"]["method"], "thread");
    assert!(link.seen.borrow().is_empty());
    assert_clean(&out);
}

#[test]
fn doctor_reports_not_paired_and_exits_not_ready() {
    let link = Fake::with(vec![]);
    let r = doctor::report(&config(), &Keys(Ok(None)), &link, false);
    assert!(!doctor::is_ready(&r));
    let checks = r["readiness"]["checks"].as_array().unwrap();
    let pairing = checks.iter().find(|c| c["id"] == "pairing").unwrap();
    assert_eq!(pairing["status"], "not_paired");
    for k in [
        "app",
        "engine",
        "app_version",
        "contract_version",
        "capabilities",
        "readiness",
        "paths",
        "platform",
        "dry_run",
    ] {
        assert!(r.get(k).is_some(), "missing {k}");
    }
    assert_eq!(r["engine"], "examplemail-agent");
    assert_clean(&r);
}

#[test]
fn doctor_ready_when_paired_and_app_reachable_and_names_app_down() {
    let ok = doctor::report(&config(), &paired(), &Fake::with(vec![]), true);
    assert!(doctor::is_ready(&ok));
    assert_eq!(ok["dry_run"], true);
    assert_clean(&ok);
    let mut down = Fake::with(vec![]);
    down.probe = Err(Box::new(ServiceError::retryable(
        "service_unavailable",
        "x",
    )));
    let r = doctor::report(&config(), &paired(), &down, false);
    assert!(!doctor::is_ready(&r));
    let app = r["readiness"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "app")
        .unwrap()
        .clone();
    assert_eq!(app["status"], "app_not_running");
}

fn draft(json: &str) -> Command {
    Command::Draft {
        json: Some(json.into()),
    }
}

#[test]
fn draft_sends_the_object_unchanged_and_returns_the_result() {
    let input = json!({"account": "agent@example.com", "to": ["other@example.com"], "subject": "s", "body": "b"});
    let result = json!({"draft_id": "d1", "labelled": false});
    let link = Fake::with(vec![Ok(result.clone())]);
    let out = execute(&draft(&input.to_string()), false, &paired(), &link, PRODUCT).unwrap();
    assert_eq!(out, result);
    let seen = link.seen.borrow();
    assert_eq!((seen[0].0.as_str(), seen[0].1.as_str()), ("draft", KEY));
    assert_eq!(seen[0].2, input);
    assert_clean(&out);
}

#[test]
fn draft_without_account_uses_the_only_permitted_account() {
    let link = Fake::with(vec![
        Ok(json!({"accounts": [{"id": "agent@example.com"}]})),
        Ok(json!({"draft_id": "d1", "labelled": false})),
    ]);
    execute(
        &draft(r#"{"to":["other@example.com"]}"#),
        false,
        &paired(),
        &link,
        PRODUCT,
    )
    .unwrap();
    let seen = link.seen.borrow();
    assert_eq!(seen[1].0, "draft");
    assert_eq!(seen[1].2["account"], "agent@example.com");
}

#[test]
fn draft_dry_run_contacts_nothing() {
    let link = Fake::with(vec![]);
    let out = execute(
        &draft(r#"{"account":"agent@example.com"}"#),
        true,
        &Keys(Ok(None)),
        &link,
        PRODUCT,
    )
    .unwrap();
    assert_eq!(out["would_call"]["method"], "draft");
    assert!(link.seen.borrow().is_empty());
    assert_clean(&out);
}

#[test]
fn draft_input_that_is_not_one_json_object_is_bad_usage() {
    let link = Fake::with(vec![]);
    let big = format!(r#"{{"body":"{}"}}"#, "x".repeat(DRAFT_JSON_MAX));
    for text in ["", "not json", "[1]", "\"s\"", "{", big.as_str()] {
        let e = execute(&draft(text), false, &paired(), &link, PRODUCT).unwrap_err();
        assert_eq!((e.code, e.exit_code()), ("bad_usage", 2), "{text:.20}");
    }
    let none = execute(
        &Command::Draft { json: None },
        false,
        &paired(),
        &link,
        PRODUCT,
    )
    .unwrap_err();
    assert_eq!(none.code, "bad_usage");
    assert!(link.seen.borrow().is_empty());
}

#[test]
fn draft_reads_stdin_only_when_json_is_absent_and_bounds_it() {
    let mut input: &[u8] = br#"{"to":["other@example.com"]}"#;
    let c = fill_stdin(Command::Draft { json: None }, &mut input).unwrap();
    assert_eq!(c, draft(r#"{"to":["other@example.com"]}"#));
    // An explicit --json wins and stdin is not touched.
    let mut unread: &[u8] = b"ignored";
    let c = fill_stdin(draft("{}"), &mut unread).unwrap();
    assert_eq!(c, draft("{}"));
    assert_eq!(unread, b"ignored");
    // Other commands never read stdin.
    let mut unread: &[u8] = b"ignored";
    assert_eq!(
        fill_stdin(Command::Accounts, &mut unread).unwrap(),
        Command::Accounts
    );
    assert_eq!(unread, b"ignored");
    // Empty, invalid UTF-8 and oversized input are bad usage.
    let mut empty: &[u8] = b"  
";
    assert_eq!(
        fill_stdin(Command::Draft { json: None }, &mut empty)
            .unwrap_err()
            .code,
        "bad_usage"
    );
    let mut bad: &[u8] = &[0xff, 0xfe];
    assert_eq!(
        fill_stdin(Command::Draft { json: None }, &mut bad)
            .unwrap_err()
            .code,
        "bad_usage"
    );
    let huge = vec![b'a'; DRAFT_JSON_MAX + 10];
    let mut r: &[u8] = &huge;
    let c = fill_stdin(Command::Draft { json: None }, &mut r).unwrap();
    let e = execute(&c, false, &paired(), &Fake::with(vec![]), PRODUCT).unwrap_err();
    assert_eq!(e.code, "bad_usage");
}

#[test]
fn draft_failures_map_to_their_code() {
    let link = Fake::with(vec![Ok(
        json!({"error": {"code": "draft_failed", "message": "m"}}),
    )]);
    let e = execute(
        &draft(r#"{"account":"a"}"#),
        false,
        &paired(),
        &link,
        PRODUCT,
    )
    .unwrap_err();
    assert_eq!(e.code, "draft_failed");
    assert_eq!(e.exit_code(), 1);
}

fn send(json: &str) -> Command {
    Command::Send {
        json: Some(json.into()),
    }
}

fn approval(json: &str) -> Command {
    Command::Approval {
        json: Some(json.into()),
    }
}

#[test]
fn send_and_approval_pass_their_object_through_and_return_the_result() {
    let pending = json!({"status": "approval_pending", "approval_id": "ap1"});
    let link = Fake::with(vec![Ok(pending.clone()), Ok(json!({"status": "sent"}))]);
    let input = json!({"account": "agent@example.com", "draft_id": "d1"});
    let out = execute(&send(&input.to_string()), false, &paired(), &link, PRODUCT).unwrap();
    assert_eq!(out, pending);
    let poll = json!({"approval_id": "ap1"});
    let out = execute(
        &approval(&poll.to_string()),
        false,
        &paired(),
        &link,
        PRODUCT,
    )
    .unwrap();
    assert_eq!(out["status"], "sent");
    let seen = link.seen.borrow();
    assert_eq!((seen[0].0.as_str(), seen[0].1.as_str()), ("send", KEY));
    assert_eq!(seen[0].2, input);
    assert_eq!(seen[1].0, "approval");
    assert_eq!(seen[1].2, poll);
}

#[test]
fn send_without_account_uses_the_only_permitted_account() {
    let link = Fake::with(vec![
        Ok(json!({"accounts": [{"id": "agent@example.com"}]})),
        Ok(json!({"status": "approval_pending", "approval_id": "ap1"})),
    ]);
    execute(
        &send(r#"{"draft_id":"d1"}"#),
        false,
        &paired(),
        &link,
        PRODUCT,
    )
    .unwrap();
    let seen = link.seen.borrow();
    assert_eq!(seen[1].0, "send");
    assert_eq!(seen[1].2["account"], "agent@example.com");
}

#[test]
fn send_and_approval_need_their_ids_before_any_request() {
    let link = Fake::with(vec![]);
    for cmd in [
        send(r#"{"account":"agent@example.com"}"#),
        send(r#"{"draft_id":5}"#),
        send(r#"{"draft_id":""}"#),
        send("[1]"),
        send("not json"),
        approval("{}"),
        approval(r#"{"approval_id":" "}"#),
        approval(&format!(r#"{{"approval_id":"{}"}}"#, "x".repeat(201))),
        Command::Send { json: None },
        Command::Approval { json: None },
    ] {
        let e = execute(&cmd, false, &paired(), &link, PRODUCT).unwrap_err();
        assert_eq!((e.code, e.exit_code()), ("bad_usage", 2), "{cmd:?}");
    }
    assert!(link.seen.borrow().is_empty());
}

#[test]
fn send_and_approval_read_stdin_only_when_json_is_absent_and_bound_it() {
    let mut input: &[u8] = br#"{"draft_id":"d1"}"#;
    let c = fill_stdin(Command::Send { json: None }, &mut input).unwrap();
    assert_eq!(c, send(r#"{"draft_id":"d1"}"#));
    let mut input: &[u8] = br#"{"approval_id":"a"}"#;
    let c = fill_stdin(Command::Approval { json: None }, &mut input).unwrap();
    assert_eq!(c, approval(r#"{"approval_id":"a"}"#));
    let mut unread: &[u8] = b"ignored";
    assert_eq!(fill_stdin(send("{}"), &mut unread).unwrap(), send("{}"));
    assert_eq!(unread, b"ignored");
    let mut empty: &[u8] = b" ";
    let e = fill_stdin(Command::Send { json: None }, &mut empty).unwrap_err();
    assert_eq!(e.code, "bad_usage");
    let huge = vec![b'a'; 10_000];
    let mut r: &[u8] = &huge;
    let c = fill_stdin(Command::Approval { json: None }, &mut r).unwrap();
    let e = execute(&c, false, &paired(), &Fake::with(vec![]), PRODUCT).unwrap_err();
    assert_eq!(e.code, "bad_usage");
}

#[test]
fn send_dry_run_contacts_nothing() {
    let link = Fake::with(vec![]);
    let out = execute(
        &send(r#"{"account":"agent@example.com","draft_id":"d1"}"#),
        true,
        &Keys(Ok(None)),
        &link,
        PRODUCT,
    )
    .unwrap();
    assert_eq!(out["would_call"]["method"], "send");
    assert!(link.seen.borrow().is_empty());
}

#[test]
fn approval_refusals_keep_their_code_and_a_known_reason() {
    let cases = [
        ("approval_denied", Some("user"), Some("user")),
        ("approval_denied", Some("timeout"), Some("timeout")),
        ("draft_changed", None, None),
        (
            "send_failed",
            Some("unknown_outcome"),
            Some("unknown_outcome"),
        ),
        ("rate_limited", None, None),
        // Free text in `reason` is dropped.
        ("approval_denied", Some("Bearer abc"), None),
    ];
    for (code, sent, kept) in cases {
        let mut err = json!({"code": code, "message": "m"});
        if let Some(r) = sent {
            err["reason"] = json!(r);
        }
        let link = Fake::with(vec![Ok(json!({ "error": err }))]);
        let e = execute(
            &approval(r#"{"approval_id":"a"}"#),
            false,
            &paired(),
            &link,
            PRODUCT,
        )
        .unwrap_err();
        assert_eq!((e.code, e.reason), (code, kept));
        assert_eq!(e.exit_code(), 1);
        assert_eq!(
            e.to_json()["error"].get("reason").and_then(Value::as_str),
            kept
        );
        assert_clean(&e.to_json());
    }
}
