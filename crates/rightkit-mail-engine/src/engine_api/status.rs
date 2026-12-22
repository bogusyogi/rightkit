//! Group 12, status reads (engine-split Move 8): the health probes and the sidebar polls that
//! used to read the shell's own database state. In process mode that state is a closed
//! placeholder, so each of these is an engine method now and the commands only forward.
//!
//! * `db.health`, `db.writer_busy`: the Settings database panel and the debounced refresh probe.
//! * `runtime.health`: the database, sync and outbox halves of the runtime health snapshot, read
//!   by `runtime::state_health` over the core's state, with the sync and outbox service rows.
//!   The webview, OAuth and app-lock service halves are the shell's and stay in the command.
//! * `archive.progress`, `archive.start_download_all`, `archive.cancel_download_all`,
//!   `archive.folder_count`: the download-all archive controls and the folder badge count.
//! * `sync.set_focus`: the shell says whether its window is focused, which sets the poll pace.
//!
//! Every handler keeps the command's gate: a locked app answers with the locked text (health
//! methods report it instead of failing, as before). UI-free.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::db;
use crate::runtime::service::RuntimeService;
use crate::runtime::services::outbox;
use crate::runtime::services::sync::SyncService;
use crate::runtime::state_health;

pub(crate) const DB_HEALTH: &str = "db.health";
pub(crate) const WRITER_BUSY: &str = "db.writer_busy";
pub(crate) const RUNTIME_HEALTH: &str = "runtime.health";
pub(crate) const ARCHIVE_PROGRESS: &str = "archive.progress";
pub(crate) const START_DOWNLOAD_ALL: &str = "archive.start_download_all";
pub(crate) const CANCEL_DOWNLOAD_ALL: &str = "archive.cancel_download_all";
pub(crate) const FOLDER_COUNT: &str = "archive.folder_count";
pub(crate) const SET_SYNC_FOCUS: &str = "sync.set_focus";

/// Register every method of this group. One line in `method_table` calls it.
pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let methods: [(&'static str, Handler); 8] = [
        (DB_HEALTH, db_health as Handler),
        (WRITER_BUSY, writer_busy as Handler),
        (RUNTIME_HEALTH, runtime_health as Handler),
        (ARCHIVE_PROGRESS, archive_progress as Handler),
        (START_DOWNLOAD_ALL, start_download_all as Handler),
        (CANCEL_DOWNLOAD_ALL, cancel_download_all as Handler),
        (FOLDER_COUNT, folder_count as Handler),
        (SET_SYNC_FOCUS, set_sync_focus as Handler),
    ];
    super::register_methods(table, methods);
}

#[derive(Deserialize)]
struct SyncFocus {
    focused: bool,
}

/// Touches no database, so it answers while locked.
fn set_sync_focus(_ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: SyncFocus = parse(SET_SYNC_FOCUS, params)?;
    if let Some(sync) = SyncService::installed() {
        sync.set_focused(p.focused);
    }
    Ok(Value::Null)
}

#[derive(Debug, Serialize)]
pub struct DbHealth {
    pub ok: bool,
    pub encrypted: bool,
    pub db_path: String,
    pub tables: i64,
    pub account_count: i64,
    pub error: Option<String>,
}

fn locked_health() -> DbHealth {
    DbHealth {
        ok: false,
        encrypted: false,
        db_path: String::new(),
        tables: 0,
        account_count: 0,
        error: Some(crate::host::host().labels.locked.into()),
    }
}

/// Never waits on the WRITER mutex: `path`/`error`/open-state come from a
/// non-blocking `try_lock` on `state.inner`. If the writer is busy (a sync
/// apply/checkpoint holds it) the DB is by definition open, so the path comes
/// from the READER connection instead and `error` is `None`. The table/account
/// counts run against the READER.
fn db_health(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(Ok::<_, String>(health_report(ctx)))
}

