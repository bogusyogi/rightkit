//! The shell's record of the lock, which a replacement core starts from: it may only go stale in
//! the locked direction.

use rightkit_app_lock::AppLockState;
use rightkit_daemon::stop::StopCause;
use rightkit_daemon::supervisor::LockState;
use serde_json::{json, Value};

use super::{lock_state_fn, CoreStatus, LockMirror};
use crate::core_ipc::client::{IpcTransport, Supervision};
use crate::core_ipc::rig_tests::{endpoint, lock_answer, rig, Core};
use crate::engine_api::{lock, EngineTransport};

fn status_answer(locked: bool) -> Value {
    let state = if locked {
        AppLockState::Locked
    } else {
        AppLockState::Unlocked
    };
    lock_answer(true, state)
}

#[test]
fn answers_through_the_pipe_teach_the_mirror_and_a_lost_one_leaves_it_locked() {
    let r = rig(Core::new(true, &[]));
    let mirror = LockMirror::new(true);
    let pipe = IpcTransport::new(endpoint(&r)).with_supervision(Supervision {
        status: CoreStatus::new(),
        mirror: mirror.clone(),
    });
    let state = lock_state_fn(mirror.clone());
    assert_eq!(state(), LockState::Locked);

    let status = pipe
        .call("ui.set_lock", json!({"state": "unlocked", "generation": 0}))
        .unwrap();
    assert_eq!(status["state"], "unlocked");
    assert_eq!(state(), LockState::Unlocked);

    // With the app lock off a replacement is never started locked: nothing could open it.
    pipe.call("ui.set_lock", json!({"state": "locked"}))
        .unwrap();
    assert_eq!(state(), LockState::Locked);
    pipe.call("ui.set_lock_enabled", json!({"enabled": false}))
        .unwrap();
    assert_eq!(state(), LockState::Unlocked);

    // The core dies. A lock request gets no answer: the replacement starts locked, and an
    // unanswered unlock does not change that.
    r.stop.trigger(StopCause::Requested);
    drop(r);
    pipe.discard_connections();
    assert!(pipe
        .call("ui.set_lock", json!({"state": "locked"}))
        .is_err());
    assert_eq!(state(), LockState::Locked);
    assert!(pipe
        .call("ui.set_lock", json!({"state": "unlocked", "generation": 0}))
        .is_err());
    assert_eq!(state(), LockState::Locked);
    assert_eq!(mirror.fallback_status().state, AppLockState::Locked);
}

/// A poll that read "unlocked" before the user locked can answer after the lock.
#[test]
fn a_late_unlocked_answer_never_clears_a_newer_lock() {
    let m = LockMirror::new(false);
    let poll = m.begin(lock::LOCK_STATUS, &json!({}));
    let req = m.begin(lock::SET_LOCK, &json!({"state": "locked"}));
    assert!(m.blocks_db(), "set the moment the locking request is sent");
    m.observe(&req, &status_answer(true));
    m.observe(&poll, &status_answer(false));
    assert!(m.blocks_db());
    assert_eq!(m.fallback_status().state, AppLockState::Locked);

    // A poll that started while a request was still in flight is stale even after it ended.
    let m = LockMirror::new(false);
    let req = m.begin(lock::SET_LOCK, &json!({"state": "locked"}));
    let during = m.begin(lock::LOCK_STATUS, &json!({}));
    m.observe(&req, &status_answer(true));
    m.observe(&during, &status_answer(false));
    assert!(m.blocks_db());

    // An unlock answer overtaken by a newer lock request cannot clear it either.
    let m = LockMirror::new(true);
    let unlock = m.begin(
        lock::SET_LOCK,
        &json!({"state": "unlocked", "generation": 1}),
    );
    let relock = m.begin(lock::SET_LOCK, &json!({"state": "locked"}));
    m.observe(&unlock, &status_answer(false));
    assert!(m.blocks_db());
    m.observe(&relock, &status_answer(true));
    assert!(m.blocks_db());

    // Ordered answers still clear: a poll that began after every request ended.
    let poll = m.begin(lock::LOCK_STATUS, &json!({}));
    m.observe(&poll, &status_answer(false));
    assert!(!m.blocks_db());
    // The fallback is the last answer itself, not one made up from `blocks_db`.
    assert!(m.fallback_status().enabled);
}
