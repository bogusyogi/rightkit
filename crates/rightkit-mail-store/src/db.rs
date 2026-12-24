pub mod fts_index;
pub use fts_index::{rebuild_step, RebuildStep, REBUILD_BATCH};
// `migrate_v15` registers a rebuild for a populated mailbox; `start_search_rebuild` finishes it.
mod fts_rebuild;
pub use fts_rebuild::{start_search_rebuild, stop_search_rebuild, SearchRebuildEvent};
pub mod fts_text;
mod migrations;
pub(crate) use migrations::ensure_runtime_schema;
// The schema migration runs only through `migration_gate::gate_and_migrate`:
// outside tests `migrate` is not visible beyond this module.
pub(crate) mod data_dir;
pub use data_dir::data_dir;
mod migration_backup;
mod migration_gate;
pub mod store_lock;
/// The database file's name inside the data folder.
/// The database file name inside the data folder: `<app slug>.sqlite`.
pub fn db_file() -> String {
    format!("{}.sqlite", crate::host::host().app_slug())
}
// Free-space probe shared with compaction (std-only file, also built without the shell).
#[path = "db/free_space.rs"]
pub mod free_space;
mod pragma_optimize;
pub use pragma_optimize::pragma_optimize;
mod util;
pub use util::query_map_collect;
// SQLCipher mail store; the schema is created up front so sync and compose have a stable shape.
mod outbox_contacts;
pub use outbox_contacts::*;
mod accounts_labels;
pub use accounts_labels::*;
mod threads;
pub use threads::*;
mod search;
pub use search::*;
mod job_tables;
mod pending_ops;
pub use pending_ops::*;
mod held_work;
pub use held_work::*;
mod new_mail;
pub use new_mail::*;
mod recipients;
// Local semantic search (C5): embedder + sqlite-vec storage + hybrid query +
// resumable index job. `pub` because commands/semantic.rs and the sync
// service call into it directly (mirrors `pub use` of the other db
// sub-modules above).
#[path = "db_sync_apply.rs"]
mod db_sync_apply;
pub mod semantic;
use base64::Engine as _;
pub use db_sync_apply::*;
use rightkit_db::encrypted_lifecycle::{
    DetachedStore, EncryptedStore, EncryptedStoreConfig, Key, KeySource, KeyStoreError,
    LifecycleError, ProtectedKeyStore, RotationReport, RotationRequest, TransitionOptions,
};
use rightkit_db::rusqlite::{params, Connection, OptionalExtension};
use rightkit_db::{CacheProfile, DbOptions, DurabilityProfile, ReadPool, ReadPoolOptions};
use rightkit_google_apis::attachments::AttachmentMeta;
use rightkit_google_apis::gmail::{FetchedMessage, LabelInfo};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
const DELTA_FAILURE_ADVANCE_THRESHOLD: i64 = 3;
pub struct OpenResult {
    pub conn: Connection,
    pub path: String,
    /// `Some(reason)` when the database opened but key storage is not fully reconciled, for
    /// example it opened with a key that could not be made the primary one. Tell the user.
    pub degraded: Option<String>,
}
pub fn open_default() -> Result<OpenResult, String> {
    // The data folder comes from `data_dir::data_dir_checked`: the host's real per-user folder.
    let (base, _) = data_dir::data_dir_checked()?;
    rightkit_fs::ensure_private_dir(&base).map_err(|e| format!("create data dir failed: {e}"))?;
    let db_path = base.join(db_file());
    let opened = open_at(db_path);
    if opened.is_ok() {
        // Opening the caches removes any plaintext files an earlier version left.
        let _ = crate::attach_cache::cache_set();
    }
    opened
}
/// Open (or, only when no file is there, create) the encrypted database at `db_path`.
///
/// rightkit-db selects the key and settles any interrupted rotation. A new key is minted only
/// when the database file does not exist and none is stored: an existing file with no stored key
/// is refused and left untouched.
pub fn open_at(db_path: PathBuf) -> Result<OpenResult, String> {
    let key_store = key_store()?;
    let create = database_absent(&db_path)?;
    if create {
        ensure_key(key_store.as_ref())?;
    }
    let config = store_config(&db_path, key_store, create);
    let DetachedStore {
        writer,
        key,
        source,
        guard,
        degraded,
        ..
    } = EncryptedStore::open_detached(config).map_err(|e| format!("open database: {e}"))?;
    let degraded = degraded.or_else(|| {
        (source != KeySource::Primary)
            .then(|| "the database opened with a key that is not the primary key".to_string())
    });
    // Cooperating lifetime lock: shared for as long as this process keeps connections, so
    // a replace in another process waits for (or refuses) a live store.
    let took_lock = store_lock::adopt(&db_path, guard, key.clone());
    let finished = finish_open(writer, &db_path, &key);
    if finished.is_err() && took_lock {
        store_lock::release();
    }
    finished.map(|opened| OpenResult { degraded, ..opened })
}

