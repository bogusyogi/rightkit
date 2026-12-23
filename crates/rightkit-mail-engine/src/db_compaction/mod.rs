//! Explicit, user-triggered database compaction (in-place `VACUUM`).
//!
//! WHY: schema v15 empties the old 3 GB full-text index but SQLite keeps those
//! pages on its free list; only compaction returns them to the OS.
//!
//! MECHANISM: in-place `VACUUM` on the writer connection, not `VACUUM INTO` +
//! file swap. The swap would have to re-key the copy, replace the main file
//! while WAL/SHM files and three pooled readers exist, and survive a crash
//! mid-swap; in-place VACUUM is atomic and keeps SQLCipher keying and WAL
//! handling inside SQLite. Cost: about one database-size of extra disk.
//!
//! ROWID SAFETY: see `verify.rs`. VACUUM may renumber `messages.rowid`, which
//! `message_search`, `fts_messages` and `message_vec` all key on. Before and
//! after, a fingerprint of `(rowid, account_id, id)` is compared; on any
//! difference the full-text rebuild is re-registered and the vectors cleared.
//!
//! NEVER ON THE HOT PATH: runs only from the `compact_database` command, and
//! only when [`assess`] says so. Lock order is the crate's: transition gate ->
//! writer -> reader slot; the read pool is closed and drained first (as in key
//! rotation) and a fresh pool is installed afterwards. The transition gate
//! also excludes lock/unlock, key rotation and the WAL checkpoint job.
use std::time::{Duration, Instant};

use rightkit_db::rusqlite::{types::Value, Connection, OptionalExtension};
use serde::Serialize;

use crate::db::free_space as disk;
mod verify;
pub(crate) use verify::recover_interrupted;

#[cfg(test)]
mod tests;

/// Free pages must exceed both of these.
const MIN_FREE_BYTES: u64 = 1 << 30;
const MIN_FREE_PERCENT: u64 = 25;
/// Longest the run waits for in-flight reads before refusing as busy.
const READER_DRAIN: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
pub(crate) struct Thresholds {
    pub min_free_bytes: u64,
    pub min_free_percent: u64,
}

impl Thresholds {
    pub const PRODUCTION: Self = Self {
        min_free_bytes: MIN_FREE_BYTES,
        min_free_percent: MIN_FREE_PERCENT,
    };
}

/// Answer for `compaction_status`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Status {
    pub eligible: bool,
    pub free_bytes: u64,
    pub file_bytes: u64,
    pub reason: String,
}

/// Result of a finished compaction.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub seconds: u64,
    /// VACUUM moved `messages.rowid`; derived indexes were reset.
    pub rowids_renumbered: bool,
    /// The caller must start the full-text rebuild job.
    pub rebuild_registered: bool,
}

/// SQLCipher reports `page_size` as text; plain SQLite as an integer.
fn pragma_u64(conn: &Connection, name: &str) -> Result<u64, String> {
    let v: Value = conn
        .query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
        .map_err(|e| format!("read {name}: {e}"))?;
    match v {
        Value::Integer(i) => u64::try_from(i).map_err(|_| format!("{name} negative")),
        Value::Text(s) => s.trim().parse().map_err(|_| format!("{name} unreadable")),
        _ => Err(format!("{name} unreadable")),
    }
}

/// (file bytes, free-list bytes).
fn sizes(conn: &Connection) -> Result<(u64, u64), String> {
    let page = pragma_u64(conn, "page_size")?;
    let pages = pragma_u64(conn, "page_count")?;
    let free = pragma_u64(conn, "freelist_count")?;
    Ok((pages * page, free * page))
}

/// True while any full-text rebuild or old-index cleanup is registered.
/// A read error is an error (compaction refuses to run); only an absent row is "none".
fn rebuild_registered(conn: &Connection) -> Result<bool, String> {
    conn.query_row("SELECT 1 FROM fts_rebuild_state LIMIT 1", [], |_| Ok(()))
        .optional()
        .map(|r| r.is_some())
        .map_err(|e| format!("read full-text rebuild state: {e}"))
}

/// The thresholds, as a pure function of measured numbers.
pub(crate) fn decide(
    file: u64,
    free: u64,
    rebuild_pending: bool,
    disk_free: Option<u64>,
    t: Thresholds,
) -> Status {
    let refuse = |reason: &str| Status {
        eligible: false,
        free_bytes: free,
        file_bytes: file,
        reason: reason.to_string(),
    };
    if rebuild_pending {
        return refuse(
            "A full-text rebuild or cleanup is still running; try again when it finishes.",
        );
    }
    if free <= t.min_free_bytes
        || free.saturating_mul(100) <= file.saturating_mul(t.min_free_percent)
    {
        return refuse("Not enough reclaimable space to be worth compacting.");
    }
    let Some(disk) = disk_free else {
        return refuse("Free disk space could not be determined.");
    };
    if disk < file.saturating_add(file / 10) {
        return refuse("Not enough free disk space (needs the database size plus 10%).");
    }
    Status {
        eligible: true,
        free_bytes: free,
        file_bytes: file,
        reason: String::new(),
    }
}

/// Measure `conn` and decide. `disk_free` is the volume's free bytes.
pub(crate) fn assess(
    conn: &Connection,
    disk_free: Option<u64>,
    t: Thresholds,
) -> Result<Status, String> {
    let (file, free) = sizes(conn)?;
    Ok(decide(file, free, rebuild_registered(conn)?, disk_free, t))
}

