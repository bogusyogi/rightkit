//! Maintenance group: the licence gate, the lock gate, install progress and a key rotation that
//! fails or finds the database busy. Temp databases only. Nothing here reads the licence store or
//! the OS credential store, so the licence check is driven through the `_with` functions and the
//! real `db::rekey` is never called.

use super::maintenance::*;
use super::*;
use crate::db::semantic::status::{JobReport, SemanticState};
use crate::runtime::events::{EventSink, RuntimeEvent};
use crate::test_support::{app_state, engine_ctx, locked_label, open_db, plain_pool};
use rightkit_app_lock::AppLockRuntime;
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
struct RecordingSink(Mutex<Vec<RuntimeEvent>>);

impl EventSink for RecordingSink {
    fn emit(&self, event: RuntimeEvent) {
        self.0.lock().unwrap().push(event);
    }
}

/// Keep the folder while the engine is in use.
fn ctx_with(lock: AppLockRuntime) -> (tempfile::TempDir, EngineCtx) {
    let (dir, conn, _) = open_db();
    (dir, engine_ctx(lock, Some(conn)))
}

fn ctx() -> (tempfile::TempDir, EngineCtx) {
    ctx_with(AppLockRuntime::unlocked())
}

fn switched_on(c: &EngineCtx) -> bool {
    c.read("t", |c| Ok(crate::db::semantic::is_enabled(c)))
        .unwrap()
}

#[test]
fn status_reports_the_upsell_state_and_the_switch() {
    let (_dir, c) = ctx();
    let model = c
        .read("t", |c| Ok(crate::db::semantic::configured_model_id(c)))
        .unwrap();
    let free = serde_json::to_value(status_with(&c, false).unwrap()).unwrap();
    assert_eq!(
        free,
        json!({"pro": false, "enabled": false, "embed_model_id": model})
    );

    set_enabled_with(&c, true, true).unwrap();
    let on = serde_json::to_value(status_with(&c, true).unwrap()).unwrap();
    assert_eq!(
        on,
        json!({"pro": true, "enabled": true, "embed_model_id": model})
    );
    // A lapsed licence never reports the stale switch as on.
    let lapsed = serde_json::to_value(status_with(&c, false).unwrap()).unwrap();
    assert_eq!(lapsed["enabled"], json!(false));
}

#[test]
fn enabling_and_reindexing_need_pro_and_disabling_always_works() {
    let (_dir, c) = ctx();
    let refused = crate::host::host().labels.pro_required;
    assert_eq!(set_enabled_with(&c, false, true).unwrap_err(), refused);
    assert!(!switched_on(&c));
    assert_eq!(
        reindex_with(&c, false, "a@example.com").unwrap_err(),
        refused
    );

    set_enabled_with(&c, true, true).unwrap();
    reindex_with(&c, true, "a@example.com").unwrap();
    set_enabled_with(&c, false, false).unwrap();
    assert!(!switched_on(&c));
}

#[test]
fn search_is_empty_for_free_tier_and_when_switched_off() {
    let (_dir, c) = ctx();
    let p = SearchParams {
        query: "invoice".into(),
        account_id: None,
        label: None,
        category: None,
    };
    assert!(search_with(&c, false, &p).unwrap().is_empty());
    // Pro but off: empty, and the embedder (a missing model here) is never loaded.
    assert!(search_with(&c, true, &p).unwrap().is_empty());
}

#[test]
fn a_locked_app_refuses_compaction_and_rotation() {
    let (_dir, c) = ctx_with(AppLockRuntime::locked(None));
    let e = InProcess::shared(Arc::new(c));
    for method in [COMPACTION_STATUS, COMPACT_DATABASE, ROTATE_DB_KEY] {
        assert_eq!(
            e.call(method, json!({})).unwrap_err(),
            EngineError::Failed(locked_label().into()),
            "{method}"
        );
    }
}

fn progress(phase: &'static str, done: u64) -> crate::db::semantic::model_install::InstallProgress {
    crate::db::semantic::model_install::InstallProgress {
        phase,
        done,
        total: 10 << 20,
        file: Some("f".into()),
    }
}

