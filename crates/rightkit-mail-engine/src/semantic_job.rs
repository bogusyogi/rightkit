//! Background semantic indexing job. UI-free: the shell and the core both run it (the core in
//! process mode, engine-split Move 7) through the job context and the `install_semantic_start` hook.
//!
//! Modelled on `fts_rebuild_job`: one job at a time ([`start_indexing`] while one runs
//! asks it to look again), started at app start, after every unlock, when
//! semantic search is switched on and after the model is installed. It embeds
//! outside the writer lock in small batches, takes the lock only for the short
//! `prepare_step` and `commit_step` writes, and pauses between batches so user
//! writes go first. Real errors back off exponentially and stop the job after
//! `MAX_REAL_FAILURES` (fts_rebuild_job) in a row.
//!
//! The job runs only while semantic search is on, Pro is active, the app is
//! unlocked and the embedder loads. When the ONNX runtime is not available (the
//! Windows case today) it logs once and ends: nothing spins, and the next start
//! looks again.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use crate::db::semantic::embedder::Embedder;
use crate::db::semantic::index::{commit_step, embed_batch, prepare_step, StepPlan};
use crate::db::semantic::model_install as mi;
use crate::db::semantic::status::JobReport;
use crate::db::semantic::{self, shared_embedder};
use crate::engine_api::{jobs_ctx, EngineCtx};
use crate::fts_rebuild_job::{decide_failure, is_blocked, FailureAction, SingleFlight};
use crate::AppState;

/// Pause between batches: the writer is free most of the time.
const BATCH_PAUSE: Duration = Duration::from_millis(50);
/// Wait between checks once every account is indexed (new mail arrives).
const IDLE_POLL: Duration = Duration::from_secs(60);

/// Passes over the accounts between re-checks of Pro, the switch and the lock.
const GATE_EVERY_PASSES: u32 = 10;

static FLIGHT: SingleFlight = SingleFlight::new();
static RUNTIME_LOGGED: AtomicBool = AtomicBool::new(false);
/// Counts requests to index; a wait ends early when it moves.
static REQUESTS: Mutex<u64> = Mutex::new(0);
static REQUESTED: Condvar = Condvar::new();
use crate::engine_api::maintenance::set_job_report as set_report;

struct RunningGuard;
impl Drop for RunningGuard {
    fn drop(&mut self) {
        // A normal exit already released through `again`.
        if std::thread::panicking() {
            FLIGHT.release();
        }
    }
}

