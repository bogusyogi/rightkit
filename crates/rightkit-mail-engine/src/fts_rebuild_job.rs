//! Starts the search index rebuild that a schema change or a compaction registered.
//!
//! `rightkit-mail-store` owns the rebuild: its batches, pauses, retries and stored cursor. This job
//! first repairs a compaction that was cut short, then lends the package the writer one step at a
//! time. Commands and sync run in between, and the old index answers searches until the swap.
//!
//! It is started at app start, after a compaction that renumbered rowids, and after every unlock
//! ([`after_unlock`]), so a recovery that failed earlier is retried without a restart. A start while
//! one runs asks it to look again at once.
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::db::{fts_index, SearchRebuildEvent};
use crate::engine_api::EngineCtx;

/// Wait before retrying while the app is locked or the database is closed.
const BLOCKED_PAUSE: Duration = Duration::from_secs(5);
/// First retry delay after a real error; doubles up to [`BACKOFF_MAX`].
const BACKOFF_BASE: Duration = Duration::from_secs(5);
const BACKOFF_MAX: Duration = Duration::from_secs(300);
/// Consecutive real failures after which the job stops until next start.
pub(crate) const MAX_REAL_FAILURES: u32 = 10;

static FLIGHT: SingleFlight = SingleFlight::new();
/// Set by a start that found the job running: ends its current retry wait.
static ASKED: Mutex<bool> = Mutex::new(false);
static ASKED_AGAIN: Condvar = Condvar::new();

/// One run at a time, with "look again" requests. Both flags change under one
/// lock, so a request cannot fall between the last check and the release.
pub(crate) struct SingleFlight(Mutex<(bool, bool)>); // (running, want_again)

impl SingleFlight {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new((false, false)))
    }

    fn flags(&self) -> std::sync::MutexGuard<'_, (bool, bool)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True: the caller now owns the run. False: the owner was asked to look again.
    pub(crate) fn claim(&self) -> bool {
        let mut flags = self.flags();
        if flags.0 {
            flags.1 = true;
            return false;
        }
        *flags = (true, false);
        true
    }

    /// The owner finished a pass. True: run again. False: released.
    pub(crate) fn again(&self) -> bool {
        let mut flags = self.flags();
        let again = flags.1;
        *flags = (again, false);
        again
    }

    /// Give up ownership without another pass (spawn failure, panic).
    pub(crate) fn release(&self) {
        *self.flags() = (false, false);
    }
}

/// What to do after a failed step.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FailureAction {
    Retry(Duration),
    Stop,
}

/// Locked app or closed database: expected, not an error to report.
pub(crate) fn is_blocked(err: &str) -> bool {
    crate::db_gate::is_locked_error(err) || err == "database not open"
}

/// Pure backoff/stop decision. Takes the error text and the number of
/// consecutive REAL failures so far; returns the new count and the action.
/// Blocked errors wait quietly and leave the count alone.
pub(crate) fn decide_failure(err: &str, consecutive_real: u32) -> (u32, FailureAction) {
    if is_blocked(err) {
        return (consecutive_real, FailureAction::Retry(BLOCKED_PAUSE));
    }
    let n = consecutive_real.saturating_add(1);
    if n >= MAX_REAL_FAILURES {
        return (n, FailureAction::Stop);
    }
    let secs = BACKOFF_BASE
        .as_secs()
        .saturating_mul(1u64 << (n - 1).min(10))
        .min(BACKOFF_MAX.as_secs());
    (n, FailureAction::Retry(Duration::from_secs(secs)))
}

/// One-line, bounded error text for the log (never message content).
fn log_text(err: &str) -> String {
    err.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect()
}

struct RunningGuard;
impl Drop for RunningGuard {
    fn drop(&mut self) {
        // A normal exit already released through `again`.
        if std::thread::panicking() {
            FLIGHT.release();
        }
    }
}

/// Start (or ask a running job to look again). No-op before the shell installs
/// the engine's job context.
pub(crate) fn start() {
    let Some(ctx) = crate::engine_api::jobs_ctx() else {
        return;
    };
    if !FLIGHT.claim() {
        // The running job looks again before it exits.
        *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = true;
        ASKED_AGAIN.notify_all();
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("fts-rebuild".into())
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
        crate::write_perf_diag(&format!("fts_rebuild thread spawn failed: {e}"));
    }
}