fn key_store() -> Result<Arc<dyn ProtectedKeyStore>, String> {
    crate::host::host().key_store().map_err(key_error)
}

/// How long to wait for a busy store or key storage: long enough to ride out another process
/// finishing its open or close, short enough that start-up never looks hung.
const WAIT: Duration = Duration::from_secs(10);

/// Random bytes in a database key, stored as standard base64 text.
const KEY_BYTES: usize = 32;

fn database_absent(db_path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(db_path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(format!("open database: {e}")),
    }
}

fn key_error(error: KeyStoreError) -> String {
    format!("credential store: {error}")
}

fn new_key() -> Result<Key, String> {
    let mut raw = rightkit_db::Zeroizing::new([0u8; KEY_BYTES]);
    getrandom::fill(raw.as_mut_slice()).map_err(|e| format!("database key unavailable: {e}"))?;
    Ok(Key::new(
        base64::engine::general_purpose::STANDARD.encode(raw.as_slice()),
    ))
}

/// Make sure a primary key exists before a database is created. Never replaces one: a staged key
/// left by an interrupted first run or rotation becomes the primary instead of being dropped.
fn ensure_key(key_store: &dyn ProtectedKeyStore) -> Result<(), String> {
    let mut session = key_store.lock_rotation(WAIT).map_err(key_error)?;
    if session.read_primary().map_err(key_error)?.is_some() {
        return Ok(());
    }
    let revision = match session.read_pending().map_err(key_error)? {
        Some(pending) => pending.revision,
        None => session.write_pending(&new_key()?).map_err(key_error)?,
    };
    session.promote_pending(&revision).map_err(key_error)
}

/// The database key for short-lived connections ([`open_keyed`]) beside the writer: the key that
/// opened the database this process holds, else the stored primary key. It never mints one.
pub fn current_key() -> Result<Key, String> {
    if let Some(key) = store_lock::opened_key(None) {
        return Ok(key);
    }
    let key_store = key_store()?;
    let mut session = key_store.lock_rotation(WAIT).map_err(key_error)?;
    session
        .read_primary()
        .map_err(key_error)?
        .ok_or_else(|| "no database key is stored".to_string())
}

fn store_config(
    db_path: &Path,
    key_store: Arc<dyn ProtectedKeyStore>,
    create: bool,
) -> EncryptedStoreConfig {
    let transition = TransitionOptions {
        acquire_timeout: WAIT,
        label: crate::host::host().app_slug().to_string(),
        ..TransitionOptions::default()
    };
    let config = EncryptedStoreConfig::new(base_options(db_path), key_store)
        .with_create_if_missing(create)
        .with_transition(transition);
    crate::host::host()
        .legacy_staging_accounts()
        .into_iter()
        .fold(config, EncryptedStoreConfig::with_legacy_staging_account)
}
/// Post-key steps of `open_at`: foreign keys, gated migration, runtime
/// schema. No checkpoint runs here. `key` is the cipher key that opened `conn`
/// (the pre-migration backup is encrypted with it).
fn finish_open(conn: Connection, db_path: &Path, key: &str) -> Result<OpenResult, String> {
    // A refused folder check (test-job process) is treated as the real folder.
    let kind = data_dir::data_dir_checked().map_or(data_dir::DirKind::Default, |(_, k)| k);
    let policy = migration_gate::GatePolicy::for_this_build(kind);
    finish_open_with(conn, db_path, key, &policy)
}

