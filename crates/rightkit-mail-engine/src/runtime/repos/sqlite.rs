mod read;
pub(crate) use read::*;
mod auxiliary;
pub(crate) use auxiliary::*;
mod lock_holdouts;
// SQLite runtime repository. Repository reads and writes go through
// `SqliteRepos`; `runtime::state_health` locks the writer and reader itself
// for its health reads.
//
// All repository operations are timed through `runtime::timing::record` and
// logged when sampled or above the slow-path threshold.

use std::sync::Arc;

use crate::db;
use crate::engine_api::StateRef;
use crate::gmail::{FetchedMessage, SyncWork};
use crate::runtime::timing::record;

use crate::AppState;

const OP_LIST_OUTBOX: &str = "list_outbox";
const OP_APPLY_SYNC_WORK: &str = "apply_sync_work";
const OP_APPLY_SEARCH_MESSAGES: &str = "apply_search_messages";
const OP_OUTBOX_BEGIN_SEND: &str = "outbox_begin_send";
const OP_OUTBOX_UPDATE_STATUS: &str = "outbox_update_status";
const OP_PENDING_OPS_REMOVE: &str = "pending_ops_remove";
const OP_PENDING_OPS_BUMP_ATTEMPT: &str = "pending_ops_bump_attempt";
const OP_SET_ACCOUNT_ERROR: &str = "set_account_error";
const OP_CHECKPOINT_WAL: &str = "checkpoint_wal";
const OP_CHECKPOINT_WAL_IF_LARGE: &str = "checkpoint_wal_if_large";
use crate::engine_api::AUTO_CHECKPOINT_WAL_THRESHOLD_BYTES;
const OP_GET_SETTING: &str = "get_setting";
const OP_SET_SETTING: &str = "set_setting";
const OP_GET_HISTORY_ID: &str = "get_history_id";
const OP_TRY_ACQUIRE_LEASE: &str = "try_acquire_sync_lease";
const OP_RELEASE_LEASE: &str = "release_sync_lease";
const OP_PURGE_EXPIRED_SNOOZES: &str = "purge_expired_snoozes";
const OP_AUDIT: &str = "audit";
const OP_CACHE_CONTACTS_AND_STAMP: &str = "cache_contacts_and_stamp";

// ─── Construction ──────────────────────────────────────────────────────────

/// Bundle of concrete SQLite repositories built once at host construction.
/// The subrepos keep read/write/settings responsibilities visible without
/// paying for one-implementation traits.
#[derive(Clone)]
pub struct SqliteRepos {
    pub(crate) read: Arc<SqliteMailReadRepo>,
    pub(crate) write: Arc<SqliteMailWriteRepo>,
    pub(crate) settings: Arc<SqliteSettingsRepo>,
    pub(crate) service_state: Arc<SqliteServiceStateRepo>,
    pub(crate) credentials: Arc<KeychainCredentialRepo>,
}

pub fn build_repos(app: StateRef) -> SqliteRepos {
    SqliteRepos {
        read: Arc::new(SqliteMailReadRepo { app: app.clone() }),
        write: Arc::new(SqliteMailWriteRepo { app: app.clone() }),
        settings: Arc::new(SqliteSettingsRepo { app: app.clone() }),
        service_state: Arc::new(SqliteServiceStateRepo { app: app.clone() }),
        credentials: Arc::new(KeychainCredentialRepo),
    }
}

fn state_of(app: &StateRef) -> &AppState {
    app.app_state()
}

// Writes

pub(crate) struct SqliteMailWriteRepo {
    app: StateRef,
}

