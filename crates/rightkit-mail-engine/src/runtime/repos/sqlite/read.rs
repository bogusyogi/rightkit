use super::*;

// Reads
//
// L3 (async commands + spawn_blocking reads): the category mistake this lane
// removes is a `std::sync::MutexGuard` held inside an `async fn` window
// command. `std::sync::MutexGuard` is `!Send` — holding one across an
// `.await` point parks the window toolkit's worker thread for the guard's whole scope,
// even when that scope is "just a quick read", because the executor can't
// move the guard (or the future holding it) to another thread when it
// suspends. That's what made a slow lock wait or a slow SQLite query show up
// to the user as the whole app "Not Responding": 33 `state.inner.lock()` /
// `state.reader.lock()` sites were found across 6 command files when this
// lane was written. L2 removed the ones that only needed credentials/guard
// bookkeeping (no real read purpose). This lane (L3) removes the ones doing
// actual inline DB work from synchronous `fn` commands — `list_threads`,
// `list_labels`, `unread_counts`, `archive_progress`, `folder_count`,
// `list_outbox`, `db_health`, `start_download_all`/`cancel_download_all` —
// by converting them to `pub async fn` and routing the DB access through
// `with_reader_async` (this file) or the state-based twin in
// `commands/mod.rs`, both of which run the closure via
// `tokio::task::spawn_blocking` so the guard is acquired AND released
// entirely on a blocking-pool thread, never crossing an `.await`. L7 is left
// to clean up the remaining sync-path holdouts outside the command surface.

pub(crate) struct SqliteMailReadRepo {
    pub(crate) app: StateRef,
}

impl SqliteMailReadRepo {
    pub async fn list_outbox(&self) -> Result<Vec<db::OutboxRow>, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        // `db::list_outbox` is a small scan over the `outbox` table; the
        // reader connection is fine (the table is the local mirror of
        // outbox state, never in the middle of a network fetch).
        let r = with_reader_async(app, OP_LIST_OUTBOX, db::list_outbox).await;
        record(OP_LIST_OUTBOX, started);
        r
    }

    /// Every outbox row, for a drain: [`Self::list_outbox`] is capped for the view.
    pub async fn list_outbox_all(&self) -> Result<Vec<db::OutboxRow>, String> {
        let started = std::time::Instant::now();
        let r = with_reader_async(&self.app, OP_LIST_OUTBOX, db::list_outbox_all).await;
        record(OP_LIST_OUTBOX, started);
        r
    }

    pub fn outbox_rfc822(&self, id: &str) -> Result<String, String> {
        // The reader connection enforces `PRAGMA query_only = ON` — SQLite
        // returns SQLITE_READONLY on writes. The outbox table is one of
        // the tables we explicitly allow; read the row through the writer
        // connection. The call site already holds the writer mutex via
        // `with_writer` semantics.
        let started = std::time::Instant::now();
        let app = &self.app;
        let i = id.to_string();
        let r = with_writer(app, |c| db::outbox_rfc822(c, &i));
        record("outbox_rfc822", started);
        r
    }

    pub fn list_accounts(&self) -> Result<Vec<db::AccountRow>, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let r = with_reader(app, db::list_accounts);
        record("list_accounts", started);
        r
    }

    pub fn pending_ops_due(
        &self,
        account_id: &str,
        max_attempts: i64,
        batch: i64,
    ) -> Result<Vec<db::PendingOpRow>, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let aid = account_id.to_string();
        let r = with_reader(app, |c| db::pending_ops_due(c, &aid, max_attempts, batch));
        record("pending_ops_due", started);
        r
    }

    pub fn read_thread_message_ids(
        &self,
        account_id: &str,
        thread_id: &str,
    ) -> Result<Vec<String>, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let aid = account_id.to_string();
        let tid = thread_id.to_string();
        let r = with_reader(app, |c| db::thread_message_ids(c, &aid, &tid));
        record("read_thread_message_ids", started);
        r
    }

    /// Of a candidate id set, which are already mirrored for this account.
    /// Used by `sync::run_backfill_step` (L7) so the metadata backfill's
    /// "skip what we already have" check no longer reaches into
    /// `state.inner.lock()` directly.
    pub fn existing_message_ids(
        &self,
        account_id: &str,
        ids: &[String],
    ) -> Result<std::collections::HashSet<String>, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let aid = account_id.to_string();
        let ids = ids.to_vec();
        let r = with_reader(app, |c| db::existing_message_ids(c, &aid, &ids));
        record("existing_message_ids", started);
        r
    }
}

/// Run a read closure against the reader companion connection, falling back
/// to the writer connection when the reader is missing. Mirrors the
/// `with_reader` helper in `commands/mod.rs` — kept here as the
/// implementation detail of `SqliteMailReadRepo`. The `with_reader` helper
/// in `commands/mod.rs` continues to serve unconverted handlers.
pub(crate) fn with_reader<T>(
    app: &StateRef,
    f: impl FnOnce(&rightkit_db::rusqlite::Connection) -> Result<T, String>,
) -> Result<T, String> {
    with_reader_named(app, "with_reader", f)
}

/// Same as `with_reader` but names the caller so a reader-unavailable
/// fallback (rate-limited warning via `runtime::timing::record_reader_fallback`)
/// is traceable to the op that degraded.
pub(crate) fn with_reader_named<T>(
    app: &StateRef,
    caller_op: &'static str,
    f: impl FnOnce(&rightkit_db::rusqlite::Connection) -> Result<T, String>,
) -> Result<T, String> {
    // Shared gated implementation (db_gate.rs): locked => locked error;
    // writer-before-reader lock order; reopen only when unlocked.
    crate::db_gate::with_reader_gated(state_of(app), caller_op, f)
}

/// L3's ONE async read helper: runs a reader-connection closure on the
/// blocking pool via `tokio::task::spawn_blocking`, generalizing the pattern
/// `search_threads` already used below. No `std::sync::MutexGuard` (which is
/// `!Send`) ever crosses an `.await` — the guard is acquired and released
/// entirely inside the blocking closure, on a blocking-pool thread, so a slow
/// query or a lock wait behind a writer never parks the window command thread
/// (that parking is what makes the whole app read as "Not Responding").
/// `app` is cloned into the closure since `StateRef` is cheap to clone
/// (internally `Arc`-backed) and the closure must be `'static` for
/// `spawn_blocking`.
pub(crate) async fn with_reader_async<T, F>(
    app: &StateRef,
    caller_op: &'static str,
    f: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&rightkit_db::rusqlite::Connection) -> Result<T, String> + Send + 'static,
{
    let app = app.clone();
    tokio::task::spawn_blocking(move || with_reader_named(&app, caller_op, f))
        .await
        .map_err(|e| format!("{caller_op} join: {e}"))?
}
