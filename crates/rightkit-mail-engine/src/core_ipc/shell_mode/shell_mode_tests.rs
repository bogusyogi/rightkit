//! The event pump against a real host: order, pending approvals and a replaced core.

use std::sync::Arc;

use rightkit_daemon::stop::StopCause;
use serde_json::json;

use super::subscribe;
use crate::core_ipc::client::IpcTransport;
use crate::core_ipc::rig_tests::{endpoint, rig, rig_on, wait_for, Core, Recorder};
use crate::engine_api::EngineTransport;
use crate::runtime::events::{EventSink, RuntimeEvent};

#[test]
fn subscribe_re_sends_every_pending_approval_between_the_snapshot_and_live_events() {
    // An approval created while no subscription was up never reached the shell as an event.
    let r = rig(Core::new(false, &["ap-1", "ap-2"]));
    let seen = Arc::new(Recorder::default());
    let pump = subscribe(endpoint(&r), seen.clone()).expect("pump");
    wait_for("the snapshot and both approvals", || {
        seen.0.lock().unwrap().len() >= 3
    });
    let live = [
        RuntimeEvent::SyncStarted {
            account_id: "a".into(),
        },
        RuntimeEvent::LockChanged { locked: true },
    ];
    for event in live.clone() {
        r.hub.emit(event);
    }
    wait_for("the live events", || seen.0.lock().unwrap().len() >= 5);
    let mut expected = vec![
        RuntimeEvent::ThreadsInvalidated,
        RuntimeEvent::ApprovalCreated {
            approval_id: "ap-1".into(),
        },
        RuntimeEvent::ApprovalCreated {
            approval_id: "ap-2".into(),
        },
    ];
    expected.extend(live);
    assert_eq!(seen.0.lock().unwrap()[..5].to_vec(), expected);
    pump.stop();
}

#[test]
fn a_replaced_core_serves_the_same_transport_and_the_pump_resubscribes() {
    let core = Core::new(false, &[]);
    let first = rig(core.clone());
    let (suite, secret) = (first.suite.clone(), first.secret.clone());
    let ep = endpoint(&first);
    let pipe = IpcTransport::new(ep.clone());
    let seen = Arc::new(Recorder::default());
    let pump = subscribe(ep, seen.clone()).expect("pump");
    let snapshots = || {
        seen.0
            .lock()
            .unwrap()
            .iter()
            .filter(|e| **e == RuntimeEvent::ThreadsInvalidated)
            .count()
    };
    wait_for("the first snapshot", || snapshots() >= 1);
    assert!(pipe.call("mail.unread_counts", json!({})).is_ok());

    first.stop.trigger(StopCause::Requested);
    drop(first);
    let _second = rig_on(suite, secret, core, None);
    pipe.discard_connections();
    assert!(pipe.call("mail.unread_counts", json!({})).is_ok());
    wait_for("a snapshot from the replacement", || snapshots() >= 2);
    pump.stop();
}