/// The number of requests so far (a plain count, usable after a panic).
fn request_count() -> u64 {
    *REQUESTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Wake a waiting job: something changed that may give it work.
fn signal_request() {
    *REQUESTS.lock().unwrap_or_else(PoisonError::into_inner) += 1;
    REQUESTED.notify_all();
}

/// Wait until a request newer than `seen` arrives, or `limit` passes.
fn wait_for_request(seen: u64, limit: Duration) {
    let guard = REQUESTS.lock().unwrap_or_else(PoisonError::into_inner);
    match REQUESTED.wait_timeout_while(guard, limit, |count| *count == seen) {
        Ok(_) => {}
        Err(_) => crate::write_perf_diag("semantic_index request signal poisoned"),
    }
}

/// Start (or ask a running job to look again). No-op before the shell installs
/// the engine's job context.
pub(crate) fn start_indexing() {
    let Some(ctx) = jobs_ctx() else {
        return;
    };
    signal_request();
    if !FLIGHT.claim() {
        return; // the running job will look again before it exits
    }
    let spawned = std::thread::Builder::new()
        .name("semantic-index".into())
        .spawn(move || {
            let _guard = RunningGuard;
            loop {
                run(&ctx);
                if !FLIGHT.again() {
                    break;
                }
            }
        });
    if let Err(e) = spawned {
        FLIGHT.release();
        crate::write_perf_diag(&format!("semantic_index thread spawn failed: {e}"));
    }
}

/// Whether a pass over the gates lets the job continue.
enum Gate {
    Go(String),
    Stop,
}

/// Pro, the switch and the lock, in that order. Locked or closed ends quietly:
/// the unlock hook starts the job again.
fn check_gate(state: &AppState) -> Gate {
    if !crate::pro_gate::is_pro() {
        return Gate::Stop;
    }
    let read = crate::db_gate::with_writer_gated(state, |c| {
        Ok((semantic::is_enabled(c), semantic::configured_model_id(c)))
    });
    match read {
        Ok((true, model_id)) => Gate::Go(model_id),
        Ok((false, _)) => Gate::Stop,
        Err(e) => {
            if !is_blocked(&e) {
                crate::write_perf_diag(&format!(
                    "semantic_index gate failed reason={}",
                    log_text(&e)
                ));
            }
            Gate::Stop
        }
    }
}

/// One-line, bounded error text for the log (file names and codes only).
fn log_text(err: &str) -> String {
    err.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect()
}

/// Every account id; `prepare_step` answers "nothing to do" cheaply for the
/// finished ones, so no message counting happens under the writer lock.
fn pending_accounts(state: &AppState) -> Result<Vec<String>, String> {
    crate::db_gate::with_writer_gated(state, |c| {
        crate::db::query_map_collect(
            c,
            "SELECT id FROM accounts ORDER BY created_at, id",
            [],
            "semantic_job_accounts",
            |r| r.get::<_, String>(0),
        )
    })
}

/// The three phases for one account: select, embed with no lock, store.
fn step(state: &AppState, account: &str, embedder: &dyn Embedder) -> Result<usize, String> {
    let key = embedder.index_key();
    let model = embedder.model_id();
    let plan =
        crate::db_gate::with_writer_gated(state, |c| prepare_step(c, c, account, model, &key))?;
    let StepPlan::Embed(batch) = plan else {
        return Ok(0);
    };
    let embedded = embed_batch(batch, embedder)?;
    crate::db_gate::with_writer_gated(state, |c| commit_step(c, account, model, &key, embedded))
}

fn run(ctx: &EngineCtx) {
    let state = ctx.state();
    set_report(JobReport::Fine);
    let Gate::Go(model_id) = check_gate(state) else {
        return;
    };
    let resources = ctx.resource_dir();
    let base = (!resources.as_os_str().is_empty()).then(|| resources.to_path_buf());
    let avail = mi::availability(&mi::default_store(), &model_id, base.as_deref());
    if !avail.runtime_available {
        if !RUNTIME_LOGGED.swap(true, Ordering::SeqCst) {
            crate::write_perf_diag("semantic_index runtime_missing; waits for a restart");
        }
        return;
    }
    if !avail.installed {
        return; // the install command starts the job when it finishes
    }
    let embedder = match shared_embedder(base.as_deref(), &model_id) {
        Ok(e) => e,
        Err(e) => {
            crate::write_perf_diag(&format!(
                "semantic_index embedder_load failed reason={}",
                log_text(&e)
            ));
            set_report(JobReport::Failed("embedder_load".into()));
            return;
        }
    };
    let mut failures = 0u32;
    let mut until_gate_check = GATE_EVERY_PASSES;
    loop {
        until_gate_check -= 1;
        if until_gate_check == 0 {
            until_gate_check = GATE_EVERY_PASSES;
            if matches!(check_gate(state), Gate::Stop) {
                return; // switched off, Pro lapsed, or locked
            }
        }
        let seen = request_count();
        let pending = match pending_accounts(state) {
            Ok(ids) => ids,
            Err(e) if is_blocked(&e) => return,
            Err(e) => {
                if !back_off(&e, &mut failures) {
                    return;
                }
                continue;
            }
        };
        let mut progressed = false;
        for account in &pending {
            match step(state, account, embedder.as_ref()) {
                Ok(n) => {
                    failures = 0;
                    progressed |= n > 0;
                    set_report(JobReport::Fine);
                    if n > 0 {
                        wait_for_request(request_count(), BATCH_PAUSE);
                    }
                }
                Err(e) if is_blocked(&e) => return,
                Err(e) => {
                    if !back_off(&e, &mut failures) {
                        return;
                    }
                }
            }
        }
        if !progressed {
            wait_for_request(seen, IDLE_POLL);
            if matches!(check_gate(state), Gate::Stop) {
                return;
            }
        }
    }
}

/// Wait out a real failure (a new request ends the wait early); `false` when the job has failed too often to go on.
fn back_off(err: &str, failures: &mut u32) -> bool {
    let (n, action) = decide_failure(err, *failures);
    *failures = n;
    match action {
        FailureAction::Retry(wait) => {
            crate::write_perf_diag(&format!(
                "semantic_index step failed attempt={n} retry_in_s={} reason={}",
                wait.as_secs(),
                log_text(err)
            ));
            wait_for_request(request_count(), wait);
            true
        }
        FailureAction::Stop => {
            crate::write_perf_diag(&format!(
                "semantic_index stopped after {n} consecutive failures; resumes on next start or unlock reason={}",
                log_text(err)
            ));
            set_report(JobReport::Failed("too_many_failures".into()));
            false
        }
    }
}
