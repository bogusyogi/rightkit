//! The approval methods (`approvals.*`): they are registered, refused while locked, and refused
//! without the id (and hash) the card showed. Nothing here reaches Gmail or a real data folder.

use super::*;
use crate::agent::access::LOCKED_MESSAGE;
use crate::test_support::engine_ctx;
use rightkit_app_lock::AppLockRuntime;
use serde_json::json;

const NAMES: [&str; 4] = [
    approvals::PENDING,
    approvals::CARD,
    approvals::APPROVE,
    approvals::DENY,
];

fn engine(lock: AppLockRuntime) -> InProcess {
    InProcess::shared(Arc::new(engine_ctx(lock, None)))
}

fn params(method: &str) -> serde_json::Value {
    match method {
        approvals::PENDING => json!({}),
        approvals::APPROVE => json!({"id": "ap-1", "content_hash": "h"}),
        _ => json!({"id": "ap-1"}),
    }
}

#[test]
fn the_four_methods_are_registered_once() {
    let table = method_table();
    for name in NAMES {
        assert!(table.contains_key(name), "{name} missing");
    }
    assert_eq!(
        NAMES,
        [
            "approvals.pending",
            "approvals.card",
            "approvals.approve",
            "approvals.deny"
        ]
    );
}

#[test]
fn a_locked_app_refuses_every_decision_with_the_gate_message() {
    let e = engine(AppLockRuntime::locked(None));
    for name in NAMES {
        let err = e.call(name, params(name)).unwrap_err();
        assert_eq!(err, EngineError::Failed(LOCKED_MESSAGE.into()), "{name}");
    }
}

#[test]
fn params_without_an_id_are_refused_by_name() {
    let e = engine(AppLockRuntime::unlocked());
    for name in [approvals::CARD, approvals::APPROVE, approvals::DENY] {
        let err = e.call(name, json!({})).unwrap_err();
        assert!(
            matches!(&err, EngineError::BadParams { method, .. } if method == name),
            "{name}: {err:?}"
        );
    }
    // Approve needs the hash the card showed, even for an id that exists.
    let err = e
        .call(approvals::APPROVE, json!({"id": "ap-1"}))
        .unwrap_err();
    assert!(matches!(err, EngineError::BadParams { .. }), "{err:?}");
}
