//! Serialised lock / unlock / enable / disable transitions.
//!
//! Lock order (see `db_gate.rs`): transition gate -> `inner` -> `reader`
//! (pool handle) -> `app_lock` (leaf). Every state change here happens while holding the gate,
//! and connections + runtime state are published together under it.
//!
//! The OS verification prompt (Windows Hello / Touch ID) is the one thing done
//! OUTSIDE the gate: it can take a minute, and holding the gate across it
//! would stall an auto-lock. A generation counter makes that safe: any lock,
//! enable or disable bumps it, and an unlock whose verification started under
//! an older generation discards its result and leaves the newer state alone.
//! Nothing here is held across an `.await`; it all runs in a blocking closure.
//!
//! Engine-split Move 4: the engine half (`complete_unlock`, `cancel_unlock`,
//! `engine_lock`, `apply_enabled`) takes `EngineEnv`, which has no verify and
//! no availability hook, so the engine cannot prompt the user. The shell runs
//! the OS verification (`rightkit_app_lock::flow`) and then calls these through
//! `ui.set_lock` / `ui.set_lock_enabled`.
use rightkit_db::rusqlite::Connection;

use crate::credential_store;
use crate::host::host;
use crate::runtime::services::app_lock::AppLockMirror;
use crate::AppState;
use rightkit_app_lock::{lock_preference_from_read, AppLockRuntime, AppLockStatus, LockPreference};

/// The credential item that says the app lock is on.
fn enabled_key() -> &'static str {
    host().credentials.app_lock_enabled
}

pub fn lock_preference() -> LockPreference {
    lock_preference_from_read(credential_store::read_named_result(enabled_key()))
}

/// Fails closed: an unreadable preference counts as enabled, so nothing treats a denied or timed-out
/// read of the lock item as "no lock".
pub fn is_enabled() -> bool {
    lock_preference().is_enabled()
}

pub fn set_enabled_secret(enabled: bool) -> Result<(), String> {
    if enabled {
        credential_store::write_named(enabled_key(), "1")
    } else {
        credential_store::delete_named(enabled_key())
    }
}

/// A freshly opened writer + best-effort reader.
pub(crate) struct Opened {
    pub conn: Connection,
    pub path: String,
    pub reader: Option<rightkit_db::ReadPool>,
}

/// Side-effect hooks the engine half needs: no OS verification, no
/// availability probe. Those are shell-only.
pub(crate) struct EngineEnv<'a> {
    pub is_enabled: &'a dyn Fn() -> bool,
    pub set_enabled: &'a dyn Fn(bool) -> Result<(), String>,
    pub open: &'a dyn Fn() -> Result<Opened, String>,
    pub mirror: &'a dyn Fn(AppLockMirror),
}

const LOCK_BROKEN: &str = "The app lock is unavailable. Quit and open the app again.";
const DB_BROKEN: &str = "The database is unavailable. Quit and open the app again.";

/// A poisoned app-lock mutex reads as locked: the lock never opens on a broken state.
fn broken_lock() -> AppLockStatus {
    AppLockRuntime::locked(Some(LOCK_BROKEN.into())).status()
}

fn status_of(state: &AppState) -> AppLockStatus {
    state
        .app_lock
        .lock()
        .map_or_else(|_| broken_lock(), |guard| guard.status())
}

fn publish(
    state: &AppState,
    env: &EngineEnv<'_>,
    runtime: AppLockRuntime,
    m: AppLockMirror,
) -> AppLockStatus {
    let (status, m) = match state.app_lock.lock() {
        Ok(mut guard) => {
            *guard = runtime;
            (guard.status(), m)
        }
        Err(_) => (broken_lock(), AppLockMirror::Locked),
    };
    (env.mirror)(m);
    status
}

/// Open the writer + reader if the writer is closed. Caller holds the gate, so
/// two racing unlocks cannot both open.
fn ensure_open(state: &AppState, env: &EngineEnv<'_>) -> Result<(), String> {
    let closed = state
        .inner
        .lock()
        .map_err(|_| DB_BROKEN.to_string())?
        .conn
        .is_none();
    if !closed {
        return Ok(());
    }
    let opened = (env.open)()?;
    // Both guards before either change (writer, then reader): a failure publishes nothing.
    let stale = {
        let mut inner = state.inner.lock().map_err(|_| DB_BROKEN.to_string())?;
        let mut reader = state.reader.lock().map_err(|_| DB_BROKEN.to_string())?;
        inner.conn = Some(opened.conn);
        inner.path = opened.path;
        inner.error = None;
        std::mem::replace(&mut *reader, opened.reader)
    };
    if let Some(stale) = stale {
        stale.close();
    }
    Ok(())
}

