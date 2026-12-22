//! Rowid-stability check and repair around VACUUM.
//!
//! GUARANTEE RELIED ON: `message_search.id` (explicit INTEGER PRIMARY KEY),
//! the FTS5 shadow tables and the `message_vec` shadow tables all store the
//! integer they were given, so VACUUM keeps them as they are. The only thing
//! VACUUM may change is `messages.rowid` (no INTEGER PRIMARY KEY; SQLite
//! documents that it may renumber). Every other structure refers to messages
//! BY that rowid. So: if a fingerprint of `(rowid, account_id, id)` over all
//! messages is identical before and after, every reference is still correct;
//! if not, nothing derived from rowids is trusted and it is all rebuilt.
use rightkit_db::rusqlite::{Connection, OptionalExtension};

use crate::db::fts_index;

/// `settings` key holding the pre-VACUUM fingerprint while a compaction is in
/// flight. A crash between VACUUM and verification leaves it behind; the next
/// start calls [`recover_interrupted`].
pub(super) const MARKER_KEY: &str = "compaction_verify";

/// `count:hash` over every `(rowid, account_id, id)` in rowid order (FNV-1a,
/// stable across builds).
pub(super) fn fingerprint(conn: &Connection) -> Result<String, String> {
    let e = |err: rightkit_db::rusqlite::Error| format!("fingerprint messages: {err}");
    let mut st = conn
        .prepare("SELECT rowid, account_id, id FROM messages ORDER BY rowid")
        .map_err(e)?;
    let mut rows = st.query([]).map_err(e)?;
    let (mut hash, mut count) = (0xcbf2_9ce4_8422_2325u64, 0u64);
    let mut feed = |bytes: &[u8]| {
        for b in bytes.iter().chain(&[0xffu8]) {
            hash = (hash ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    while let Some(r) = rows.next().map_err(e)? {
        feed(&r.get::<_, i64>(0).map_err(e)?.to_le_bytes());
        feed(r.get::<_, String>(1).map_err(e)?.as_bytes());
        feed(r.get::<_, String>(2).map_err(e)?.as_bytes());
        count += 1;
    }
    Ok(format!(
        "{count}:{}",
        rightkit_fs::digest::hex(&hash.to_be_bytes())
    ))
}

/// A read error is an error (the repair rolls back and keeps the marker).
fn table_exists(conn: &Connection, name: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [name],
        |_| Ok(()),
    )
    .optional()
    .map(|r| r.is_some())
    .map_err(|e| format!("look up table {name}: {e}"))
}

/// Rowids moved: make every rowid-keyed structure empty-and-consistent, then
/// register the v15 background rebuild and drop the in-flight marker, all in
/// ONE transaction (a failure leaves the marker so the next start retries).
/// The serving `fts_messages` stays an EMPTY external-content table until
/// the rebuild swaps in: searches return nothing (never wrong rows, never an
/// error) and new mail becomes searchable at the swap. Writers feed only the
/// `_next` index via triggers and never touch the serving table.
/// Vectors and per-account progress are cleared so the semantic job
/// re-embeds from the new rowids.
pub(super) fn repair_after_renumber(conn: &Connection) -> Result<(), String> {
    let tx = rightkit_db::write_txn_unchecked(conn)
        .map_err(|e| format!("begin compaction repair: {e}"))?;
    // Empties the serving index together with `message_search` (when it
    // is external-content) and registers the rebuild into `_next`.
    // A failure drops `tx`, which rolls the whole repair back.
    fts_index::migrate_v15(&tx)?;
    if table_exists(&tx, "message_vec")? {
        tx.execute("DELETE FROM message_vec", [])
            .map_err(|e| format!("clear vectors: {e}"))?;
    }
    if table_exists(&tx, "semantic_index_state")? {
        tx.execute("DELETE FROM semantic_index_state", [])
            .map_err(|e| format!("requeue semantic index: {e}"))?;
    }
    clear_marker(&tx)?;
    tx.commit()
        .map_err(|e| format!("commit compaction repair: {e}"))
}

pub(super) fn set_marker(conn: &Connection, fp: &str) -> Result<(), String> {
    crate::db::set_setting(conn, MARKER_KEY, fp)
}

pub(super) fn clear_marker(conn: &Connection) -> Result<(), String> {
    crate::db::remove_setting(conn, MARKER_KEY).map_err(|e| format!("clear compaction marker: {e}"))
}

/// Run `repair` (normally [`repair_after_renumber`]); if it fails the marker
/// is still in place (its transaction rolled back), so try the recovery path
/// once more right away. A second failure means the stale index and vectors
/// keep serving until the next start/unlock re-runs recovery.
pub(super) fn repair_with_retry(
    conn: &Connection,
    repair: impl FnOnce(&Connection) -> Result<(), String>,
) -> Result<(), String> {
    let Err(first) = repair(conn) else {
        return Ok(());
    };
    eprintln!("db_compaction repair failed, retrying once reason={first}");
    recover_interrupted(conn).map(|_| ()).map_err(|second| {
        format!(
            "Compaction finished but the search index could not be reset ({first}; retry: {second}). \
             Search results may be wrong until {} is restarted.",
            crate::host::host().identity.product_name
        )
    })
}

/// Startup recovery: a marker means a compaction may have been cut short
/// between VACUUM and verification. Re-verify; repair on any difference
/// (a false alarm only costs a rebuild). Returns true when a repair ran,
/// so the caller must (re)start the full-text rebuild job.
pub(crate) fn recover_interrupted(conn: &Connection) -> Result<bool, String> {
    let Some(before) = crate::db::get_setting(conn, MARKER_KEY)? else {
        return Ok(false);
    };
    if fingerprint(conn)? == before {
        clear_marker(conn)?;
        return Ok(false);
    }
    repair_after_renumber(conn)?;
    Ok(true)
}