/// [`finish_open`] with the channel and folder kind injected (tests).
fn finish_open_with(
    conn: Connection,
    db_path: &Path,
    key: &str,
    policy: &migration_gate::GatePolicy,
) -> Result<OpenResult, String> {
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .map_err(|e| format!("enable fk: {e}"))?;
    migration_gate::gate_and_migrate(&conn, db_path, key, policy)?;
    ensure_runtime_schema(&conn)?;
    drop_repeated_attachment_rows(&conn)?;
    // A cleanup that fails must not keep the mail closed; the next open tries it again.
    let _ = accounts_labels::drop_orphan_recipients(&conn);
    let _ = rightkit_db::optimize_on_open(&conn);
    Ok(OpenResult {
        conn,
        path: db_path.to_string_lossy().to_string(),
        degraded: None,
    })
}
/// Connections per read pool: two general readers plus one so a search does
/// not queue behind list refreshes. The single place to change the size.
pub(crate) const READER_POOL_SIZE: usize = 3;

/// Page cache per pooled reader, KiB (32 MiB). The writer keeps 64 MiB
/// (`CacheProfile::LargeWorkingSet`); readers are halved so three of them stay
/// at ~96 MiB of cache in total.
pub(crate) const POOLED_READER_CACHE_KIB: u32 = 32 * 1024;

/// The shared open contract for the writer and the pool: SQLCipher key,
/// large-working-set cache, NORMAL durability, `analysis_limit = 400` and the
/// sqlite-vec registration through the connection-init hook. The planner
/// refresh is not run by the open itself: `finish_open_with` runs it after the
/// migration gate, and the checkpoint connection never runs it.
pub(crate) fn db_options(db_path: &Path, key: &str) -> DbOptions {
    base_options(db_path).with_passphrase(key)
}

/// [`db_options`] without the key.
fn base_options(db_path: &Path) -> DbOptions {
    // `sqlite3_auto_extension` only affects connections opened after it runs,
    // so register before the first open as well as from the init hook.
    semantic::vec_ext::ensure_registered();
    let mut opts = DbOptions::new(db_path).without_optimize_on_open();
    opts.profile = CacheProfile::LargeWorkingSet;
    opts.durability = DurabilityProfile::Normal;
    opts.init = Some(std::sync::Arc::new(|conn| {
        semantic::vec_ext::ensure_registered();
        conn.execute_batch("PRAGMA analysis_limit = 400;")
    }));
    opts
}

/// Open one keyed writer connection to `db_path` with the store's open contract (SQLCipher key,
/// cache profile, durability, sqlite-vec) and verify the key decrypts the file (or initialises a
/// fresh one). No lifetime lock, migration or runtime schema is applied: for short-lived
/// maintenance connections (a checkpoint) beside the long-lived writer from [`open_at`].
pub fn open_keyed(db_path: &Path, key: &str) -> Result<Connection, String> {
    db_options(db_path, key)
        .open_writer()
        .map_err(|e| format!("open database: {e}"))
}

/// Build the UI read pool: read-only readers with the pooled cache size. The
/// first connection opens now so an unavailable DB/key is reported here; the
/// rest open lazily. Returns None when the database/key isn't available
/// (callers fall back to the writer). The pool carries the key that opened
/// the database (see [`current_key`]); key rotation closes the pool and builds a new one.
pub fn open_read_pool(db_path: &str) -> Option<ReadPool> {
    let key = match store_lock::opened_key(Some(Path::new(db_path))) {
        Some(key) => key,
        None => current_key().ok()?,
    };
    db_options(Path::new(db_path), &key)
        .open_read_pool_with(
            READER_POOL_SIZE,
            ReadPoolOptions::new()
                .with_read_only(true)
                .with_reader_cache_kib(POOLED_READER_CACHE_KIB),
        )
        .ok()
}