/// Post-open work for an unlock (the core's start-up does none while the app
/// is locked): request the WAL checkpoint, warm
/// the read pool, and (re)start this job so interrupted-compaction recovery
/// is retried. Call with no transition gate or DB lock held; does its work on
/// its own thread. No-op until the shell installs
/// the engine's job context (tests).
pub(crate) fn after_unlock() {
    let Some(ctx) = crate::engine_api::jobs_ctx() else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("post-unlock".into())
        .spawn(move || {
            crate::wal_checkpoint::request(ctx.state_provider(), 0);
            crate::db_gate::warm_reader_pool(ctx.state());
            start();
            crate::engine_api::start_semantic_index();
        });
    if let Err(e) = spawned {
        crate::write_perf_diag(&format!("post-unlock thread spawn failed: {e}"));
    }
}

fn run(ctx: &Arc<EngineCtx>) {
    if !recover_compaction(ctx) {
        return;
    }
    let lender = Arc::clone(ctx);
    let started = std::time::Instant::now();
    let running = crate::db::start_search_rebuild(
        move |step| {
            crate::db_gate::with_writer_gated(lender.state(), |conn| {
                step(conn);
                Ok(())
            })
        },
        move |event| report(&event, started),
    );
    if let Err(e) = running {
        crate::write_perf_diag(&format!("fts_rebuild not started: {}", log_text(&e)));
    }
}

/// Repair a compaction cut short between VACUUM and its rowid check (it registers the rebuild
/// again). Waits while the app is locked. `false` when it failed too often to go on.
fn recover_compaction(ctx: &EngineCtx) -> bool {
    let mut failures = 0u32;
    loop {
        let e = match crate::db_gate::with_writer_gated(ctx.state(), |c| {
            crate::db_compaction::recover_interrupted(c)
        }) {
            Ok(repaired) => {
                if repaired {
                    crate::write_perf_diag(
                        "db_compaction recovered interrupted run; rebuild registered",
                    );
                }
                return true;
            }
            Err(e) => e,
        };
        let (n, action) = decide_failure(&e, failures);
        failures = n;
        match action {
            FailureAction::Retry(wait) => {
                if !is_blocked(&e) {
                    crate::write_perf_diag(&format!(
                        "db_compaction recovery failed attempt={n} retry_in_s={} reason={}",
                        wait.as_secs(),
                        log_text(&e)
                    ));
                }
                let asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
                if let Ok((mut asked, _)) =
                    ASKED_AGAIN.wait_timeout_while(asked, wait, |asked| !*asked)
                {
                    *asked = false;
                }
            }
            FailureAction::Stop => {
                crate::write_perf_diag(&format!(
                    "db_compaction recovery stopped after {n} consecutive failures; resumes on next app start or unlock reason={}",
                    log_text(&e)
                ));
                return false;
            }
        }
    }
}

fn report(event: &SearchRebuildEvent, started: std::time::Instant) {
    let line = match event {
        SearchRebuildEvent::Indexed(total) => {
            if total % 20_000 >= fts_index::REBUILD_BATCH as i64 {
                return;
            }
            format!("fts_rebuild progress indexed={total}")
        }
        SearchRebuildEvent::Finished => format!(
            "fts_rebuild swapped elapsed_s={}",
            started.elapsed().as_secs()
        ),
        SearchRebuildEvent::Failed {
            attempt,
            reason,
            retry_in: Some(wait),
        } => format!(
            "fts_rebuild step failed attempt={attempt} retry_in_s={} reason={}",
            wait.as_secs(),
            log_text(reason)
        ),
        SearchRebuildEvent::Failed {
            attempt,
            reason,
            retry_in: None,
        } => format!(
            "fts_rebuild stopped after {attempt} consecutive failures; resumes on next app start or unlock reason={}",
            log_text(reason)
        ),
    };
    crate::write_perf_diag(&line);
}