#[test]
fn install_progress_is_published_in_order_and_download_is_throttled_per_mib() {
    let sink = RecordingSink::default();
    let mut last = u64::MAX;
    publish_progress(&sink, &mut last, progress("preflight", 0));
    for bytes in [1u64 << 20, (1 << 20) + 10, (1 << 20) + 20, 2 << 20] {
        publish_progress(&sink, &mut last, progress("download", bytes));
    }
    publish_progress(&sink, &mut last, progress("done", 10 << 20));
    let got = sink.0.lock().unwrap();
    let phases: Vec<_> = got
        .iter()
        .map(|e| match e {
            RuntimeEvent::SemanticModelInstallProgress { phase, done, .. } => {
                (phase.as_str(), *done)
            }
            _ => panic!("unexpected event"),
        })
        .collect();
    assert_eq!(
        phases,
        vec![
            ("preflight", 0),
            ("download", 1 << 20),
            ("download", 2 << 20),
            ("done", 10 << 20)
        ]
    );
}

#[test]
fn index_status_is_off_without_pro_even_with_the_switch_on() {
    let (_dir, c) = ctx();
    set_enabled_with(&c, true, true).unwrap();
    let s = index_status_with(&c, false, true, JobReport::Fine, |_| (true, false)).unwrap();
    assert_eq!(s.state, SemanticState::Off);
    assert!(s.can_install);
    assert!(!s.model_installed);
    assert_eq!((s.indexed, s.total), (0, 0));
}

#[test]
fn locked_app_refuses_index_status() {
    let (_dir, c) = ctx_with(AppLockRuntime::locked(None));
    let Err(err) = index_status_with(&c, true, false, JobReport::Fine, |_| (true, true)) else {
        panic!("a locked app answered");
    };
    assert_eq!(err, locked_label());
}

/// A writer with a marker row and a read pool in the slot.
fn rotation_state() -> (tempfile::TempDir, AppState) {
    let (dir, conn, path) = open_db();
    conn.execute_batch("CREATE TABLE keep (v INTEGER); INSERT INTO keep VALUES (7);")
        .unwrap();
    (
        dir,
        app_state(AppLockRuntime::unlocked(), Some(conn), &path),
    )
}

#[test]
fn failed_rekey_leaves_the_old_key_serving() {
    let (_dir, state) = rotation_state();
    let (_old_dir, old) = plain_pool(1, Arc::new(AtomicUsize::new(0)));
    let (_new_dir, fresh) = plain_pool(1, Arc::new(AtomicUsize::new(0)));
    *state.reader.lock().unwrap() = Some(old);

    let err = rotate_db_key_with(
        &state,
        Duration::from_secs(1),
        |_, _| Err("rekey failed (db unchanged): boom".into()),
        move |_| Some(fresh),
    )
    .unwrap_err();
    assert_eq!(err, "rekey failed (db unchanged): boom");
    // The writer still reads its data and the reader slot holds a fresh pool.
    let w = state.inner.lock().unwrap();
    let v: i64 = w
        .conn
        .as_ref()
        .unwrap()
        .query_row("SELECT v FROM keep", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 7);
    assert!(state.reader.lock().unwrap().is_some());
}

#[test]
fn rekey_is_not_attempted_when_readers_do_not_drain() {
    let (_dir, state) = rotation_state();
    let (_old_dir, old) = plain_pool(1, Arc::new(AtomicUsize::new(0)));
    let (_new_dir, fresh) = plain_pool(1, Arc::new(AtomicUsize::new(0)));
    let held = old.get_timeout(Duration::from_secs(1)).unwrap().unwrap();
    *state.reader.lock().unwrap() = Some(old);

    let attempted = AtomicBool::new(false);
    let err = rotate_db_key_with(
        &state,
        Duration::from_millis(50),
        |_, _| {
            attempted.store(true, Ordering::SeqCst);
            Ok(None)
        },
        move |_| Some(fresh),
    )
    .unwrap_err();
    drop(held);
    assert_eq!(
        err,
        "The database is busy; try rotating the key again shortly."
    );
    assert!(!attempted.load(Ordering::SeqCst));
    assert!(state.reader.lock().unwrap().is_some());
}
