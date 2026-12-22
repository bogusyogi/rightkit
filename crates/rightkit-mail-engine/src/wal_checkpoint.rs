//! Background WAL checkpoints that never run under the writer mutex.
//!
//! The command path (sync apply, outbox send) only calls [`request`], which
//! returns at once. The decision (PASSIVE above 16 MiB, RESTART above 256 MiB
//! after 30 s of quiet) and the single flight live in
//! `rightkit_db::WalCheckpointJob`; a tick made while another runs is a no-op.
//! The job runs on its OWN keyed connection, so it never takes the writer
//! connection. A caller passing `min_wal_bytes == 0` ("always") instead runs
//! one PASSIVE pass whenever the WAL is non-empty
//! (`rightkit_db::checkpoint_if_wal_larger_than`). TRUNCATE stays at the quiet
//! points only (open, app lock, quit).
//!
//! LOCK ORDER: the job takes the transition gate first (same as lock, unlock
//! and key rotation), so a rekey cannot run while the job's connection is
//! open and a locked app is observed before any keyed open. It then takes the
//! writer mutex only long enough to copy the database path. It never holds the
//! writer mutex while the checkpoint runs.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rightkit_db::rusqlite::Connection;
use rightkit_db::{WalCheckpointJob, WalCheckpointPolicy};

use crate::engine_api::StateProvider;
use crate::AppState;

/// RESTART waits this long behind readers before giving up.
const BUSY_TIMEOUT: Duration = Duration::from_secs(2);

/// The one job for the current database path, rebuilt when the path changes.
static JOB: Mutex<Option<(String, Arc<WalCheckpointJob>)>> = Mutex::new(None);

fn job_for(path: &str) -> Result<Arc<WalCheckpointJob>, String> {
    let mut slot = JOB.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((p, job)) = slot.as_ref() {
        if p == path {
            return Ok(job.clone());
        }
    }
    let job = Arc::new(
        WalCheckpointJob::new(Path::new(path), WalCheckpointPolicy::default())
            .map_err(|e| e.to_string())?,
    );
    *slot = Some((path.to_string(), job.clone()));
    Ok(job)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// App lock forbids DB access: nothing was opened.
    Locked,
    /// No database path, no WAL, or nothing due (includes a tick already running).
    Nothing,
    /// The keyed open or the pragma failed.
    Failed(String),
    /// (busy, wal frames, frames checkpointed) as reported by SQLite.
    Done(i64, i64, i64),
    /// A RESTART checkpoint ran: (WAL bytes before, busy flag).
    Restarted(u64, i64),
}

/// A request thread is outstanding: [0] policy requests, [1] "always" ones.
static PENDING: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

/// Requests seen, and the signal each one raises: what a waiting RESTART listens to.
static ACTIVITY: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

fn note_request() {
    let mut seen = ACTIVITY.0.lock().unwrap_or_else(|e| e.into_inner());
    *seen = seen.wrapping_add(1);
    ACTIVITY.1.notify_all();
}

/// Wait until no request has come for `quiet_for`, or until twice that has passed, so that a
/// database that is never quiet still gets its PASSIVE tick.
fn wait_for_quiet(quiet_for: Duration) {
    let deadline = Instant::now() + quiet_for.saturating_mul(2);
    let mut seen = ACTIVITY.0.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let before = *seen;
        let (guard, wait) = ACTIVITY
            .1
            .wait_timeout_while(seen, quiet_for.min(left), |now| *now == before)
            .unwrap_or_else(|e| e.into_inner());
        seen = guard;
        if wait.timed_out() {
            return;
        }
    }
}