/// Truncate the WAL back into the main DB file. Called at sync-PASS boundaries
/// (after the writer lock/txn for the pass has been released) and at
/// quit/lock (NOT at open: see `open_at`), so the WAL can't grow unbounded: the app keeps a
/// long-lived reader connection whose snapshot can starve SQLite's automatic
/// checkpoint, and a multi-MB WAL is both slow and the condition under which a
/// reader once observed a transient SQLITE_CORRUPT mid-sync ("database disk
/// image is malformed" on search, 2026-05-25). TRUNCATE reclaims everything
/// past the oldest reader. Best-effort — never fails a sync. This can wait on
/// readers for up to the busy timeout, so callers are quiescent boundaries only.
///
/// NOTE (L4, 2026-07-04): this is intentionally NOT called after every small
/// write anymore — paying TRUNCATE inside a held writer lock on every batch
/// extended the critical section and was a contributor to the "Not
/// Responding" freeze. The WAL-bounded-after-every-sync-pass invariant is
/// unconditional; per-batch/per-small-write callers instead pay only a
/// size-gated PASSIVE checkpoint (`rightkit_db::checkpoint_if_wal_larger_than`).
pub fn checkpoint_wal(conn: &Connection) {
    let _ = rightkit_db::checkpoint_truncate(conn);
}
/// How [`rekey`] treats the key it replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RekeyOptions {
    /// Keep the replaced key in the key store's recovery slot (the default), for another copy of
    /// this database that shares the same key storage. Only one earlier key is kept. `false`
    /// clears the slot.
    pub retain_previous: bool,
    /// Allow the rotation to destroy a different earlier key already in the recovery slot.
    /// Default `false`: the rotation is refused and nothing changes, so a second rotation with
    /// the default options is refused. Set it only when no copy of the database needs that key.
    pub drop_retained: bool,
}

impl Default for RekeyOptions {
    fn default() -> Self {
        Self {
            retain_previous: true,
            drop_retained: false,
        }
    }
}

/// Rotate the SQLCipher key of the database at `db_path`, whose writer is `writer`.
///
/// The writer is closed and this process's shared store lock dropped for the rotation, then the
/// database is reopened into `writer` with whatever key is canonical, after success and after
/// failure. Close every other connection (read pools included) first. `writer` is left `None`
/// only when the reopen failed, and the error says so. `Ok(Some(reason))` means the key was
/// changed and the reopen was degraded (see [`OpenResult::degraded`]).
pub fn rekey(
    writer: &mut Option<Connection>,
    db_path: &Path,
    options: RekeyOptions,
) -> Result<Option<String>, String> {
    if writer.is_none() {
        return Err("rekey failed (db unchanged): the database is not open".to_string());
    }
    // A missing file must not reach the reopen below, which would create an empty database.
    if database_absent(db_path)? {
        return Err("rekey failed: the database file is not there".to_string());
    }
    let new_key = new_key()?;
    // Built before the writer closes, so a store that cannot be built leaves the database open.
    let key_store = key_store()?;
    drop(writer.take());
    store_lock::release();
    let rotated = rotate(db_path, key_store, &new_key, options);
    let reopened = open_at(db_path.to_path_buf()).map(|opened| {
        *writer = Some(opened.conn);
        opened.degraded
    });
    match (rotated, reopened) {
        (Ok(()), Ok(degraded)) => Ok(degraded),
        (Err(rotation), Ok(None)) => Err(rotation),
        (Err(rotation), Ok(Some(degraded))) => Err(format!(
            "{rotation}; the database reopened degraded: {degraded}"
        )),
        (Ok(()), Err(open)) => Err(format!(
            "the database key was changed, but the database could not be reopened: {open}"
        )),
        (Err(rotation), Err(open)) => Err(format!(
            "{rotation}; the database could not be reopened: {open}"
        )),
    }
}

