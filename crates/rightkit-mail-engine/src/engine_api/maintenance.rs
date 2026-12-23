//! Group 9, maintenance: semantic-search control, database compaction and key
//! rotation. Each moved from `commands/semantic.rs`, `commands/compaction.rs`
//! and `commands/settings/mail_prefs.rs` with the same gate, lock order and
//! error strings. Handlers are synchronous and run on the blocking pool.
//!
//! Not here: the index jobs themselves. The handlers ask for the semantic index
//! after enabling and after an install, and start the full-text rebuild after a
//! compaction that registered one. `install_semantic_model` publishes its
//! progress through the event hub (`SemanticModelInstallProgress`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{finish, parse, EngineCtx, EngineError, Handler};
use crate::db::semantic::status::{self, AccountProgress, JobReport, SemanticState};
use crate::db::semantic::{self, embedder::Embedder, model_install};
use crate::runtime::events::{EventSink, RuntimeEvent};
use crate::{db, db_compaction};

pub(crate) const SEMANTIC_STATUS: &str = "maintenance.semantic_status";
pub(crate) const SET_SEMANTIC_ENABLED: &str = "maintenance.set_semantic_enabled";
pub(crate) const SEMANTIC_INDEX_PROGRESS: &str = "maintenance.semantic_index_progress";
pub(crate) const REINDEX_SEMANTIC: &str = "maintenance.reindex_semantic";
pub(crate) const SEMANTIC_SEARCH: &str = "maintenance.semantic_search";
pub(crate) const SEMANTIC_MODEL_STATUS: &str = "maintenance.semantic_model_status";
pub(crate) const COMPACTION_STATUS: &str = "maintenance.compaction_status";
pub(crate) const COMPACT_DATABASE: &str = "maintenance.compact_database";
/// Named `ui.rotate_key` by the engine-split plan (Move 4): rotation is one of
/// the lock-and-key methods, run entirely engine-side.
pub const ROTATE_DB_KEY: &str = "ui.rotate_key";
pub(crate) const INSTALL_SEMANTIC_MODEL: &str = "maintenance.install_semantic_model";
pub(crate) const SEMANTIC_INDEX_STATUS: &str = "maintenance.semantic_index_status";

/// Why enabling is refused without Pro (also the text the Settings page shows).
fn pro_required() -> String {
    crate::host::host().labels.pro_required.to_string()
}

/// Longest a key rotation waits for in-flight reads to finish before it
/// refuses with a "busy" error.
const REKEY_READER_DRAIN: Duration = Duration::from_secs(10);

