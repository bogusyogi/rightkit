//! Group 17, quit (engine-split Move 8): `ui.prepare_quit`. What `finish_quit` did against the
//! shell's own database before the app exits, now an engine method: the database is the core's in
//! process mode, so the outbox drain and the quit checkpoint have to run there. The shell then
//! ends the core with `shell_mode::shutdown` (`ui.shutdown`, then a bounded wait).
//!
//! Order matches the old command: drain the outbox first (a send that is due goes out before the
//! window closes), then checkpoint the WAL, refresh the planner statistics and write the audit
//! row under the writer lock. Both halves are best-effort: a failed drain or a closed (locked)
//! database never blocks quitting. UI-free.

use std::collections::HashMap;

use serde_json::Value;

use super::{finish, EngineCtx, EngineError, Handler};
use crate::db;

pub(crate) const PREPARE_QUIT: &str = "ui.prepare_quit";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    super::register_methods(table, [(PREPARE_QUIT, prepare_quit as Handler)]);
}

/// Drain the outbox, then checkpoint, refresh planner stats and audit the quit.
fn prepare_quit(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let state = ctx.state_provider();
    if let Err(e) = super::run_blocking(crate::sync::drain_outbox_before_quit(&state)) {
        crate::write_perf_diag(&format!("quit outbox drain skipped: {e}"));
    }
    quit_checkpoint(ctx);
    finish(Ok::<_, String>(true))
}

/// Quit-time checkpoint + planner refresh + audit under the writer lock. A closed database
/// (locked app) has nothing to do.
fn quit_checkpoint(ctx: &EngineCtx) {
    if let Ok(guard) = ctx.state().inner.lock() {
        if let Some(conn) = guard.conn.as_ref() {
            db::checkpoint_wal(conn);
            // L9: refresh planner stats next to the quit checkpoint so the next launch starts
            // with up-to-date query plans (covers any ANALYZE gap since the last download-all
            // or migration).
            db::pragma_optimize(conn);
            // Nothing in the mailbox changes here, and quitting must not fail.
            if let Err(e) = db::audit(conn, "app", None, "quit") {
                crate::write_perf_diag(&format!("quit audit_failed reason={e}"));
            }
        }
    };
}
