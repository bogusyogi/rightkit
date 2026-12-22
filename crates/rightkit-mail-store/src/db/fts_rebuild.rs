//! The driver of the search index rebuild that `migrate_v15` registers for a
//! populated mailbox: one worker thread, one [`rebuild_step`] per writer loan,
//! a pause between loans.
//!
//! The worker owns no connection. It borrows the host's writer for one bounded
//! step at a time, so commands and sync run in between and the host can close
//! the database (lock, rekey, quit) at any time. The cursor is stored with each
//! batch, so a stopped or killed rebuild resumes at the next start.

use super::fts_index::{rebuild_step, RebuildStep, REBUILD_BATCH};
use rightkit_db::rusqlite::Connection;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// Pause between steps so the writer is free most of the time.
const BATCH_PAUSE: Duration = Duration::from_millis(25);
/// Wait before asking again while the host has no writer to lend.
const UNAVAILABLE_PAUSE: Duration = Duration::from_secs(5);
/// First retry delay after a failed step; doubles up to [`BACKOFF_MAX`].
const BACKOFF_BASE: Duration = Duration::from_secs(5);
const BACKOFF_MAX: Duration = Duration::from_secs(300);
/// Consecutive failed steps after which the worker gives up until the next start.
const MAX_FAILURES: u32 = 10;

/// What the rebuild worker tells the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchRebuildEvent {
    /// A batch was indexed. Carries the number of messages indexed so far.
    Indexed(i64),
    /// The new index is in service and the old one is dropped.
    Finished,
    /// A step failed. `retry_in` is `None` when the worker gave up; the next
    /// start tries again.
    Failed {
        attempt: u32,
        reason: String,
        retry_in: Option<Duration>,
    },
}

struct Flags {
    running: bool,
    /// A start arrived while the worker ran: look again before exiting.
    again: bool,
    /// Cut the current pause short.
    wake: bool,
    stop: bool,
}

static FLAGS: Mutex<Flags> = Mutex::new(Flags {
    running: false,
    again: false,
    wake: false,
    stop: false,
});
static WAKE: Condvar = Condvar::new();

fn flags() -> MutexGuard<'static, Flags> {
    FLAGS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Releases the worker slot when a host closure unwinds the worker thread.
struct Release;

impl Drop for Release {
    fn drop(&mut self) {
        if std::thread::panicking() {
            flags().running = false;
        }
    }
}

/// Finish a pending search index rebuild on a background thread. Call once
/// after every open (and unlock); it does nothing when no rebuild is pending.
///
/// `lend_writer` must run the given step once on the store's writer
/// connection, outside any transaction, and hold the writer only for that
/// call. It returns `Err` while there is no writer to lend (app locked,
/// database closed); the worker then waits and asks again.
///
/// Only one worker runs per process. A call while it runs keeps the running
/// worker's closures, drops these, and makes the worker look again at once.
///
/// `Err` only when the thread could not be started.
pub fn start_search_rebuild<L, R>(mut lend_writer: L, mut report: R) -> Result<(), String>
where
    L: FnMut(&mut dyn FnMut(&Connection)) -> Result<(), String> + Send + 'static,
    R: FnMut(SearchRebuildEvent) + Send + 'static,
{
    {
        let mut f = flags();
        f.stop = false;
        if f.running {
            f.again = true;
            f.wake = true;
            WAKE.notify_all();
            return Ok(());
        }
        f.running = true;
        f.again = false;
        f.wake = false;
    }
    let spawned = std::thread::Builder::new()
        .name("search-rebuild".into())
        .spawn(move || {
            let _release = Release;
            loop {
                run(&mut lend_writer, &mut report);
                let mut f = flags();
                if f.again && !f.stop {
                    f.again = false;
                    continue;
                }
                f.running = false;
                break;
            }
        });
    spawned.map(|_| ()).map_err(|e| {
        flags().running = false;
        format!("start search rebuild thread: {e}")
    })
}

/// Ask the worker to exit after the step in progress; does not wait for it.
/// The next [`start_search_rebuild`] resumes at the stored cursor.
pub fn stop_search_rebuild() {
    let mut f = flags();
    f.stop = true;
    f.wake = true;
    WAKE.notify_all();
}

fn pause(wait: Duration) {
    if let Ok((mut f, _)) = WAKE.wait_timeout_while(flags(), wait, |f| !f.wake) {
        f.wake = false;
    }
}

fn run<L, R>(lend_writer: &mut L, report: &mut R)
where
    L: FnMut(&mut dyn FnMut(&Connection)) -> Result<(), String>,
    R: FnMut(SearchRebuildEvent),
{
    let mut failures = 0u32;
    while !flags().stop {
        let mut outcome = None;
        // A refused loan leaves `outcome` empty; its reason is the host's own.
        let _ = lend_writer(&mut |conn: &Connection| {
            outcome = Some(rebuild_step(conn, REBUILD_BATCH));
        });
        let wait = match outcome {
            None => UNAVAILABLE_PAUSE,
            Some(Ok(RebuildStep::Idle)) => return,
            Some(Ok(RebuildStep::Swapped)) => {
                report(SearchRebuildEvent::Finished);
                return;
            }
            Some(Ok(RebuildStep::Progress(total))) => {
                failures = 0;
                // Cleanup of the old index reports zero.
                if total > 0 {
                    report(SearchRebuildEvent::Indexed(total));
                }
                BATCH_PAUSE
            }
            Some(Err(reason)) => {
                failures += 1;
                let retry_in = (failures < MAX_FAILURES).then(|| {
                    BACKOFF_BASE
                        .saturating_mul(1 << (failures - 1))
                        .min(BACKOFF_MAX)
                });
                report(SearchRebuildEvent::Failed {
                    attempt: failures,
                    reason,
                    retry_in,
                });
                let Some(wait) = retry_in else { return };
                wait
            }
        };
        pause(wait);
    }
}