fn rotate(
    db_path: &Path,
    key_store: Arc<dyn ProtectedKeyStore>,
    new_key: &Key,
    options: RekeyOptions,
) -> Result<(), String> {
    let config = store_config(db_path, key_store, false);
    let store =
        EncryptedStore::open(config).map_err(|e| format!("rekey failed (db unchanged): {e}"))?;
    if store.degraded().is_some() {
        // `rotate_key` refuses, with the reason, if this does not finish the cleanup.
        let _ = store.recover_rotation();
    }
    let mut request = RotationRequest::new(new_key.as_str());
    if options.retain_previous {
        request = request.retaining_previous();
    }
    if options.drop_retained {
        request = request.dropping_retained();
    }
    match store.rotate_key(request) {
        RotationReport::Committed | RotationReport::CommittedCleanupPending { .. } => Ok(()),
        RotationReport::NotCommitted {
            error: LifecycleError::RetainedKeyConflict,
            ..
        } => Err(
            "The key was not changed: the key from the last change is still kept for another copy of this mailbox."
                .to_string(),
        ),
        RotationReport::NotCommitted { error, .. } => {
            Err(format!("rekey failed (db unchanged): {error}"))
        }
        RotationReport::Indeterminate { detail } => Err(format!(
            "rekey outcome unknown (both keys are kept for recovery): {detail}"
        )),
        _ => Err("rekey outcome not recognised; recovery decides on the next open".to_string()),
    }
}
/// True if `table` already has a column named `column`. Lets us make
/// `ALTER TABLE … ADD COLUMN` (which has no `IF NOT EXISTS`) idempotent. Table
/// and column are hardcoded literals at every call site — never user input.
pub fn count_tables(conn: &Connection) -> Result<i64, String> {
    conn.query_row(
        "
        SELECT count(*)
        FROM sqlite_master
        WHERE type IN ('table','view')
          AND name IN (
            'accounts',
            'labels',
            'threads',
            'messages',
            'message_bodies',
            'attachments',
            'sync_state',
            'aliases',
            'drafts',
            'outbox',
            'fts_messages',
            'ai_summaries',
            'settings',
            'audit_log',
            'thread_labels',
            'snoozes',
            'contacts_cache'
          )
        ",
        [],
        |r| r.get(0),
    )
    .map_err(|e| format!("count tables: {e}"))
}
pub fn count_accounts(conn: &Connection) -> Result<i64, String> {
    conn.query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))
        .map_err(|e| format!("count accounts: {e}"))
}
/// Unix milliseconds now (`rightkit-search`'s `values::now_ms`).
pub use rightkit_search::values::now_ms;
/// Run `work` inside a write transaction that reserves the writer slot up front
/// (`rightkit_db::write_txn_unchecked`), rolling back on error.
fn in_txn<T>(conn: &Connection, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let tx = rightkit_db::write_txn_unchecked(conn).map_err(|e| format!("begin: {e}"))?;
    // An error returns before `commit`; dropping `tx` rolls the transaction back.
    let done = work()?;
    tx.commit().map_err(|e| format!("commit: {e}"))?;
    Ok(done)
}
/// The labels to store for a fetched message. `MUTED` is local only, so Google's labels never carry
/// it: a message of a muted thread, stored or new, gets it again. Google's `INBOX` is dropped only
/// where this store holds the message out itself: a new message of a muted thread (marked, so it
/// stays out until unmute), or a removal Gmail has not taken yet. Otherwise it is a move made in
/// Gmail and is kept, as it is once the thread is back in the inbox here.
fn synced_labels(
    conn: &Connection,
    account_id: &str,
    message: &FetchedMessage,
) -> Result<String, String> {
    let (muted, in_inbox): (bool, bool) = conn
        .prepare_cached(
            "SELECT COALESCE(MAX(je.value = 'MUTED'), 0), COALESCE(MAX(je.value = 'INBOX'), 0)
               FROM messages m, json_each(COALESCE(m.label_ids, '[]')) je
              WHERE m.account_id = ?1 AND m.thread_id = ?2",
        )
        .and_then(|mut stmt| {
            stmt.query_row(params![account_id, message.thread_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
        })
        .map_err(|e| format!("read muted thread: {e}"))?;
    let mut labels: Vec<&str> = message.label_ids.iter().map(String::as_str).collect();
    if muted {
        let key = accounts_labels::held_reply_key(account_id, &message.id);
        let mut held = false;
        let mut removing = false;
        if !in_inbox && labels.contains(&"INBOX") {
            held = get_setting(conn, &key)?.is_some();
            if !held {
                let stored = conn
                    .prepare_cached(
                        "SELECT EXISTS(SELECT 1 FROM messages WHERE account_id = ?1 AND id = ?2)",
                    )
                    .and_then(|mut stmt| {
                        stmt.query_row(params![account_id, message.id], |r| r.get::<_, bool>(0))
                    })
                    .map_err(|e| format!("read muted message: {e}"))?;
                if stored {
                    removing = pending_ops::inbox_removal_queued(
                        conn,
                        account_id,
                        &message.thread_id,
                        &message.id,
                    )?;
                } else {
                    set_setting(conn, &key, &message.thread_id)?;
                    held = true;
                }
            }
        }
        if !held {
            remove_setting(conn, &key)?;
        }
        labels.retain(|label| *label != "MUTED" && (!(held || removing) || *label != "INBOX"));
        labels.push("MUTED");
    }
    Ok(serde_json::to_string(&labels).unwrap_or_else(|_| "[]".into()))
}
/// Upsert messages (+ their bodies) for one account. Caller must hold a txn.
fn upsert_messages(
    conn: &Connection,
    account_id: &str,
    msgs: &[FetchedMessage],
) -> Result<(), String> {
    for m in msgs {
        let labels = synced_labels(conn, account_id, m)?;
        conn.execute(
            "INSERT INTO messages
               (account_id, id, thread_id, from_addr, from_name, to_addrs, cc_addrs,
                reply_to, list_unsubscribe, subject, snippet, internal_date,
                label_ids, unread, has_attachments, auth_results,
                size_estimate, rfc822_message_id)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
             ON CONFLICT(account_id, id) DO UPDATE SET
               to_addrs = excluded.to_addrs,
               cc_addrs = excluded.cc_addrs,
               reply_to = excluded.reply_to,
               list_unsubscribe = excluded.list_unsubscribe,
               snippet = excluded.snippet,
               label_ids = excluded.label_ids,
               unread = excluded.unread,
               has_attachments = CASE
                 WHEN excluded.has_attachments = 1 THEN 1
                 ELSE has_attachments
               END,
               auth_results = COALESCE(excluded.auth_results, auth_results),
               size_estimate = COALESCE(excluded.size_estimate, size_estimate),
               rfc822_message_id = COALESCE(excluded.rfc822_message_id, rfc822_message_id)",
            params![
                account_id,
                m.id,
                m.thread_id,
                m.from_addr,
                m.from_name,
                m.to_addrs,
                m.cc_addrs,
                m.reply_to,
                m.list_unsubscribe,
                m.subject,
                m.snippet,
                m.internal_date,
                labels,
                m.unread as i64,
                m.has_attachments as i64,
                m.auth_results,
                m.size_estimate,
                m.rfc822_message_id,
            ],
        )
        .map_err(|e| format!("insert message: {e}"))?;
        // L10: keep message_recipients in lock-step with every upsert (not
        // just the one-time migration backfill) — see db/recipients.rs.
        // FetchedMessage carries no bcc_addrs field (Gmail's metadata
        // fetch never surfaces Bcc for received/synced mail), so that slot
        // is always empty here; the messages.bcc_addrs column itself is
        // populated only by the send path, and this is additive metadata
        // derived from whatever the messages table already holds.
        let recipient_rows = recipients::recipient_rows_for(
            &m.from_addr,
            &m.from_name,
            &m.to_addrs,
            &m.cc_addrs,
            "",
        );
        recipients::replace_message_recipients(conn, account_id, &m.id, &recipient_rows)?;
        if let Some(text) = &m.body_plain {
            conn.execute(
                "INSERT OR REPLACE INTO message_bodies(account_id, message_id, mime_type, body)
                 VALUES(?1, ?2, 'text/plain', ?3)",
                params![account_id, m.id, text],
            )
            .map_err(|e| format!("insert body(text): {e}"))?;
        }
        if let Some(html) = &m.body_html {
            conn.execute(
                "INSERT OR REPLACE INTO message_bodies(account_id, message_id, mime_type, body)
                 VALUES(?1, ?2, 'text/html', ?3)",
                params![account_id, m.id, html],
            )
            .map_err(|e| format!("insert body(html): {e}"))?;
        }
        if !m.attachments.is_empty() {
            let rows: Vec<AttachmentRow<'_>> = m
                .attachments
                .iter()
                .map(|a| AttachmentRow {
                    attachment_id: &a.attachment_id,
                    filename: &a.filename,
                    mime_type: &a.mime_type,
                    size: a.size,
                    content_id: a.content_id.as_deref(),
                })
                .collect();
            store_attachment_rows(conn, account_id, &m.id, &rows)?;
        }
    }
    Ok(())
}
struct AttachmentRow<'a> {
    attachment_id: &'a str,
    filename: &'a str,
    mime_type: &'a str,
    size: i64,
    content_id: Option<&'a str>,
}

/// Store a fetched listing. Gmail issues new attachment ids on every fetch of the same message, so
/// the first rows are kept: a second set would duplicate them and orphan the cached bytes. Kept rows
/// from before schema 23 only gain their Content-ID, matched by name, type and size in listing
/// order. A stored empty Content-ID means "none"; NULL means "never recorded".
fn store_attachment_rows(
    conn: &Connection,
    account_id: &str,
    message_id: &str,
    rows: &[AttachmentRow<'_>],
) -> Result<(), String> {
    let failed = |e: rightkit_db::rusqlite::Error| format!("store attachments: {e}");
    if list_message_attachments(conn, account_id, message_id)?.is_empty() {
        for a in rows {
            conn.execute(
                "INSERT OR REPLACE INTO attachments
                   (account_id, message_id, attachment_id, filename, mime_type, size, content_id)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    account_id,
                    message_id,
                    a.attachment_id,
                    a.filename,
                    a.mime_type,
                    a.size,
                    a.content_id.unwrap_or("")
                ],
            )
            .map_err(failed)?;
        }
        return Ok(());
    }
    if !attachment_content_ids_unknown(conn, account_id, message_id)? {
        return Ok(());
    }
    for a in rows {
        conn.execute(
            "UPDATE attachments SET content_id = ?6
              WHERE rowid = (
                SELECT rowid FROM attachments
                 WHERE account_id = ?1 AND message_id = ?2 AND content_id IS NULL
                   AND COALESCE(filename, '') = ?3 AND COALESCE(mime_type, '') = ?4
                   AND COALESCE(size, 0) = ?5
                 ORDER BY rowid LIMIT 1)",
            params![
                account_id,
                message_id,
                a.filename,
                a.mime_type,
                a.size,
                a.content_id.unwrap_or("")
            ],
        )
        .map_err(failed)?;
    }
    // A row the listing no longer matches has nothing to learn: do not ask Gmail again.
    conn.execute(
        "UPDATE attachments SET content_id = ''
          WHERE account_id = ?1 AND message_id = ?2 AND content_id IS NULL",
        params![account_id, message_id],
    )
    .map_err(failed)?;
    Ok(())
}

/// Whether a stored row predates the Content-ID column, so its listing has to be fetched once more.
pub fn attachment_content_ids_unknown(
    conn: &Connection,
    account_id: &str,
    message_id: &str,
) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM attachments
          WHERE account_id = ?1 AND message_id = ?2 AND content_id IS NULL)",
        params![account_id, message_id],
        |r| r.get(0),
    )
    .map_err(|e| format!("list attachments: {e}"))
}
/// Earlier versions stored a message's attachments again under new ids on each fetch. Such rows
/// cannot be told from two real files with the same name, type and size, so, once, every message
/// holding a repeat loses its rows and its next listing is fetched and stored again.
fn drop_repeated_attachment_rows(conn: &Connection) -> Result<(), String> {
    const DONE: &str = "attachment_rows_repaired";
    if get_setting(conn, DONE)?.is_some() {
        return Ok(());
    }
    in_txn(conn, || {
        conn.execute(
            "DELETE FROM attachments
              WHERE (account_id, message_id) IN (
                SELECT account_id, message_id FROM attachments
                 GROUP BY account_id, message_id, filename, mime_type, size
                HAVING COUNT(*) > 1)",
            [],
        )
        .map_err(|e| format!("repair attachments: {e}"))?;
        set_setting(conn, DONE, "1")
    })
}
/// The locally stored attachments of a message.
pub fn list_message_attachments(
    conn: &Connection,
    account_id: &str,
    message_id: &str,
) -> Result<Vec<AttachmentMeta>, String> {
    let failed = |e: rightkit_db::rusqlite::Error| format!("list attachments: {e}");
    let mut stmt = conn
        .prepare_cached(
            "SELECT attachment_id, COALESCE(filename, ''), COALESCE(mime_type, ''),
                    COALESCE(size, 0), NULLIF(content_id, ''), content_id IS NULL
               FROM attachments
              WHERE account_id = ?1 AND message_id = ?2
              ORDER BY rowid",
        )
        .map_err(failed)?;
    let rows = stmt
        .query_map(params![account_id, message_id], |r| {
            Ok(AttachmentMeta {
                attachment_id: r.get(0)?,
                filename: r.get(1)?,
                mime_type: r.get(2)?,
                size: r.get(3)?,
                content_id: r.get(4)?,
                content_id_unknown: r.get(5)?,
            })
        })
        .map_err(failed)?;
    rows.collect::<Result<_, _>>().map_err(failed)
}
/// Keep a listing fetched from Gmail for a stored message, so it opens offline: added when the
/// message has none, else used to fill in Content-IDs never recorded.
pub fn save_message_attachments(
    conn: &Connection,
    account_id: &str,
    message_id: &str,
    attachments: &[AttachmentMeta],
) -> Result<(), String> {
    let stored: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE account_id = ?1 AND id = ?2)",
            params![account_id, message_id],
            |r| r.get(0),
        )
        .map_err(|e| format!("list attachments: {e}"))?;
    if !stored {
        return Ok(());
    }
    let rows: Vec<AttachmentRow<'_>> = attachments
        .iter()
        .map(|a| AttachmentRow {
            attachment_id: &a.attachment_id,
            filename: &a.filename,
            mime_type: &a.mime_type,
            size: a.size,
            content_id: a.content_id.as_deref(),
        })
        .collect();
    store_attachment_rows(conn, account_id, message_id, &rows)
}
/// Delete message rows (+ bodies) by id. Caller must hold a txn; rollups are
/// rebuilt afterward by rebuild_rollups.
fn delete_message_rows(conn: &Connection, account_id: &str, ids: &[String]) -> Result<(), String> {
    for id in ids {
        // Index maintenance by rowid; must run BEFORE the messages row is
        // deleted or the rowid can no longer be resolved (db/fts_index.rs).
        fts_index::remove_message(conn, account_id, id)?;
        // Same for the vector: a freed rowid may be reused by a later message.
        semantic::invalidate::remove_message_vector(conn, account_id, id)?;
        conn.execute(
            "DELETE FROM messages WHERE account_id = ?1 AND id = ?2",
            params![account_id, id],
        )
        .map_err(|e| format!("delete message: {e}"))?;
        conn.execute(
            "DELETE FROM attachments WHERE account_id = ?1 AND message_id = ?2",
            params![account_id, id],
        )
        .map_err(|e| format!("delete attachments: {e}"))?;
        conn.execute(
            "DELETE FROM message_bodies WHERE account_id = ?1 AND message_id = ?2",
            params![account_id, id],
        )
        .map_err(|e| format!("delete body: {e}"))?;
    }
    recipients::delete_message_recipients(conn, account_id, ids)
}
/// Ensure every connected account is on the local-indexing path. For each
/// account that does not yet have a `full_archive:<id>` flag set, arm
/// `download_all_active:<id> = "1"`. Idempotent: re-arming an active job or a
/// already-finished archive is a no-op. Called once on app startup so local
/// search becomes complete without a manual button click.
pub fn ensure_local_indexing(conn: &Connection) -> Result<(), String> {
    let accounts = crate::db::accounts_labels::list_accounts(conn)?;
    for acct in accounts {
        let id = acct.id;
        if get_setting(conn, &format!("full_archive:{id}"))?.as_deref() != Some("1") {
            set_setting(conn, &format!("download_all_active:{id}"), "1")?;
        }
    }
    Ok(())
}
// Schema SQL + version live in `db_schema` (T24 decomposition slice).
use crate::db_schema::{
    SCHEMA_V1, SCHEMA_V10, SCHEMA_V11, SCHEMA_V12, SCHEMA_V13, SCHEMA_V14, SCHEMA_V2, SCHEMA_V3,
    SCHEMA_V4, SCHEMA_V5, SCHEMA_V6, SCHEMA_V7, SCHEMA_V8, SCHEMA_V9, SCHEMA_VERSION,
};
#[cfg(test)]
mod tests;
