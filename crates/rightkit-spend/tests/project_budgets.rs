//! One journey through per-project spend budgets: a budget is created, refused until the owner
//! approves it, issues allowances that never exceed what is left, takes each spend report once,
//! flags an overrun instead of refusing it, and writes every step to the audit log. The owner's
//! click is the app's; this journey stands in for it by calling `Store::approve` with the bind the
//! owner would be shown.
#![cfg(feature = "project-budgets")]

use rightkit_spend::project_budgets::{approval_bind, ProjectBudgets, Store};
use serde_json::Value;

const CONFIG: ProjectBudgets = ProjectBudgets {
    actor: "app",
    route: "app.budget",
    seal_service: "rightkit-test.budget-seal",
    seal_account: "budget-seal-v1",
    seal_domain: b"rightkit-test.budget.seal.v1",
    approval_tool: "budget.approve",
    product: "App",
    command: "app budget",
};

fn number(value: &Value, key: &str) -> f64 {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} in {value}"))
        .parse()
        .unwrap_or_else(|_| panic!("{key} in {value}"))
}

/// Takes away the seal key, also when the journey failed.
struct CleanUp;

impl Drop for CleanUp {
    fn drop(&mut self) {
        let deleted = rightkit_credentials::Namespace::new(CONFIG.seal_service.to_string()).map(
            |namespace| {
                rightkit_credentials::Store::open(rightkit_credentials::Config::new(namespace))
                    .delete(CONFIG.seal_account)
                    .is_ok()
            },
        );
        if !std::thread::panicking() {
            assert!(matches!(deleted, Ok(true)), "the seal key was not removed");
        }
    }
}

#[test]
fn a_new_budget_starts_unapproved_and_bad_amounts_create_none() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open_at(&dir.path().join("budgets.sqlite3"), CONFIG).unwrap();
    let alpha = store.create("alpha", "25", "USD").unwrap();
    let id = alpha["id"].as_str().unwrap().to_string();
    assert_eq!(alpha["approved"], false, "{alpha}");
    assert_eq!(number(&alpha, "limit"), 25.0);
    assert_eq!(number(&alpha, "spent"), 0.0);
    assert!(store.create("alpha", "0", "USD").is_err());
    assert!(store.create("alpha", "-3", "USD").is_err());
    assert_eq!(
        store.list().unwrap()["budgets"].as_array().unwrap().len(),
        1
    );
    assert_eq!(store.show(&id).unwrap()["approved"], false);
}

#[test]
#[ignore = "issue and approve create the seal key in the OS credential store; there is no disposable backend"]
fn budget_journey() {
    let dir = tempfile::tempdir().unwrap();
    let _clean_up = CleanUp;
    let mut store = Store::open_at(&dir.path().join("budgets.sqlite3"), CONFIG).unwrap();

    // A budget starts unapproved with nothing spent; bad amounts never create one.
    let alpha = store.create("alpha", "25", "USD").unwrap();
    let id = alpha["id"].as_str().unwrap().to_string();
    assert_eq!(alpha["approved"], false, "{alpha}");
    assert_eq!(number(&alpha, "limit"), 25.0);
    assert_eq!(number(&alpha, "spent"), 0.0);
    assert!(store.create("alpha", "0", "USD").is_err());
    assert!(store.create("alpha", "-3", "USD").is_err());
    assert_eq!(
        store.list().unwrap()["budgets"].as_array().unwrap().len(),
        1
    );

    let bind = approval_bind(
        CONFIG.approval_tool,
        &id,
        alpha["project"].as_str().unwrap(),
        alpha["currency"].as_str().unwrap(),
        alpha["limit"].as_str().unwrap(),
    );
    // An approval bound to anything but this budget's own facts is refused.
    match store.approve(&id, "owner", "not-the-bind") {
        Err(error) => assert_eq!(error.code, "budget_changed", "{error}"),
        Ok(done) => panic!("approved with the wrong bind: {done}"),
    }
    assert_eq!(store.show(&id).unwrap()["approved"], false);
    // Unapproved: nothing is issued.
    assert_eq!(
        store.issue("alpha", Some("1"), None).unwrap_err().code,
        "not_approved"
    );
    assert_eq!(
        store.issue("nobody", None, None).unwrap_err().code,
        "no_budget"
    );

    let approved = store.approve(&id, "owner", &bind).unwrap();
    assert_eq!(approved["approved"], true, "{approved}");
    // Approving again changes and records nothing.
    store.approve(&id, "owner", &bind).unwrap();

    // An allowance reserves its amount; one past what is left is refused.
    let first = store.issue("alpha", Some("10"), Some(60)).unwrap();
    let allowance = first["id"].as_str().unwrap().to_string();
    assert_eq!(number(&first, "remaining"), 10.0);
    assert_eq!(
        store.issue("alpha", Some("20"), None).unwrap_err().code,
        "over_budget"
    );
    assert_eq!(number(&store.show(&id).unwrap(), "available"), 15.0);
    assert!(
        store.issue("alpha", Some("1"), Some(0)).is_err(),
        "a ttl of 0 is refused"
    );

    // Spend is reported once per report id and decrements the allowance and the budget.
    let r1 = store.report(&allowance, "3", "r1", false).unwrap();
    assert_eq!(number(&r1, "allowanceSpent"), 3.0, "{r1}");
    assert_eq!(number(&r1, "allowanceRemaining"), 7.0);
    assert_eq!(r1["duplicate"], false);
    let again = store.report(&allowance, "3", "r1", false).unwrap();
    assert_eq!(again["duplicate"], true);
    assert_eq!(
        number(&again, "allowanceSpent"),
        3.0,
        "a retried report counts once"
    );
    let conflict = store.report(&allowance, "4", "r1", false).unwrap_err();
    assert_eq!(conflict.code, "report_conflict");
    assert!(store.report("alw_unknown", "1", "r9", false).is_err());

    // The final report closes the allowance and releases what it did not spend.
    let closed = store.report(&allowance, "4", "r2", true).unwrap();
    assert_eq!(closed["allowanceClosed"], true, "{closed}");
    assert_eq!(number(&closed, "allowanceSpent"), 7.0);
    assert_eq!(number(&closed, "budgetRemaining"), 18.0);
    let shown = store.show(&id).unwrap();
    assert_eq!(number(&shown, "spent"), 7.0, "{shown}");
    assert_eq!(number(&shown, "available"), 18.0);

    // Spend past the allowance is recorded and flagged, never refused.
    let second = store.issue("alpha", Some("5"), None).unwrap();
    let over = store
        .report(second["id"].as_str().unwrap(), "9", "r3", true)
        .unwrap();
    assert_eq!(over["overrun"], true, "{over}");
    assert_eq!(number(&over, "budgetSpent"), 16.0);

    // Everything above is in the audit log, newest first.
    let audit = store.audit_log(Some(&id), 100).unwrap();
    let actions: Vec<&str> = audit["audit"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["action"].as_str().unwrap())
        .collect();
    for wanted in ["create", "approve", "issue", "report"] {
        assert!(
            actions.contains(&wanted),
            "{wanted} missing from {actions:?}"
        );
    }
    assert_eq!(actions.last(), Some(&"create"));
    assert_eq!(
        store.audit_log(None, 1).unwrap()["audit"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    drop(store);
}
