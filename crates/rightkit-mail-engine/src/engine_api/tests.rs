//! The transport itself: what it refuses. Fakes only: a temp database.

use super::*;
use crate::test_support::{engine_ctx, locked_label, open_db};
use rightkit_app_lock::AppLockRuntime;
use serde_json::json;

#[test]
fn unknown_method_is_refused() {
    let e = InProcess::shared(Arc::new(engine_ctx(AppLockRuntime::unlocked(), None)));
    assert_eq!(
        e.call("mail.nope", json!({})).unwrap_err(),
        EngineError::UnknownMethod("mail.nope".into())
    );
}

#[test]
fn a_locked_app_refuses_reads_even_with_an_open_database() {
    let (_dir, conn, _) = open_db();
    let ctx = engine_ctx(AppLockRuntime::locked(None), Some(conn));
    let e = InProcess::shared(Arc::new(ctx));
    for (method, params) in [
        (reads::UNREAD_COUNTS, json!({})),
        (reads::SEARCH_THREADS, json!({"query": "hello"})),
        (
            reads::LIST_THREADS,
            json!({"account_id": null, "label": "INBOX", "category": null}),
        ),
    ] {
        assert_eq!(
            e.call(method, params).unwrap_err(),
            EngineError::Failed(locked_label().into()),
            "{method}"
        );
    }
}
