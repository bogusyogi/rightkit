//! The pipe against the real engine: same answers and same refusals as in process.

use std::sync::Arc;

use rightkit_app_lock::AppLockRuntime;
use serde_json::{json, Value};

use crate::core_ipc::rig_tests::{ipc, rig};
use crate::engine_api::{approvals, EngineError, EngineTransport, InProcess};
use crate::test_support::{engine_ctx, locked_label, open_db};

#[test]
fn both_transports_return_identical_reads() {
    let (_dir, conn, _path) = open_db();
    let ctx = Arc::new(engine_ctx(AppLockRuntime::unlocked(), Some(conn)));
    let direct = InProcess::shared(ctx.clone());
    let r = rig(Arc::new(InProcess::shared(ctx)));
    let pipe = ipc(&r);
    let calls = [
        (
            "mail.list_threads",
            json!({"account_id": null, "label": "INBOX", "category": null}),
        ),
        ("mail.unread_counts", json!({})),
        ("mail.list_labels", json!({"account_id": "acct"})),
        ("mail.search_threads", json!({"query": "hello"})),
    ];
    for (method, params) in calls {
        let expected = direct.call(method, params.clone()).expect(method);
        let piped = pipe.call(method, params).expect(method);
        assert_eq!(piped, expected, "{method}");
    }
}

fn params_for(method: &str) -> Value {
    match method {
        approvals::PENDING => json!({}),
        approvals::APPROVE => json!({"id": "ap-1", "content_hash": "h"}),
        _ => json!({"id": "ap-1"}),
    }
}

#[test]
fn a_locked_engine_refuses_reads_and_approvals_with_the_same_text_over_the_pipe() {
    let ctx = Arc::new(engine_ctx(AppLockRuntime::locked(None), None));
    let direct = InProcess::shared(ctx.clone());
    let r = rig(Arc::new(InProcess::shared(ctx)));
    let pipe = ipc(&r);
    let locked = EngineError::Failed(locked_label().into());
    for name in [
        "mail.unread_counts",
        approvals::PENDING,
        approvals::CARD,
        approvals::APPROVE,
        approvals::DENY,
    ] {
        let expected = direct.call(name, params_for(name)).unwrap_err();
        let piped = pipe.call(name, params_for(name)).unwrap_err();
        assert_eq!(piped, expected, "{name}");
        assert_eq!(piped, locked, "{name}");
    }
    for name in [approvals::CARD, approvals::APPROVE, approvals::DENY] {
        let err = pipe.call(name, json!({})).unwrap_err();
        assert!(
            matches!(err, EngineError::BadParams { .. }),
            "{name}: {err:?}"
        );
    }
}