fn health_report(ctx: &EngineCtx) -> DbHealth {
    let state = ctx.state();
    if crate::db_gate::is_locked(state) {
        return locked_health();
    }
    let snapshot = match state.inner.try_lock() {
        Ok(guard) => Some((
            guard.path.clone(),
            guard.error.clone(),
            guard.conn.is_some(),
        )),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => {
            let guard = poisoned.into_inner();
            Some((
                guard.path.clone(),
                guard.error.clone(),
                guard.conn.is_some(),
            ))
        }
        Err(std::sync::TryLockError::WouldBlock) => None,
    };
    let (mut path, error, has_conn) = snapshot.unwrap_or((String::new(), None, true));
    if !has_conn {
        return DbHealth {
            ok: false,
            encrypted: false,
            db_path: path,
            tables: 0,
            account_count: 0,
            error,
        };
    }
    let counts = ctx.read("db_health", |conn| {
        let tables = db::count_tables(conn)?;
        let account_count = db::count_accounts(conn)?;
        let reader_path = conn.path().map(str::to_owned).unwrap_or_default();
        Ok::<(i64, i64, String), String>((tables, account_count, reader_path))
    });
    match counts {
        Ok((tables, account_count, reader_path)) => {
            if path.is_empty() {
                path = reader_path;
            }
            DbHealth {
                ok: true,
                encrypted: true,
                db_path: path,
                tables,
                account_count,
                error,
            }
        }
        Err(e) => DbHealth {
            ok: false,
            encrypted: false,
            db_path: path,
            tables: 0,
            account_count: 0,
            error: Some(e),
        },
    }
}

/// L13: cheap, immediate probe for "is the writer connection busy right now" — a `try_lock` on
/// `state.inner`, no waiting. True when the writer mutex is held by someone else (busy) or the
/// DB isn't open; false when it's free. Never blocks.
fn writer_busy(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let busy = match ctx.state().inner.try_lock() {
        Ok(guard) => guard.conn.is_none(),
        Err(_) => true,
    };
    finish(Ok::<_, String>(busy))
}

/// The database, sync and outbox parts of the runtime health snapshot. The live sync cadence
/// and the service rows come from the services this process installed (the core installs them at
/// start-up).
fn runtime_health(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let state = ctx.state();
    let sync = SyncService::installed();
    let cadence = sync
        .as_ref()
        .map(|svc| svc.cadence_mode())
        .unwrap_or("focused");
    let services: Vec<_> = sync
        .map(|svc| svc.health_snapshot())
        .into_iter()
        .chain(outbox::installed().map(|svc| svc.health_snapshot()))
        .collect();
    finish(Ok::<_, String>(json!({
        "db": state_health::db_health(state),
        "sync": state_health::sync_state(state, cadence),
        "outbox": state_health::outbox_depth(state),
        "services": services,
    })))
}

#[derive(Deserialize)]
struct AccountParams {
    account_id: String,
}

/// Download-all archive progress for an account. `total` = messages mirrored, `with_body` =
/// those whose full body is stored locally, `active` = a download-all is running,
/// `full_archive` = the whole mailbox is local.
#[derive(Serialize)]
pub struct ArchiveProgress {
    pub total: i64,
    pub with_body: i64,
    pub active: bool,
    pub full_archive: bool,
}

fn archive_progress(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AccountParams = parse(ARCHIVE_PROGRESS, params)?;
    finish(ctx.read("archive_progress", |c| {
        let (total, with_body) = db::archive_counts(c, &p.account_id)?;
        let active = db::get_setting(c, &format!("download_all_active:{}", p.account_id))?
            .map(|v| v == "1")
            .unwrap_or(false);
        let full_archive = db::get_setting(c, &format!("full_archive:{}", p.account_id))?
            .map(|v| v == "1")
            .unwrap_or(false);
        Ok(ArchiveProgress {
            total,
            with_body,
            active,
            full_archive,
        })
    }))
}

/// Start (or resume) the background "Download all mail" archive for an account. The paced,
/// resumable fetch runs in the sync loop (`run_download_all_step`); this is a settings write.
fn start_download_all(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AccountParams = parse(START_DOWNLOAD_ALL, params)?;
    finish(ctx.write(|c| db::set_setting(c, &format!("download_all_active:{}", p.account_id), "1")))
}

/// Cancel an in-progress download-all (the cursor is kept so it can resume).
fn cancel_download_all(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AccountParams = parse(CANCEL_DOWNLOAD_ALL, params)?;
    finish(ctx.write(|c| db::set_setting(c, &format!("download_all_active:{}", p.account_id), "0")))
}

#[derive(Deserialize)]
struct FolderCount {
    label: String,
    account_id: Option<String>,
}

/// Count of threads carrying a label (sidebar folder badges, e.g. DRAFT), scoped to
/// `account_id` when given so the badge matches the folder view.
fn folder_count(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: FolderCount = parse(FOLDER_COUNT, params)?;
    finish(ctx.read("folder_count", |c| {
        db::count_threads_with_label(c, p.account_id.as_deref(), &p.label)
    }))
}