pub(super) fn register(table: &mut HashMap<&'static str, Handler>) {
    let handlers: [(&'static str, Handler); 11] = [
        (SEMANTIC_STATUS, semantic_status),
        (SET_SEMANTIC_ENABLED, set_semantic_enabled),
        (SEMANTIC_INDEX_PROGRESS, semantic_index_progress),
        (REINDEX_SEMANTIC, reindex_semantic),
        (SEMANTIC_SEARCH, semantic_search),
        (SEMANTIC_MODEL_STATUS, semantic_model_status),
        (COMPACTION_STATUS, compaction_status),
        (COMPACT_DATABASE, compact_database),
        (ROTATE_DB_KEY, rotate_db_key),
        (INSTALL_SEMANTIC_MODEL, install_semantic_model),
        (SEMANTIC_INDEX_STATUS, semantic_index_status),
    ];
    super::register_methods(table, handlers);
}

/// The licence check. Tests never call this (it reads the device credential
/// store); they drive the `_with` functions with an explicit answer.
fn pro() -> bool {
    crate::pro_gate::is_pro()
}

/// The bundled-resource folder, or `None` when the shell could not find it.
fn resource_base(ctx: &EngineCtx) -> Option<&Path> {
    let dir = ctx.resource_dir();
    (!dir.as_os_str().is_empty()).then_some(dir)
}

// --- Semantic search ---------------------------------------------------------

/// Everything the Settings panel / search-surface toggle needs in one call.
#[derive(Serialize)]
pub(crate) struct SemanticStatus {
    /// Pro entitlement is active on this device.
    pub pro: bool,
    /// User-facing on/off (only meaningful when `pro` is true; always false
    /// otherwise, the free-tier upsell state).
    pub enabled: bool,
    pub embed_model_id: String,
}

fn semantic_status(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(status_with(ctx, pro()))
}

/// `(enabled, model_id)`. The store's readers turn a failed settings query into
/// "off" and the default model, so both rows are read here first to surface it.
fn semantic_settings(c: &rightkit_db::rusqlite::Connection) -> Result<(bool, String), String> {
    db::get_setting(c, semantic::SETTING_ENABLED)?;
    db::get_setting(c, semantic::SETTING_MODEL_ID)?;
    Ok((semantic::is_enabled(c), semantic::configured_model_id(c)))
}

pub(crate) fn status_with(ctx: &EngineCtx, pro: bool) -> Result<SemanticStatus, String> {
    ctx.read("semantic_status", |c| {
        let (enabled, embed_model_id) = semantic_settings(c)?;
        Ok(SemanticStatus {
            pro,
            enabled: pro && enabled,
            embed_model_id,
        })
    })
}

#[derive(Deserialize)]
struct SetEnabled {
    enabled: bool,
}

/// Persist the switch (`semantic_enabled`). Refuses to enable without Pro;
/// turning it off always works. Enabling starts the index job on success.
fn set_semantic_enabled(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: SetEnabled = parse(SET_SEMANTIC_ENABLED, params)?;
    let done = set_enabled_with(ctx, pro(), p.enabled);
    if done.is_ok() && p.enabled {
        super::start_semantic_index();
    }
    finish(done)
}

pub(crate) fn set_enabled_with(ctx: &EngineCtx, pro: bool, enabled: bool) -> Result<(), String> {
    if enabled && !pro {
        return Err(pro_required());
    }
    ctx.write(|c| semantic::set_enabled(c, enabled))
}

#[derive(Deserialize)]
struct AccountRef {
    account_id: String,
}

fn semantic_index_progress(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AccountRef = parse(SEMANTIC_INDEX_PROGRESS, params)?;
    finish(ctx.read("semantic_index_progress", |c| {
        semantic::index::index_progress(c, &p.account_id)
    }))
}

/// Force a full reindex for an account: clears vectors and progress; the
/// background job picks the account up on its next pass.
fn reindex_semantic(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: AccountRef = parse(REINDEX_SEMANTIC, params)?;
    finish(reindex_with(ctx, pro(), &p.account_id))
}

pub(crate) fn reindex_with(ctx: &EngineCtx, pro: bool, account_id: &str) -> Result<(), String> {
    if !pro {
        return Err(pro_required());
    }
    ctx.write(|c| semantic::storage::reset_index_for_account(c, account_id))
}

#[derive(Deserialize)]
pub(crate) struct SearchParams {
    pub query: String,
    pub account_id: Option<String>,
    pub label: Option<String>,
    pub category: Option<String>,
}

/// Hybrid semantic search. Free tier or disabled gives an empty result, never
/// a partial answer, so the UI shows the Pro upsell instead of stale rows.
fn semantic_search(ctx: &EngineCtx, params: Value) -> Result<Value, EngineError> {
    let p: SearchParams = parse(SEMANTIC_SEARCH, params)?;
    finish(search_with(ctx, pro(), &p))
}

pub(crate) fn search_with(
    ctx: &EngineCtx,
    pro: bool,
    p: &SearchParams,
) -> Result<Vec<db::ThreadRow>, String> {
    if !pro {
        return Ok(Vec::new());
    }
    let (enabled, model_id) = ctx.read("semantic_search_settings", semantic_settings)?;
    if !enabled {
        return Ok(Vec::new());
    }
    // Model load and the query embedding need no database: both run before any
    // reader is taken, so the model run never holds a connection.
    let embedder = semantic::shared_embedder(resource_base(ctx), &model_id)?;
    let Some(query_vec) = semantic::query::embed_query_vec(&p.query, embedder.as_ref())? else {
        return Ok(Vec::new());
    };
    let index_key = embedder.index_key();
    ctx.read("semantic_search", |c| {
        semantic::query::hybrid_search_with_vec(
            c,
            &p.query,
            p.account_id.as_deref(),
            p.label.as_deref(),
            p.category.as_deref(),
            &query_vec,
            &index_key,
        )
    })
}

/// [`model_install::Availability`] and whether an automatic download should wait.
#[derive(Serialize)]
struct SemanticModelStatus {
    #[serde(flatten)]
    model: model_install::Availability,
    /// The connection is metered. Asked only while the model is missing; the install itself does not
    /// look at it, so a download the user asks for always runs.
    metered: bool,
}

/// Model and ONNX Runtime availability for the Settings panel and the app's automatic download.
fn semantic_model_status(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let model = model_install::availability(
        &model_install::default_store(),
        semantic::DEFAULT_MODEL_ID,
        resource_base(ctx),
    );
    let metered = !model.installed && model_install::metered();
    finish(Ok(SemanticModelStatus { model, metered }))
}

// --- Compaction --------------------------------------------------------------

/// Whether compaction would run now, and if not why not.
fn compaction_status(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(db_compaction::status_blocking(ctx.state()))
}

/// Compact the database file. Holds the writer for the duration. The full-text
/// rebuild job is started here, in the process that owns the database, whatever
/// the result: compaction can fail after its rowid repair registered a rebuild,
/// and the job exits at once when there is nothing to do.
fn compact_database(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let report = db_compaction::compact_blocking(ctx.state());
    crate::fts_rebuild_job::start();
    finish(report)
}

// --- Key rotation ------------------------------------------------------------

fn rotate_db_key(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    finish(rotate_db_key_blocking(ctx.state()))
}

/// Rotate the SQLCipher key. `db::rekey` closes the writer, changes the key and opens the database
/// again. While the previous version's database is still in its folder, which needs the key it was
/// written with, that key is kept and a change that would lose it is refused.
pub(crate) fn rotate_db_key_blocking(state: &crate::AppState) -> Result<(), String> {
    let old_copy = crate::data_move::previous_database_left()?;
    let options = db::RekeyOptions {
        retain_previous: old_copy,
        drop_retained: !old_copy,
    };
    rotate_db_key_with(
        state,
        REKEY_READER_DRAIN,
        |writer, path| db::rekey(writer, path, options),
        db::open_read_pool,
    )
}

/// Lock order: transition gate -> writer -> reader slot. The read pool is
/// taken out of its slot and closed BEFORE the key change (its connections
/// hold the old key); we wait (bounded) for checked-out readers to return and
/// close. The writer and reader-slot locks stay held for the whole rotation,
/// so other reads WAIT and then use the new pool; none ever runs on the old
/// key. If readers do not drain in time the rotation is refused (busy), the
/// key is untouched and a fresh pool is created. After the change, or its
/// failure, a new pool opens with the key that opened the database.
pub(crate) fn rotate_db_key_with(
    state: &crate::AppState,
    drain: Duration,
    rekey: impl FnOnce(
        &mut Option<rightkit_db::rusqlite::Connection>,
        &Path,
    ) -> Result<Option<String>, String>,
    reopen: impl FnOnce(&str) -> Option<rightkit_db::ReadPool>,
) -> Result<(), String> {
    let _gate = state.transitions.enter();
    crate::db_gate::check_unlocked(state)?;
    let mut writer = state
        .inner
        .lock()
        .map_err(|_| "the database writer was interrupted; try again".to_string())?;
    // The slot holds only the pool handle, so it is safe to use after a panic.
    let mut slot = state
        .reader
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if writer.conn.is_none() {
        return Err(crate::db_gate::closed_error(state));
    }
    if let Some(old) = slot.take() {
        if old.close_and_wait(drain).is_err() {
            *slot = reopen(&writer.path);
            return Err("The database is busy; try rotating the key again shortly.".into());
        }
    }
    let path = writer.path.clone();
    let result = rekey(&mut writer.conn, Path::new(&path));
    if writer.conn.is_some() {
        *slot = reopen(&path);
    } else if let Err(e) = &result {
        writer.error = Some(e.clone());
    }
    if let Some(reason) = result? {
        crate::write_perf_diag(&format!(
            "database reopened degraded after a key change: {reason}"
        ));
    }
    Ok(())
}

// --- Model install and index status -------------------------------------------

/// What the background index job last reported. The job (shell side) sets it;
/// the status call reads it.
static JOB_REPORT: std::sync::Mutex<JobReport> = std::sync::Mutex::new(JobReport::Fine);

pub(crate) fn set_job_report(report: JobReport) {
    *JOB_REPORT.lock().unwrap_or_else(|e| e.into_inner()) = report;
}

pub(crate) fn job_report() -> JobReport {
    JOB_REPORT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Everything the Settings panel and the search box need from the job.
#[derive(Serialize, Debug)]
pub struct SemanticIndexStatus {
    pub state: SemanticState,
    /// Short code, set only when `state` is `error`. Never message content.
    pub error_code: Option<String>,
    /// An install source exists, so the Install button can work.
    pub can_install: bool,
    /// The model is on this computer, whether or not meaning search is on.
    pub model_installed: bool,
    /// 0..1 while the model is being installed.
    pub installing: Option<f64>,
    pub indexed: i64,
    pub total: i64,
    pub accounts: Vec<AccountProgress>,
}

fn semantic_index_status(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    let base = resource_base(ctx);
    finish(index_status_with(
        ctx,
        pro(),
        model_install::download_base_url().is_some(),
        job_report(),
        |model_id| {
            let a = model_install::availability(&model_install::default_store(), model_id, base);
            (a.runtime_available, a.installed)
        },
    ))
}

/// `availability` answers `(runtime_ok, model_ok)` for a model id; it touches
/// the disk, so tests pass a fake.
pub(crate) fn index_status_with(
    ctx: &EngineCtx,
    pro: bool,
    can_install: bool,
    job: JobReport,
    availability: impl FnOnce(&str) -> (bool, bool),
) -> Result<SemanticIndexStatus, String> {
    let (enabled, model_id, accounts) = ctx.read("semantic_index_status", |c| {
        let (enabled, model_id) = semantic_settings(c)?;
        Ok((pro && enabled, model_id, status::all_progress(c)?))
    })?;
    let (runtime_ok, model_ok) = availability(&model_id);
    let state = status::derive_state(enabled, runtime_ok, model_ok, &job, &accounts);
    let error_code = match (&job, state) {
        (JobReport::Failed(code), SemanticState::Error) => Some(code.clone()),
        _ => None,
    };
    Ok(SemanticIndexStatus {
        state,
        error_code,
        can_install,
        model_installed: model_ok,
        installing: install_progress(),
        indexed: accounts.iter().map(|a| a.indexed).sum(),
        total: accounts.iter().map(|a| a.total).sum(),
        accounts,
    })
}

/// Install (or resume) the model into the per-user store, publishing progress
/// as events and returning the final availability. The index job restarts
/// afterwards (it ended while the model was missing).
/// Thousandths of the running install, or [`NOT_INSTALLING`].
static INSTALLING: AtomicU64 = AtomicU64::new(NOT_INSTALLING);
const NOT_INSTALLING: u64 = u64::MAX;

fn install_progress() -> Option<f64> {
    match INSTALLING.load(Ordering::Relaxed) {
        NOT_INSTALLING => None,
        thousandths => Some(thousandths as f64 / 1000.0),
    }
}

fn install_semantic_model(ctx: &EngineCtx, _params: Value) -> Result<Value, EngineError> {
    // A second press while one install runs joins it instead of failing as busy.
    if INSTALLING
        .compare_exchange(NOT_INSTALLING, 0, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return Ok(Value::Null);
    }
    let done = install_with(ctx.events(), resource_base(ctx));
    INSTALLING.store(NOT_INSTALLING, Ordering::Relaxed);
    super::start_semantic_index();
    finish(done)
}

fn install_with(
    events: &dyn EventSink,
    base: Option<&Path>,
) -> Result<model_install::Availability, String> {
    use model_install as mi;
    let store = mi::default_store();
    let bundled = base.map(semantic::resolve::bundled_model_dir);
    let mut last_mib = u64::MAX;
    mi::install(
        &store,
        &mi::bundle_spec(),
        bundled.as_deref(),
        mi::download_base_url().is_some(),
        |event| {
            if let Some(p) = mi::progress_of(&event) {
                if p.phase == "download" && p.total > 0 {
                    INSTALLING.store((p.done * 1000 / p.total).min(1000), Ordering::Relaxed);
                }
                publish_progress(events, &mut last_mib, p);
            }
        },
    )?;
    Ok(mi::availability(&store, semantic::DEFAULT_MODEL_ID, base))
}

/// Publish one progress step. Byte progress is throttled to one event per MiB.
pub(crate) fn publish_progress(
    events: &dyn EventSink,
    last_mib: &mut u64,
    p: model_install::InstallProgress,
) {
    if p.phase == "download" {
        let mib = p.done >> 20;
        if mib == *last_mib {
            return;
        }
        *last_mib = mib;
    }
    events.emit(RuntimeEvent::SemanticModelInstallProgress {
        phase: p.phase.to_string(),
        done: p.done,
        total: p.total,
        file: p.file,
    });
}
