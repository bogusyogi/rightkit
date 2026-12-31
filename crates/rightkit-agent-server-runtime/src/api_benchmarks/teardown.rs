//! Teardown of sessions the daemon ends itself.

use crate::api::{lock_recover, now_iso, BenchmarksCtx, LiveSession};
use std::sync::Arc;

/// Interrupt and remove every live in-memory session in `ids`, then
/// best-effort persist a terminal "dormant" status for each — the same
/// shutdown shape `kill_session` uses (see `api_sessions/lifecycle.rs`), so
/// an evicted worker leaves storage in the same state an explicit kill does.
pub(crate) fn terminate_sessions(state: &BenchmarksCtx, ids: &[String]) {
    terminate_sessions_with(state, ids, true);
}

/// The one teardown for sessions the daemon ends itself: stops them in memory, then persists
/// their dormant status. `interrupt` is false when the sessions finished on their own.
pub(crate) fn terminate_sessions_with(state: &BenchmarksCtx, ids: &[String], interrupt: bool) {
    if ids.is_empty() {
        return;
    }
    stop_live_sessions(state, ids, interrupt);
    if let Some(store) = state.storage.clone() {
        let now = now_iso();
        let ids = ids.to_vec();
        tokio::spawn(async move {
            let s = store.lock().await;
            for id in ids {
                if let Err(error) = s.update_session_status(&id, "dormant", &now) {
                    tracing::warn!(session_id = %id, %error, "idle eviction status update failed");
                }
            }
        });
    }
}

/// Removes `ids` from the live map, interrupts them when asked, kills their background shells
/// and clears their pending prompts. An idle session goes through
/// `session_release::put_to_sleep` instead, which never stops one in use.
pub(crate) fn stop_live_sessions(
    state: &BenchmarksCtx,
    ids: &[String],
    interrupt: bool,
) -> Vec<Arc<LiveSession>> {
    let removed: Vec<Arc<LiveSession>> = {
        let mut sessions = lock_recover(&state.sessions, "sessions");
        ids.iter().filter_map(|id| sessions.remove(id)).collect()
    };
    for session in &removed {
        if interrupt {
            if let Some(tx) = &session.interrupt_tx {
                let _ = tx.send(true);
            }
        }
        // The engine ends at its next idle point even when something still holds the session.
        session.mark_removed();
        session.kill_background_shells();
        lock_recover(&session.pending_questions, "session.pending_questions").clear();
        lock_recover(&session.pending_plans, "session.pending_plans").clear();
    }
    removed
}
