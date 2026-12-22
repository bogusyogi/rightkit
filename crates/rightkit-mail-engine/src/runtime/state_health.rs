//! The database, sync and outbox halves of the runtime health snapshot, read from the
//! database state alone. `runtime/bridge.rs` (the shell) wraps these over the app
//! handle for the in-process engine; the `runtime.health` engine method (`engine_api/status.rs`)
//! calls them in the core, which owns the database in process mode. UI-free.

use crate::runtime::health::{DbHealth, OutboxHealth, SubsystemStatus, SyncHealth};
use crate::AppState;

/// Health reason when an earlier holder of the writer panicked.
const WRITER_INTERRUPTED: &str = "The database writer was interrupted by an internal error.";

/// An `OutboxHealth` by counting rows in the `outbox` table with a brief lock on the writer.
/// Returns `unwired` counts when the DB is locked or absent.
pub fn outbox_depth(state: &AppState) -> OutboxHealth {
    let Ok(guard) = state.inner.lock() else {
        return OutboxHealth {
            status: SubsystemStatus::Unwired,
            reason: Some(WRITER_INTERRUPTED.into()),
            pending: 0,
            queued: 0,
            retryable_failed: 0,
            stuck: 0,
        };
    };
    let Some(conn) = guard.conn.as_ref() else {
        return OutboxHealth {
            status: SubsystemStatus::Unwired,
            reason: Some("DB is closed (locked or not yet open).".into()),
            pending: 0,
            queued: 0,
            retryable_failed: 0,
            stuck: 0,
        };
    };
    let mut reason = None;
    let pending = or_note(
        crate::db::list_outbox(conn).map(|v| v.len() as i64),
        &mut reason,
    );
    let queued = or_note(crate::db::count_outbox_status(conn, "queued"), &mut reason);
    let failed = or_note(crate::db::count_outbox_status(conn, "failed"), &mut reason);
    // `MAX_SEND_ATTEMPTS` lives in db.rs; the cap is the "stuck" threshold.
    let stuck = or_note(
        crate::db::count_outbox_stuck(conn, crate::db::MAX_SEND_ATTEMPTS),
        &mut reason,
    );
    OutboxHealth {
        status: status_for(&reason, true),
        reason,
        pending,
        queued,
        retryable_failed: failed.saturating_sub(stuck),
        stuck,
    }
}

/// A failed query reads as zero/none, and the first failure is named in `reason`.
fn or_note<T: Default, E: std::fmt::Display>(
    result: Result<T, E>,
    reason: &mut Option<String>,
) -> T {
    result.unwrap_or_else(|e| {
        reason.get_or_insert_with(|| format!("health query failed: {e}"));
        T::default()
    })
}

/// `Running` only when the subsystem is active and every query answered.
fn status_for(reason: &Option<String>, active: bool) -> SubsystemStatus {
    if active && reason.is_none() {
        SubsystemStatus::Running
    } else {
        SubsystemStatus::Idle
    }
}

/// The latest per-account error from `accounts.error`; the lease owner and age come from
/// `sync_state`. `cadence_mode` is the live burst counter the scheduler acts on (the caller
/// reads it from its `SyncService`).
pub fn sync_state(state: &AppState, cadence_mode: &'static str) -> SyncHealth {
    let Ok(guard) = state.inner.lock() else {
        let mut health = crate::runtime::host::RuntimeHost::sync_health_unwired();
        health.reason = Some(WRITER_INTERRUPTED.into());
        return health;
    };
    let Some(conn) = guard.conn.as_ref() else {
        return crate::runtime::host::RuntimeHost::sync_health_unwired();
    };
    sync_from(conn, cadence_mode)
}

fn sync_from(conn: &rightkit_db::rusqlite::Connection, cadence_mode: &'static str) -> SyncHealth {
    let mut reason = None;
    let owner = or_note(crate::db::current_sync_lease_owner(conn), &mut reason);
    let age = or_note(crate::db::current_sync_lease_age_ms(conn), &mut reason);
    let last_error = or_note(crate::db::last_account_error_summary(conn), &mut reason);
    SyncHealth {
        status: status_for(&reason, owner.is_some()),
        reason,
        cadence_mode,
        current_lease_owner: owner,
        lease_age_ms: age,
        last_account_error: last_error,
    }
}

/// `db_path` from the `AppState`, as a `DbHealth` that reports live open/closed state while
/// repo-owned timing/checkpoint details remain absent.
pub fn db_health(state: &AppState) -> DbHealth {
    // Locked: report it without touching either connection.
    if crate::db_gate::is_locked(state) {
        return DbHealth {
            status: SubsystemStatus::Idle,
            reason: Some(crate::host::host().labels.locked.into()),
            db_path: String::new(),
            reader_available: false,
            last_checkpoint_ms: None,
        };
    }
    // Lock order: writer (`inner`) before reader.
    let Ok(guard) = state.inner.lock() else {
        return DbHealth {
            status: SubsystemStatus::Idle,
            reason: Some(WRITER_INTERRUPTED.into()),
            db_path: String::new(),
            reader_available: false,
            last_checkpoint_ms: None,
        };
    };
    let path = guard.path.clone();
    let open = guard.conn.is_some();
    let reader_available = state.reader.lock().map(|r| r.is_some()).unwrap_or(false);
    drop(guard);
    if open {
        DbHealth {
            status: SubsystemStatus::Running,
            reason: None,
            db_path: path,
            reader_available,
            last_checkpoint_ms: None,
        }
    } else {
        DbHealth {
            status: SubsystemStatus::Idle,
            reason: Some("DB not open (locked or not yet initialized).".into()),
            db_path: path,
            reader_available,
            last_checkpoint_ms: None,
        }
    }
}