/// Holds one [`PENDING`] slot until dropped.
struct Pending(&'static AtomicBool);

impl Pending {
    fn claim(slot: &'static AtomicBool) -> Option<Self> {
        (!slot.swap(true, Ordering::SeqCst)).then(|| Self(slot))
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Ask for a background checkpoint. `min_wal_bytes == 0` means always (PASSIVE
/// if any WAL exists); otherwise the job policy decides. Returns immediately,
/// without taking the writer mutex. A request made while one of the same kind
/// is outstanding is dropped; the next write asks again. A policy request whose
/// WAL needs a RESTART stays outstanding until the database has been quiet.
pub fn request(state: Arc<dyn StateProvider>, min_wal_bytes: u64) {
    // Activity is noted on the request path so a RESTART needs real quiet.
    if let Some(job) = current_job(state.app_state()) {
        job.note_activity();
    }
    note_request();
    let Some(pending) = Pending::claim(&PENDING[usize::from(min_wal_bytes == 0)]) else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("wal-checkpoint".into())
        .spawn(move || {
            let _pending = pending;
            loop {
                let outcome = run(state.app_state(), min_wal_bytes, |p| {
                    let key = crate::db::current_key()?;
                    crate::db::open_keyed(p, &key)
                });
                if let Outcome::Failed(e) = &outcome {
                    eprintln!("wal_checkpoint failed: {e}");
                }
                if min_wal_bytes == 0 || !matches!(outcome, Outcome::Done(..)) {
                    return;
                }
                // The request itself is activity, so its own tick can only be PASSIVE. A WAL
                // that needs a RESTART is looked at again after a quiet spell, with no lock
                // held meanwhile; further requests only push the RESTART back.
                let Some(quiet_for) = restart_wait(state.app_state()) else {
                    return;
                };
                wait_for_quiet(quiet_for);
            }
        });
    if let Err(e) = spawned {
        eprintln!("wal_checkpoint thread spawn failed: {e}");
    }
}

fn current_job(state: &AppState) -> Option<Arc<WalCheckpointJob>> {
    let path = crate::db_gate::db_path_nowait(state);
    if path.is_empty() {
        return None;
    }
    job_for(&path).ok()
}

/// How long to wait before a RESTART can be due; `None` while the WAL is too small for one.
fn restart_wait(state: &AppState) -> Option<Duration> {
    let path = crate::db_gate::db_path_nowait(state);
    if path.is_empty() {
        return None;
    }
    let policy = job_for(&path).ok()?.policy();
    let wal = wal_len(Path::new(&format!("{path}-wal"))).ok()?;
    (wal >= policy.restart_above_bytes).then_some(policy.quiet_for)
}

/// WAL size; a missing file is empty, any other metadata error is a failure.
fn wal_len(wal: &Path) -> Result<u64, String> {
    match std::fs::metadata(wal) {
        Ok(m) => Ok(m.len()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(format!("read WAL size: {e}")),
    }
}

/// One diagnostics.log line per PASSIVE or RESTART that ran; callers that ran
/// nothing do not call it.
fn log_run(mode: &str, wal_bytes: u64, busy: i64, started: Instant) {
    crate::write_perf_diag(&format!(
        "wal_checkpoint mode={mode} wal_bytes={wal_bytes} busy={busy} duration_ms={}",
        started.elapsed().as_millis()
    ));
}

/// The job body, with the connection opener injected for tests.
pub(crate) fn run(
    state: &AppState,
    min_wal_bytes: u64,
    open: impl FnOnce(&Path) -> Result<Connection, String>,
) -> Outcome {
    let _gate = state.transitions.enter();
    if crate::db_gate::is_locked(state) {
        return Outcome::Locked;
    }
    let path = state
        .inner
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .path
        .clone();
    if path.is_empty() {
        return Outcome::Nothing;
    }
    let job = match job_for(&path) {
        Ok(j) => j,
        Err(e) => return Outcome::Failed(e),
    };
    let wal = match wal_len(Path::new(&format!("{path}-wal"))) {
        Ok(len) => len,
        Err(e) => return Outcome::Failed(e),
    };
    if wal == 0 {
        return Outcome::Nothing;
    }
    if min_wal_bytes != 0 && wal < job.policy().passive_above_bytes {
        return Outcome::Nothing;
    }
    let conn = match open(Path::new(&path)) {
        Ok(c) => c,
        Err(e) => return Outcome::Failed(e),
    };
    if let Err(e) = conn.busy_timeout(BUSY_TIMEOUT) {
        return Outcome::Failed(e.to_string());
    }
    let started = Instant::now();
    if min_wal_bytes == 0 {
        return match rightkit_db::checkpoint_if_wal_larger_than(&conn, Path::new(&path), 0) {
            Ok(None) => Outcome::Nothing,
            Ok(Some(s)) => {
                log_run("PASSIVE", wal, s.busy, started);
                Outcome::Done(s.busy, s.log_frames, s.checkpointed_frames)
            }
            Err(e) => Outcome::Failed(e.to_string()),
        };
    }
    match job.tick(&conn) {
        Ok(None) => Outcome::Nothing,
        Ok(Some(r)) => match r.mode {
            rightkit_db::WalCheckpointMode::Restart => {
                log_run("RESTART", r.wal_bytes, r.status.busy, started);
                Outcome::Restarted(r.wal_bytes, r.status.busy)
            }
            rightkit_db::WalCheckpointMode::Passive => {
                log_run("PASSIVE", r.wal_bytes, r.status.busy, started);
                Outcome::Done(
                    r.status.busy,
                    r.status.log_frames,
                    r.status.checkpointed_frames,
                )
            }
        },
        Err(e) => Outcome::Failed(e.to_string()),
    }
}
