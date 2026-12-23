//! App-lock gate for every database connection, plus the crate-wide lock order.
//!
//! LOCK ORDER (acquire strictly left to right, never the reverse):
//!   `transitions` gate  ->  `inner` (writer)  ->  `reader`  ->  `app_lock`
//! `reader` is the slot holding the read-pool HANDLE: lock it only to clone or
//! replace the handle, never while a query runs. The pool's own mutex is a
//! leaf under it, and a query may wait on that mutex's condvar only with no
//! other lock held.
//! `db_path` (an RwLock around the path string) is a leaf too: set or read it
//! while holding anything, never take another lock under it.
//! `app_lock` is a leaf: never hold it while taking another lock. Never hold
//! it across an `.await`.
//!
//! Locked-state rules (single choke point for the writer helpers and both
//! reader helpers):
//! * Locked (or app-lock unavailable) means NO connection may be used, opened,
//!   reopened, or substituted by the writer. Callers get the host's `locked` label.
//! * A missing reader pool is created only when the app is unlocked or
//!   disabled, and a pooled connection is never obtained without a fresh
//!   unlocked check immediately before AND after `ReadPool::get`.
//! * Locking closes the pool under the transition gate: idle connections close
//!   at once, checked-out ones finish their statement and close on return.
//! * Commands that work while locked never touch the DB: `app_lock_status`,
//!   `unlock_app`, `lock_app`, `set_app_lock_enabled`, `runtime_health`,
//!   `db_health`.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use rightkit_db::rusqlite::Connection;

use rightkit_db::{DbError, ReadPool};

use crate::{AppState, DbInner};

/// Whether `message` is the host's "app is locked" text (also stored in `DbInner::error` at lock
/// time). The only comparison with it.
pub fn is_locked_error(message: &str) -> bool {
    message == crate::host::host().labels.locked
}

/// Serialises lock / unlock / enable / disable / key-rotation transitions.
#[derive(Default)]
pub struct Transitions {
    gate: Mutex<()>,
    generation: AtomicU64,
}