/// Compact on the writer connection `conn` (no open transaction, no other
/// connection using the file). `vacuum` is the compaction step (injected so
/// tests can force renumbering).
pub(crate) fn compact_with(
    conn: &Connection,
    disk_free: Option<u64>,
    t: Thresholds,
    vacuum: impl FnOnce(&Connection) -> Result<(), String>,
) -> Result<Report, String> {
    let status = assess(conn, disk_free, t)?;
    if !status.eligible {
        return Err(status.reason);
    }
    let started = Instant::now();
    eprintln!(
        "db_compaction start file_bytes={} free_bytes={}",
        status.file_bytes, status.free_bytes
    );
    let result = run_steps(conn, vacuum).map(|(after, renumbered)| Report {
        before_bytes: status.file_bytes,
        after_bytes: after,
        seconds: started.elapsed().as_secs(),
        rowids_renumbered: renumbered,
        rebuild_registered: renumbered,
    });
    match &result {
        Ok(r) => eprintln!(
            "db_compaction finished before_bytes={} after_bytes={} elapsed_s={} rowids_renumbered={}",
            r.before_bytes, r.after_bytes, r.seconds, r.rowids_renumbered
        ),
        Err(e) => eprintln!(
            "db_compaction failed reason={e} elapsed_s={}",
            started.elapsed().as_secs()
        ),
    }
    result
}

/// A checkpoint that fails or is blocked only delays the file shrinking (the
/// background job retries), so it is reported, not fatal.
fn checkpoint_logged(conn: &Connection, stage: &str) {
    match rightkit_db::checkpoint_truncate(conn) {
        Ok(s) if s.busy != 0 => eprintln!("db_compaction checkpoint_busy stage={stage}"),
        Ok(_) => {}
        Err(e) => eprintln!("db_compaction checkpoint_failed stage={stage} reason={e}"),
    }
}

fn run_steps(
    conn: &Connection,
    vacuum: impl FnOnce(&Connection) -> Result<(), String>,
) -> Result<(u64, bool), String> {
    let before = verify::fingerprint(conn)?;
    // Durable record that VACUUM may have run unverified (crash recovery).
    verify::set_marker(conn, &before)?;
    // Fold the WAL into the main file first so VACUUM starts from a small WAL.
    checkpoint_logged(conn, "before_vacuum");
    if let Err(e) = vacuum(conn) {
        // VACUUM is atomic: nothing moved. A marker left behind is re-verified at the next start.
        if let Err(marker) = verify::clear_marker(conn) {
            eprintln!("db_compaction marker not cleared reason={marker}");
        }
        return Err(format!("vacuum: {e}"));
    }
    let renumbered = verify::fingerprint(conn)? != before;
    if renumbered {
        eprintln!("db_compaction rowids_renumbered=true resetting full-text index and vectors");
        // Clears the marker on success; on failure keeps it and retries once.
        verify::repair_with_retry(conn, verify::repair_after_renumber)?;
    } else {
        verify::clear_marker(conn)?;
    }
    // VACUUM wrote through the WAL: truncate it so the files actually shrink.
    checkpoint_logged(conn, "after_vacuum");
    Ok((sizes(conn)?.0, renumbered))
}

/// Current eligibility, measured on a pooled reader. Falls back to the writer
/// when no pooled reader is available in time, and waits behind a running
/// compaction (which holds the reader slot).
pub(crate) fn status_blocking(state: &crate::AppState) -> Result<Status, String> {
    crate::db_gate::check_unlocked(state)?;
    let path = crate::db_gate::db_path_nowait(state);
    let disk_free = disk::free_bytes(&path);
    crate::db_gate::with_reader_gated(state, "compaction_status", |c| {
        assess(c, disk_free, Thresholds::PRODUCTION)
    })
}

/// Full run under the transition gate. See the module comment for the order.
pub(crate) fn compact_blocking(state: &crate::AppState) -> Result<Report, String> {
    compact_state(
        state,
        READER_DRAIN,
        Thresholds::PRODUCTION,
        disk::free_bytes,
        |c| c.execute_batch("VACUUM").map_err(|e| e.to_string()),
        crate::db::open_read_pool,
    )
}

pub(crate) fn compact_state(
    state: &crate::AppState,
    drain: Duration,
    t: Thresholds,
    free_disk: impl FnOnce(&str) -> Option<u64>,
    vacuum: impl FnOnce(&Connection) -> Result<(), String>,
    reopen: impl FnOnce(&str) -> Option<rightkit_db::ReadPool>,
) -> Result<Report, String> {
    let _gate = state.transitions.enter();
    crate::db_gate::check_unlocked(state)?;
    const BROKEN: &str = "The database is unavailable. Quit and open the app again.";
    let writer = state.inner.lock().map_err(|_| BROKEN.to_string())?;
    let mut slot = state.reader.lock().map_err(|_| BROKEN.to_string())?;
    let Some(conn) = writer.conn.as_ref() else {
        return Err(crate::db_gate::closed_error(state));
    };
    let disk_free = free_disk(&writer.path);
    // Refuse BEFORE disturbing the readers.
    let status = assess(conn, disk_free, t)?;
    if !status.eligible {
        return Err(status.reason);
    }
    // No reader may hold the old file state across VACUUM.
    let had_pool = slot.is_some();
    if let Some(old) = slot.take() {
        if old.close_and_wait(drain).is_err() {
            *slot = reopen(&writer.path);
            return Err("The database is busy; try compacting again shortly.".into());
        }
    }
    let result = compact_with(conn, disk_free, t, vacuum);
    if had_pool {
        *slot = reopen(&writer.path);
    }
    result
}
