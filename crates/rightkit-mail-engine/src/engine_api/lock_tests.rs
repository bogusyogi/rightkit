//! Lock and key group. Fakes only: in-memory connections, a recording sink, a fake flag and open
//! hook. Nothing here reads the credential store or the real data folder.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use rightkit_app_lock::{AppLockRuntime, AppLockState, AppLockStatus};
use rightkit_db::rusqlite::Connection;
use serde_json::json;

use super::lock::{LockHooks, LOCK_GENERATION, SET_LOCK, SET_LOCK_ENABLED};
use super::*;
use crate::app_lock_transition::Opened;
use crate::runtime::events::RuntimeEvent;
use crate::test_support::{engine_ctx, locked_label};

#[derive(Default)]
struct Recorder(Mutex<Vec<RuntimeEvent>>);

impl EventSink for Recorder {
    fn emit(&self, event: RuntimeEvent) {
        self.0.lock().unwrap().push(event);
    }
}

struct Rig {
    ctx: Arc<EngineCtx>,
    engine: InProcess,
    events: Arc<Recorder>,
    opens: Arc<AtomicUsize>,
}

/// An engine that starts locked with no database open.
fn rig(enabled: bool) -> Rig {
    let events = Arc::new(Recorder::default());
    let opens = Arc::new(AtomicUsize::new(0));
    let counter = opens.clone();
    let flag = Arc::new(Mutex::new(enabled));
    let read = flag.clone();
    let mut ctx = engine_ctx(AppLockRuntime::locked(None), None);
    ctx.events = events.clone();
    ctx.lock = LockHooks {
        is_enabled: Arc::new(move || *read.lock().unwrap()),
        set_enabled: Arc::new(move |on| {
            *flag.lock().unwrap() = on;
            Ok(())
        }),
        open: Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(Opened {
                conn: Connection::open_in_memory().unwrap(),
                path: "mem".into(),
                reader: None,
            })
        }),
        service_mirror: Arc::new(|_| {}),
    };
    let ctx = Arc::new(ctx);
    Rig {
        engine: InProcess::shared(ctx.clone()),
        ctx,
        events,
        opens,
    }
}

fn status(v: Value) -> AppLockStatus {
    serde_json::from_value(v).unwrap()
}

fn generation(r: &Rig) -> u64 {
    r.engine
        .call(LOCK_GENERATION, json!({}))
        .unwrap()
        .as_u64()
        .unwrap()
}

#[test]
fn unlock_opens_once_and_emits_lock_changed() {
    let r = rig(true);
    let g = generation(&r);
    let s = status(
        r.engine
            .call(SET_LOCK, json!({"state": "unlocked", "generation": g}))
            .unwrap(),
    );
    assert_eq!(s.state, AppLockState::Unlocked);
    assert_eq!(r.opens.load(Ordering::SeqCst), 1);
    assert!(r.ctx.state().inner.lock().unwrap().conn.is_some());
    assert_eq!(
        *r.events.0.lock().unwrap(),
        vec![RuntimeEvent::LockChanged { locked: false }]
    );
}

#[test]
fn lock_closes_the_writer_and_emits() {
    let r = rig(true);
    let g = generation(&r);
    r.engine
        .call(SET_LOCK, json!({"state": "unlocked", "generation": g}))
        .unwrap();
    let s = status(r.engine.call(SET_LOCK, json!({"state": "locked"})).unwrap());
    assert_eq!(s.state, AppLockState::Locked);
    assert!(r.ctx.state().inner.lock().unwrap().conn.is_none());
    assert!(crate::db_gate::is_locked(r.ctx.state()));
    assert_eq!(
        r.events.0.lock().unwrap().last(),
        Some(&RuntimeEvent::LockChanged { locked: true })
    );
    assert_eq!(r.opens.load(Ordering::SeqCst), 1, "lock never reopens");
}

#[test]
fn a_lock_between_generation_and_unlock_discards_the_unlock() {
    let r = rig(true);
    let stale = generation(&r);
    r.engine.call(SET_LOCK, json!({"state": "locked"})).unwrap();
    assert!(generation(&r) > stale);
    let s = status(
        r.engine
            .call(SET_LOCK, json!({"state": "unlocked", "generation": stale}))
            .unwrap(),
    );
    assert_eq!(s.state, AppLockState::Locked);
    assert_eq!(
        r.opens.load(Ordering::SeqCst),
        0,
        "stale unlock must not open"
    );
    assert!(r.ctx.state().inner.lock().unwrap().conn.is_none());
}

#[test]
fn canceled_verification_stays_locked_with_the_reason() {
    let r = rig(true);
    let g = generation(&r);
    let s = status(
        r.engine
            .call(SET_LOCK, json!({"state": "canceled", "generation": g}))
            .unwrap(),
    );
    assert_eq!(s.state, AppLockState::Locked);
    assert_eq!(s.reason.as_deref(), Some("Verification was canceled."));
    assert_eq!(r.opens.load(Ordering::SeqCst), 0);
}

#[test]
fn set_lock_enabled_opens_flips_the_flag_and_supersedes_unlocks() {
    let r = rig(false);
    let stale = generation(&r);
    let s = status(
        r.engine
            .call(SET_LOCK_ENABLED, json!({"enabled": true}))
            .unwrap(),
    );
    assert_eq!(s.state, AppLockState::Unlocked);
    assert!(s.enabled);
    assert_eq!(r.opens.load(Ordering::SeqCst), 1);
    assert!(generation(&r) > stale);
    let s = status(
        r.engine
            .call(SET_LOCK_ENABLED, json!({"enabled": false}))
            .unwrap(),
    );
    assert_eq!(s.state, AppLockState::Disabled);
    assert_eq!(r.opens.load(Ordering::SeqCst), 1, "already open");
}

#[test]
fn bad_lock_params_name_the_method() {
    let r = rig(true);
    let err = r
        .engine
        .call(SET_LOCK, json!({"state": "ajar"}))
        .unwrap_err();
    assert!(
        matches!(&err, EngineError::BadParams { method, .. } if method == SET_LOCK),
        "{err:?}"
    );
    // An unlock without a generation is refused rather than defaulted.
    assert!(r
        .engine
        .call(SET_LOCK, json!({"state": "unlocked"}))
        .is_err());
}

#[test]
fn rotate_key_refuses_while_locked_and_touches_nothing() {
    let r = rig(true);
    let err = r
        .engine
        .call(maintenance::ROTATE_DB_KEY, json!({}))
        .unwrap_err();
    assert_eq!(err, EngineError::Failed(locked_label().into()));
    assert_eq!(r.opens.load(Ordering::SeqCst), 0);
}
