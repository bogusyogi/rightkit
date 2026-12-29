//! A call that meets a takeover is replayed only when the host refused it before dispatch.

use crate::{
    host_with_options, Allowlist, CallContext, Client, ClientPool, ConnectError, Emit, Handler,
    HostOptions, Hosted, RetryPolicy, ServiceConfig, ServiceError, Suite, ERROR_HOST_HANDOFF,
    ERROR_RESULT_UNDELIVERED,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Counts dispatches of `mutate`; when `hand_off` is filled, each one also accepts a takeover
/// while it runs, so the reply leaves a host that refuses the next request.
#[derive(Default)]
struct Mutates {
    dispatched: AtomicUsize,
    hand_off: std::sync::OnceLock<Arc<AtomicBool>>,
}

impl Handler for Mutates {
    fn call(
        &self,
        _cx: &CallContext,
        _method: &str,
        _params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        self.dispatched.fetch_add(1, Ordering::SeqCst);
        if let Some(handoff) = self.hand_off.get() {
            handoff.store(true, Ordering::SeqCst);
        }
        // Larger than the frame limit below, so it is announced and fetched in pieces.
        Ok(json!("x".repeat(20_000)))
    }
}

fn mutating_host(dir: &tempfile::TempDir) -> (Suite, Hosted, Arc<Mutates>) {
    let suite = Suite::at(dir.path().join("suite")).unwrap();
    let mut cfg = ServiceConfig::new(
        "replay",
        "incumbent",
        5,
        "test",
        Allowlist::new().allow("app", ["mutate"]),
    );
    cfg.frame_limit = 4096;
    let handler = Arc::new(Mutates::default());
    let options = HostOptions::new().max_message(1 << 20);
    let hosted = host_with_options(&suite, cfg, handler.clone(), options).unwrap();
    (suite, hosted, handler)
}

fn replay_policy(idempotent: bool) -> RetryPolicy {
    RetryPolicy {
        max_attempts: 3,
        backoff: Duration::from_millis(1),
        give_up_after: Duration::from_secs(30),
        request_deadline: Some(Duration::from_secs(10)),
        idempotent,
    }
}

#[test]
fn a_completed_call_whose_result_meets_a_handoff_is_never_dispatched_again() {
    for idempotent in [false, true] {
        for pooled in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (suite, hosted, handler) = mutating_host(&dir);
            let handoff = hosted.handoff_switch();
            handler.hand_off.set(handoff.clone()).unwrap();
            // Each new connection finds a host that accepts, as after a takeover, so a
            // resent request would be dispatched and counted.
            let connect = move |deadline| {
                handoff.store(false, Ordering::SeqCst);
                Client::connect_with(&suite, "replay", "app", deadline)
                    .map_err(ConnectError::from)
            };
            let policy = replay_policy(idempotent);
            let result = if pooled {
                ClientPool::new(1, connect).call_with_policy(
                    "mutate",
                    Value::Null,
                    policy,
                    &mut |_| {},
                )
            } else {
                Client::call_retrying_over(
                    connect,
                    "mutate",
                    Value::Null,
                    policy,
                    &mut |_| {},
                )
            };
            let e = result.unwrap_err();
            assert_eq!(e.code, ERROR_RESULT_UNDELIVERED, "{e:?}");
            assert!(!e.retryable, "{e:?}");
            assert_eq!(
                e.details().unwrap()["cause"]["code"],
                ERROR_HOST_HANDOFF
            );
            assert_eq!(handler.dispatched.load(Ordering::SeqCst), 1);
        }
    }
}

#[test]
fn a_request_refused_by_a_handoff_before_dispatch_is_still_resent() {
    for pooled in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (suite, hosted, handler) = mutating_host(&dir);
        let handoff = hosted.handoff_switch();
        let connects = Arc::new(AtomicUsize::new(0));
        let counted = connects.clone();
        // The takeover is accepted after the first hello, ahead of its request.
        let connect = move |deadline| {
            handoff.store(false, Ordering::SeqCst);
            let client = Client::connect_with(&suite, "replay", "app", deadline)?;
            handoff.store(
                counted.fetch_add(1, Ordering::SeqCst) == 0,
                Ordering::SeqCst,
            );
            Ok::<_, ConnectError>(client)
        };
        let policy = replay_policy(false);
        let result = if pooled {
            ClientPool::new(1, connect).call_with_policy(
                "mutate",
                Value::Null,
                policy,
                &mut |_| {},
            )
        } else {
            Client::call_retrying_over(
                connect,
                "mutate",
                Value::Null,
                policy,
                &mut |_| {},
            )
        };
        assert_eq!(result.unwrap(), json!("x".repeat(20_000)));
        assert_eq!(connects.load(Ordering::SeqCst), 2);
        assert_eq!(handler.dispatched.load(Ordering::SeqCst), 1);
    }
}