impl Transitions {
    /// Acquire the transition gate (first in the lock order). Poison-tolerant.
    pub fn enter(&self) -> MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Current generation. An unlock captures this before verification and
    /// discards its result if it changed by the time it holds the gate.
    pub fn current(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
    /// Invalidate every in-flight unlock. A lock request calls this BEFORE
    /// waiting on the gate.
    pub fn bump(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }
}

/// True when the app lock forbids any DB access. Poisoned runtime counts as
/// locked (fail closed).
pub fn is_locked(state: &AppState) -> bool {
    state.app_lock.lock().map(|r| r.blocks_db()).unwrap_or(true)
}

pub fn check_unlocked(state: &AppState) -> Result<(), String> {
    if is_locked(state) {
        Err(crate::host::host().labels.locked.into())
    } else {
        Ok(())
    }
}

/// Error text for a closed writer: the locked error when locked, else the
/// historical "database not open".
pub fn closed_error(state: &AppState) -> String {
    if is_locked(state) {
        crate::host::host().labels.locked.into()
    } else {
        "database not open".into()
    }
}

/// Record the database path in `AppState::db_path` (a LEAF lock: held only
/// for a string read or write, so it is safe to call while holding `inner`).
/// Lets the lazy pool creation learn the path without the writer mutex. A
/// reader helper can still fall back to the writer, so callers must NOT hold
/// `inner` when they use one.
///
/// Set at startup by the core, refreshed by every writer helper and by the
/// pool warm-up, so it follows `inner.path` (changed only by open and unlock;
/// rekey and compaction reopen at the same path). An empty path is ignored.
pub(crate) fn set_db_path(state: &AppState, path: &str) {
    if path.is_empty() {
        return;
    }
    let same = state
        .db_path
        .read()
        .map(|p| p.as_str() == path)
        .unwrap_or(false);
    if !same {
        *state.db_path.write().unwrap_or_else(|e| e.into_inner()) = path.to_string();
    }
}

/// Database path, never touching the writer mutex. Empty when unknown: the
/// pool is then not created and the read falls back to the writer.
pub(crate) fn db_path_nowait(state: &AppState) -> String {
    state
        .db_path
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// The writer guard, recovering from a panic in an earlier holder: any
/// transaction it left open is rolled back and the poison is cleared.
fn lock_writer(inner: &Mutex<DbInner>) -> MutexGuard<'_, DbInner> {
    inner.lock().unwrap_or_else(|poisoned| {
        let guard = poisoned.into_inner();
        if let Some(conn) = guard.conn.as_ref() {
            if !conn.is_autocommit() {
                if let Err(e) = conn.execute_batch("ROLLBACK") {
                    eprintln!("db_gate rollback after panic failed: {e}");
                }
            }
        }
        inner.clear_poison();
        guard
    })
}

/// Run `f` on the writer connection, refusing when locked.
pub fn with_writer_gated<T>(
    state: &AppState,
    f: impl FnOnce(&Connection) -> Result<T, String>,
) -> Result<T, String> {
    let wait = std::time::Instant::now();
    let guard = lock_writer(&state.inner);
    crate::runtime::timing::record_lock_wait("writer", wait);
    check_unlocked(state)?;
    set_db_path(state, &guard.path);
    let conn = guard.conn.as_ref().ok_or_else(|| closed_error(state))?;
    f(conn)
}

/// `&mut` variant of [`with_writer_gated`].
pub fn with_writer_mut_gated<T>(
    state: &AppState,
    f: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<T, String> {
    let wait = std::time::Instant::now();
    let mut guard = lock_writer(&state.inner);
    crate::runtime::timing::record_lock_wait("writer", wait);
    check_unlocked(state)?;
    set_db_path(state, &guard.path);
    let conn = guard.conn.as_mut().ok_or_else(|| closed_error(state))?;
    f(conn)
}

/// How long a lock waits for checked-out readers to come back before it gives up.
pub(crate) const POOL_CLOSE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Drop the read pool handle and close its connections (app lock), waiting up to
/// [`POOL_CLOSE_WAIT`] for checked-out readers (`ReadPool::close_and_wait`). `Ok` means every
/// connection is closed and the database file released; `Err` means a reader is still out, and the
/// caller must keep the store-wide lock. Callers hold the transition gate and no reader.
pub(crate) fn close_reader_pool(state: &AppState) -> Result<(), DbError> {
    close_reader_pool_within(state, POOL_CLOSE_WAIT)
}

/// [`close_reader_pool`] with an explicit wait (tests use a short one).
pub(crate) fn close_reader_pool_within(
    state: &AppState,
    wait: std::time::Duration,
) -> Result<(), DbError> {
    let pool = state
        .reader
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    match pool {
        Some(pool) => pool.close_and_wait(wait),
        None => Ok(()),
    }
}

/// Handle to the current read pool, creating it when missing (unlocked only),
/// with the pool opener injected. `Ok(None)` means the pool could not be
/// opened: the caller falls back to the writer. The reader slot is never held
/// while a query runs.
fn current_reader_pool_with(
    state: &AppState,
    open: impl FnOnce(&str) -> Option<ReadPool>,
) -> Result<Option<ReadPool>, String> {
    {
        let wait = std::time::Instant::now();
        let guard = state.reader.lock().unwrap_or_else(|e| e.into_inner());
        crate::runtime::timing::record_lock_wait("reader", wait);
        check_unlocked(state)?;
        if let Some(pool) = guard.as_ref() {
            return Ok(Some(pool.clone()));
        }
    }
    // Pool missing. Learn the path WITHOUT waiting on the writer mutex (the
    // caller may already hold it) and with NO reader guard held, then re-lock
    // the reader and re-check everything.
    let db_path = db_path_nowait(state);
    if db_path.is_empty() {
        // Path not known yet: no pool; the caller falls back to the writer.
        return Ok(None);
    }
    let mut guard = state.reader.lock().unwrap_or_else(|e| e.into_inner());
    check_unlocked(state)?;
    if let Some(pool) = guard.as_ref() {
        return Ok(Some(pool.clone()));
    }
    // One creation attempt (never loops). Unlocked/disabled only.
    Ok(open(&db_path).inspect(|pool| *guard = Some(pool.clone())))
}

/// Attempts to obtain a connection when the pool is swapped under us (key
/// rotation). Each retry re-reads the slot, which waits out the rotation.
const POOL_ATTEMPTS: usize = 3;

/// Longest a read waits for a busy pooled reader before using the writer.
pub const READER_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Open the read pool off the main thread (startup warm-up). Same checks as a
/// read: opens nothing while locked, one attempt, never holds a lock across a
/// query. A read that arrives first simply creates the pool itself.
pub fn warm_reader_pool(state: &AppState) {
    warm_with(state, crate::db::open_read_pool);
}

fn warm_with(state: &AppState, open: impl FnOnce(&str) -> Option<ReadPool>) {
    // Only when the writer opened (as the old eager open did); the guard is
    // released before the reader slot is touched (writer-before-reader).
    let writer_open = state
        .inner
        .lock()
        .map(|g| {
            set_db_path(state, &g.path);
            g.conn.is_some()
        })
        .unwrap_or(false);
    if writer_open {
        // Warm-up only: the first read creates the pool itself.
        if let Err(e) = current_reader_pool_with(state, open) {
            eprintln!("reader pool warm-up skipped: {e}");
        }
    }
}

/// Run `f` on a pooled read connection (shared by the command and repo
/// layers). Pool creation and the writer fallback apply only when
/// unlocked/disabled; the lock is re-checked before and after `get`.
pub fn with_reader_gated<T>(
    state: &AppState,
    caller_op: &'static str,
    f: impl FnOnce(&Connection) -> Result<T, String>,
) -> Result<T, String> {
    with_reader_gated_using(state, caller_op, READER_WAIT, crate::db::open_read_pool, f)
}

/// [`with_reader_gated`] with the wait bound and pool opener injected (tests).
fn with_reader_gated_using<T>(
    state: &AppState,
    caller_op: &'static str,
    wait: std::time::Duration,
    open: impl Fn(&str) -> Option<ReadPool>,
    f: impl FnOnce(&Connection) -> Result<T, String>,
) -> Result<T, String> {
    check_unlocked(state)?;
    for _ in 0..POOL_ATTEMPTS {
        let Some(pool) = current_reader_pool_with(state, &open)? else {
            break;
        };
        // Pool exists: wait for a reader (condvar, no other lock held) rather
        // than queue behind the writer. Expiry falls back to the writer.
        match pool.get_timeout(wait) {
            Ok(Some(conn)) => {
                // Lock published after our slot read: never run on it.
                check_unlocked(state)?;
                return f(&conn);
            }
            Ok(None) => break,
            // Closed: the app locked or the key rotated; re-read the slot.
            Err(DbError::ReadPoolClosed) => check_unlocked(state)?,
            // A lazy connection open failed: use the writer.
            Err(_) => break,
        }
    }
    // No pool, open failed, or the bounded wait expired: fall back to the
    // writer (unlocked only; gated again).
    crate::runtime::timing::record_reader_fallback(caller_op);
    with_writer_gated(state, f)
}

#[cfg(test)]
mod tests;
