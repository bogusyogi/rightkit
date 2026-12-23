use super::*;
use crate::test_support::{app_state, locked_label, plain_pool};
use rightkit_app_lock::AppLockState;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn locked_state() -> Arc<AppState> {
    let state = app_state(AppLockRuntime::locked(None), None, "");
    state.inner.lock().unwrap().error = Some(locked_label().into());
    Arc::new(state)
}

/// An open that installs an in-memory writer and a fresh reader pool, and is counted.
#[derive(Default)]
struct Opener {
    opens: AtomicUsize,
    dirs: std::sync::Mutex<Vec<tempfile::TempDir>>,
}

impl Opener {
    fn count(&self) -> usize {
        self.opens.load(Ordering::SeqCst)
    }

    fn open(&self) -> Result<Opened, String> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        let (dir, pool) = plain_pool(3, Arc::default());
        self.dirs.lock().unwrap().push(dir);
        Ok(Opened {
            conn: Connection::open_in_memory().unwrap(),
            path: "mem".into(),
            reader: Some(pool),
        })
    }

    /// Run `f` with the lock on and this opener.
    fn with_env<R>(&self, f: impl FnOnce(&EngineEnv<'_>) -> R) -> R {
        let open = || self.open();
        f(&EngineEnv {
            is_enabled: &|| true,
            set_enabled: &|_| Ok(()),
            open: &open,
            mirror: &|_: AppLockMirror| {},
        })
    }

    /// What the shell does after its own verification succeeded.
    fn unlock(&self, st: &AppState, started: u64) -> AppLockStatus {
        self.with_env(|e| complete_unlock(st, e, started)).unwrap()
    }
}

#[test]
fn unlock_opens_once_and_publishes_together() {
    let st = locked_state();
    let opener = Opener::default();
    let s = opener.unlock(&st, st.transitions.current());
    assert_eq!(s.state, AppLockState::Unlocked);
    assert_eq!(opener.count(), 1);
    assert!(st.inner.lock().unwrap().conn.is_some());
    assert!(st.reader.lock().unwrap().is_some());
}

#[test]
fn lock_during_unlock_stays_locked() {
    let st = locked_state();
    let opener = Opener::default();
    // The shell reads the generation, then prompts; the lock arrives while it waits.
    let started = st.transitions.current();
    let locked = opener.with_env(|e| engine_lock(&st, e));
    assert_eq!(locked.state, AppLockState::Locked);
    let res = opener.unlock(&st, started);
    assert_eq!(
        res.state,
        AppLockState::Locked,
        "stale unlock must be discarded"
    );
    assert_eq!(opener.count(), 0, "stale unlock must not open");
    assert!(st.inner.lock().unwrap().conn.is_none());
    assert!(st.reader.lock().unwrap().is_none());
    assert!(crate::db_gate::is_locked(&st));
}

#[test]
fn two_concurrent_unlocks_open_once() {
    let st = locked_state();
    let opener = Opener::default();
    let barrier = std::sync::Barrier::new(2);
    let started = st.transitions.current();
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                barrier.wait(); // both verified before either publishes
                assert_eq!(opener.unlock(&st, started).state, AppLockState::Unlocked);
            });
        }
    });
    assert_eq!(opener.count(), 1);
}

#[test]
fn disable_during_unlock_wins_and_unlock_discards() {
    let st = locked_state();
    let opener = Opener::default();
    let started = st.transitions.current();
    let s = opener.with_env(|e| apply_enabled(&st, e, false)).unwrap();
    assert_eq!(s.state, AppLockState::Disabled);
    // The disable transition opened the DB itself (not left closed).
    assert!(st.inner.lock().unwrap().conn.is_some());
    let res = opener.unlock(&st, started);
    assert_eq!(
        res.state,
        AppLockState::Disabled,
        "unlock must not overwrite"
    );
    assert_eq!(opener.count(), 1, "the stale unlock opened nothing more");
}

#[test]
fn canceled_unlock_stays_locked_without_opening() {
    let st = locked_state();
    let opener = Opener::default();
    let started = st.transitions.current();
    let s = opener.with_env(|e| cancel_unlock(&st, e, started));
    assert_eq!(s.state, AppLockState::Locked);
    assert_eq!(opener.count(), 0);
}

#[test]
fn lock_closes_the_read_pool_and_checked_out_reader_is_dropped_on_return() {
    let st = locked_state();
    let opener = Opener::default();
    opener.unlock(&st, st.transitions.current());
    let pool = st.reader.lock().unwrap().as_ref().unwrap().clone();
    let held = pool.get().unwrap();
    // The lock waits for checked-out readers: return this one once the handle is gone.
    std::thread::scope(|scope| {
        scope.spawn(|| opener.with_env(|e| engine_lock(&st, e)));
        while !crate::db_gate::is_locked(&st) || st.reader.lock().unwrap().is_some() {
            std::thread::yield_now();
        }
        drop(held);
    });
    assert_eq!((pool.total_len(), pool.idle_len()), (0, 0));
    assert!(pool.get().is_err());
    assert_eq!(opener.count(), 1, "lock never reopens");
}

#[test]
fn unlock_after_lock_installs_a_fresh_pool() {
    let st = locked_state();
    let opener = Opener::default();
    opener.unlock(&st, st.transitions.current());
    let first = st.reader.lock().unwrap().as_ref().unwrap().clone();
    opener.with_env(|e| engine_lock(&st, e));
    opener.unlock(&st, st.transitions.current());
    let second = st.reader.lock().unwrap().as_ref().unwrap().clone();
    assert!(first.get().is_err(), "old pool stays closed");
    assert!(second.get().is_ok());
}