impl SqliteMailWriteRepo {
    pub fn apply_sync_work(&self, account_id: &str, work: SyncWork) -> Result<usize, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let aid = account_id.to_string();
        let r = with_writer(app, |c| crate::sync::apply_sync_work(c, &aid, work));
        if r.is_ok() {
            self.checkpoint_wal_if_large();
        }
        record(OP_APPLY_SYNC_WORK, started);
        r
    }

    /// Incremental variant of `apply_messages`: upserts the batch, then rebuilds
    /// threads/thread_labels/FTS ONLY for the touched threads/messages instead of
    /// the whole account. Use this on interactive/hot paths (L1) — reserve
    /// `apply_messages` (full account rebuild) for the legitimate full-rebuild
    /// callers (download-all completion, full-sync/expired-cursor).
    pub fn apply_search_messages(
        &self,
        account_id: &str,
        msgs: &[FetchedMessage],
    ) -> Result<usize, String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let aid = account_id.to_string();
        let r = with_writer(app, |c| db::apply_search_messages(c, &aid, msgs));
        if r.is_ok() {
            self.checkpoint_wal_if_large();
        }
        record(OP_APPLY_SEARCH_MESSAGES, started);
        r
    }

    pub fn outbox_begin_send(&self, id: &str) -> Result<(), String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let i = id.to_string();
        let r = with_writer(app, |c| db::outbox_begin_send(c, &i));
        record(OP_OUTBOX_BEGIN_SEND, started);
        r
    }

    pub fn outbox_update_status(
        &self,
        id: &str,
        status: &str,
        last_error: Option<&str>,
    ) -> Result<(), String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let i = id.to_string();
        let s = status.to_string();
        let le = last_error.map(str::to_string);
        let r = with_writer(app, |c| db::outbox_update_status(c, &i, &s, le.as_deref()));
        record(OP_OUTBOX_UPDATE_STATUS, started);
        r
    }

    pub fn pending_ops_remove(&self, id: &str) -> Result<(), String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let i = id.to_string();
        let r = with_writer(app, |c| db::pending_ops_remove(c, &i));
        record(OP_PENDING_OPS_REMOVE, started);
        r
    }

    pub fn pending_ops_bump_attempt(&self, id: &str) -> Result<(), String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let i = id.to_string();
        let r = with_writer(app, |c| db::pending_ops_bump_attempt(c, &i));
        record(OP_PENDING_OPS_BUMP_ATTEMPT, started);
        r
    }

    pub fn set_account_error(&self, account_id: &str, err: Option<&str>) -> Result<(), String> {
        let started = std::time::Instant::now();
        let app = &self.app;
        let aid = account_id.to_string();
        let e = err.map(str::to_string);
        let r = with_writer(app, |c| db::set_account_error(c, &aid, e.as_deref()));
        record(OP_SET_ACCOUNT_ERROR, started);
        r
    }

    pub fn checkpoint_wal(&self) {
        // Pass-boundary checkpoint: a background PASSIVE on its own
        // connection, never under the writer mutex (see `wal_checkpoint`).
        // TRUNCATE remains at open, app lock and quit only.
        let started = std::time::Instant::now();
        crate::engine_api::request_checkpoint(0);
        record(OP_CHECKPOINT_WAL, started);
    }

    /// Size-gated automatic post-write checkpoint (L4). Asks the background
    /// checkpoint job to run `wal_checkpoint(PASSIVE)` if the `-wal` sidecar
    /// exceeds `AUTO_CHECKPOINT_WAL_THRESHOLD_BYTES`; this never takes the
    /// writer lock. PASSIVE never waits on an active reader, but it also never
    /// shrinks the sidecar, so above the threshold this is requested on every
    /// write until a TRUNCATE (open, app lock, quit) resets it.
    /// `journal_size_limit` (64 MiB) is the backstop.
    fn checkpoint_wal_if_large(&self) {
        let started = std::time::Instant::now();
        // Size gate is evaluated by the background job; no writer lock here.
        crate::engine_api::request_checkpoint(AUTO_CHECKPOINT_WAL_THRESHOLD_BYTES);
        record(OP_CHECKPOINT_WAL_IF_LARGE, started);
    }

    // L7 lock-holdout methods (`purge_expired_snoozes`, `audit`,
    // `cache_contacts_and_stamp`) live in
    // `sqlite/lock_holdouts.rs` to keep this file under the module line cap.
}

/// Run a write closure against the writer connection. The writer mutex is
/// the ONLY serialization point for write operations today; the repo layer
/// inherits that. Future readers will go to a connection pool.
fn with_writer<T>(
    app: &StateRef,
    f: impl FnOnce(&rightkit_db::rusqlite::Connection) -> Result<T, String>,
) -> Result<T, String> {
    crate::db_gate::with_writer_gated(state_of(app), f)
}

// `with_writer_mut` (the `&mut Connection` counterpart to `with_writer`) now
// lives in `sqlite/lock_holdouts.rs` alongside its only callers.

// Settings

pub(crate) struct SqliteSettingsRepo {
    app: StateRef,
}