/// The shell's verification was canceled. `started` is the generation the
/// shell read before it prompted; a newer transition keeps its own result.
pub(crate) fn cancel_unlock(state: &AppState, env: &EngineEnv<'_>, started: u64) -> AppLockStatus {
    let _gate = state.transitions.enter();
    if state.transitions.current() != started {
        return status_of(state);
    }
    publish(
        state,
        env,
        AppLockRuntime::locked(Some("Verification was canceled.".into())),
        AppLockMirror::Locked,
    )
}

/// The shell verified the user (or the lock is off). Opens the database.
pub(crate) fn complete_unlock(
    state: &AppState,
    env: &EngineEnv<'_>,
    started: u64,
) -> Result<AppLockStatus, String> {
    let status = {
        let _gate = state.transitions.enter();
        if state.transitions.current() != started {
            // A lock / enable / disable overtook this unlock: keep its result.
            return Ok(status_of(state));
        }
        if state.app_lock.is_poisoned() {
            return Err(LOCK_BROKEN.to_string());
        }
        ensure_open(state, env)?;
        if (env.is_enabled)() {
            publish(
                state,
                env,
                AppLockRuntime::unlocked(),
                AppLockMirror::Unlocked,
            )
        } else {
            publish(
                state,
                env,
                AppLockRuntime::disabled(),
                AppLockMirror::Disabled,
            )
        }
    };
    // Gate released and the state published: the startup post-open work
    // (checkpoint, pool warm-up, rebuild/recovery job) found the app locked
    // and skipped itself, so run it now. Spawns its own thread.
    crate::fts_rebuild_job::after_unlock();
    Ok(status)
}

pub(crate) fn engine_lock(state: &AppState, env: &EngineEnv<'_>) -> AppLockStatus {
    // Invalidate in-flight unlocks BEFORE waiting on the gate.
    state.transitions.bump();
    let _gate = state.transitions.enter();
    if !(env.is_enabled)() {
        return publish(
            state,
            env,
            AppLockRuntime::disabled(),
            AppLockMirror::Disabled,
        );
    }
    // Publish "locked" FIRST so every helper that takes a connection lock
    // afterwards sees it and cannot reopen a reader behind our back.
    let status = publish(
        state,
        env,
        AppLockRuntime::locked(None),
        AppLockMirror::Locked,
    );
    {
        // Locking must close the database even after a panic in an earlier holder.
        let mut inner = state.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(conn) = inner.conn.as_ref() {
            crate::db::checkpoint_wal(conn);
        }
        inner.conn = None;
        inner.error = Some(host().labels.locked.into());
    }
    // The connection a panicking holder left behind is gone, so the next unlock may open a new one.
    state.inner.clear_poison();
    // Let go of the store-wide shared lock only when the writer is closed AND every reader came
    // back and closed. A reader still out after the wait keeps its guard (the file is in use):
    // the next unlock finds the guard held for the same path and reuses it.
    match crate::db_gate::close_reader_pool(state) {
        Ok(()) => crate::db::store_lock::release(),
        Err(e) => crate::write_perf_diag(&format!(
            "app lock: a reader is still open ({e}); store lock kept"
        )),
    }
    status
}

/// Apply an enable/disable the shell already verified.
pub(crate) fn apply_enabled(
    state: &AppState,
    env: &EngineEnv<'_>,
    enabled: bool,
) -> Result<AppLockStatus, String> {
    let _gate = state.transitions.enter();
    // Supersede any unlock that is still verifying.
    state.transitions.bump();
    if state.app_lock.is_poisoned() {
        return Err(LOCK_BROKEN.to_string());
    }
    // Make sure the DB is open before declaring unlocked / disabled.
    ensure_open(state, env)?;
    (env.set_enabled)(enabled)?;
    if enabled {
        Ok(publish(
            state,
            env,
            AppLockRuntime::unlocked(),
            AppLockMirror::Unlocked,
        ))
    } else {
        Ok(publish(
            state,
            env,
            AppLockRuntime::disabled(),
            AppLockMirror::Disabled,
        ))
    }
}

#[cfg(test)]
mod tests;
