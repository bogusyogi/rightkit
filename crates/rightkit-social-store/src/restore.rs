//! Restore of the store, and the shared store lock that fences it.
//!
//! `store.restore` verifies the backup, stages a copy next to the live store, migrates and checks the staged
//! copy BEFORE touching the live store, then hands it to `rightkit_db::restore_database_locked` (journal,
//! previous store kept at `<db>.pre-restore-<ms>`, placement, the `verify_live` check, rollback on failure) and
//! writes a receipt. [`StoreBackups::recover_interrupted`] finishes a crashed restore at startup.
//! `store.restore_receipts` lists the receipts, newest first.
//!
//! The live store is never deleted. A bad backup is refused before anything moves; a failed restore leaves the
//! previous store at its own path, or reports `restore_failed` with both paths.
//!
//! The restore holds `rightkit_db::StoreLock::exclusive`; every process must hold `StoreLock::shared`
//! ([`StoreBackups::hold_shared`]) while it has the store open for the fence to bind it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rightkit_db::rusqlite::ErrorCode;
use rightkit_db::{DbError, DbOptions, IntegrityCheck, MigrateOptions, RestoreOptions, StoreLock};
use rightkit_social_publish::calendar_time as time;
use serde_json::Value;

use crate::backup::{
    backup_dir, bad, fail, first_count_difference, internal, invalid, io_fail, path_text, present,
    remove_with_sidecars, restore_failed, schema_version_of, table_counts, verify_snapshot,
    with_suffix, write_atomic, Loaded,
};
use crate::open::attach_ledger;
use crate::schema::{self, SCHEMA_VERSION};
use crate::wire::{
    StoreRestoreInput, StoreRestoreOutput, StoreRestoreReceipt, StoreRestoreReceiptsOutput,
};
use crate::{Fail, StoreBackups};

const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];

/// A staged copy left by a crashed restore is reclaimed after this long.
const STALE_STAGING: Duration = Duration::from_secs(600);

fn is_busy(e: &DbError) -> bool {
    matches!(e, DbError::Sqlite(inner) if sqlite_busy(inner))
}

fn sqlite_busy(e: &rightkit_db::rusqlite::Error) -> bool {
    matches!(
        e,
        rightkit_db::rusqlite::Error::SqliteFailure(failure, _)
            if matches!(failure.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

fn store_busy(live: &Path) -> Fail {
    fail(
        "store_busy",
        format!(
            "another process holds a write lock on {}; stop the daemon and the app, then retry",
            live.display()
        ),
    )
}

/// Before anything moves: refuse a store another process is writing, fold the WAL into the main file, and
/// read the schema version. An unreadable live store is allowed (replacing it is the point); its version is
/// then absent.
fn preflight_live(live: &Path) -> Result<Option<i64>, Fail> {
    if !present(live) {
        return Ok(None);
    }
    let mut options = DbOptions::new(live.to_path_buf());
    options.busy_timeout = Duration::from_millis(1500);
    let conn = match options.open_existing_writer() {
        Ok(conn) => conn,
        Err(e) if is_busy(&e) => return Err(store_busy(live)),
        Err(_) => return Ok(None),
    };
    // The reserved writer slot (BEGIN IMMEDIATE) is the busy probe; the transaction rolls back when dropped.
    match rightkit_db::write_txn_unchecked(&conn) {
        Ok(tx) => drop(tx),
        Err(e) if is_busy(&e) => return Err(store_busy(live)),
        Err(_) => {}
    }
    let version = schema_version_of(&conn).ok();
    let _ = rightkit_db::checkpoint_truncate(&conn);
    Ok(version)
}

/// True when the owner's exclusive create reports that the name is taken.
fn staging_taken(e: &rightkit_fs::FsError) -> bool {
    matches!(e, rightkit_fs::FsError::AlreadyExists(_))
        || e.kind() == Some(std::io::ErrorKind::AlreadyExists)
}

/// Create the staging file exclusively and owner-only (`rightkit_fs::create_private_new`: 0600 / owner-only DACL from
/// the instant it exists, no symlink followed). A leftover from a crashed restore is reclaimed once it is old.
fn claim_staging(staging: &Path) -> Result<(), Fail> {
    for attempt in 0..2 {
        match rightkit_fs::create_private_new(staging) {
            Ok(_) => return Ok(()),
            Err(e) if staging_taken(&e) && attempt == 0 => {
                let age = fs::metadata(staging)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| SystemTime::now().duration_since(t).ok());
                if age.is_some_and(|a| a > STALE_STAGING) {
                    remove_with_sidecars(staging);
                } else {
                    return Err(in_progress(staging));
                }
            }
            Err(e) if staging_taken(&e) => return Err(in_progress(staging)),
            Err(e) => {
                return Err(fail(
                    "io_error",
                    format!("create {}: {e}", staging.display()),
                ))
            }
        }
    }
    Err(in_progress(staging))
}

fn in_progress(staging: &Path) -> Fail {
    fail(
        "restore_in_progress",
        format!(
            "{} exists: another restore is running, or a crashed one left it (it is reclaimed after ten minutes)",
            staging.display()
        ),
    )
}

/// The staged copy, already migrated and checked.
struct Staged {
    schema_after: i64,
    counts_after: BTreeMap<String, i64>,
}

/// After a clean close the staged file stands alone. A leftover `-shm` is only an index and goes; a
/// non-empty `-wal` or `-journal` would hold unchecked content, so it stops the restore.
fn clear_staged_sidecars(staging: &Path) -> Result<(), String> {
    for suffix in SIDECARS {
        let path = with_suffix(staging, suffix);
        match fs::metadata(&path) {
            Ok(meta) if suffix == "-shm" || meta.len() == 0 => {
                fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
            }
            Ok(_) => {
                return Err(format!(
                    "the staged copy left a non-empty {}",
                    path.display()
                ))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("stat {}: {e}", path.display())),
        }
    }
    Ok(())
}

/// Map a restore failure to `restore_failed`, naming where the previous store and any set-aside copy are.
fn restore_error(e: DbError) -> Fail {
    match e {
        DbError::RestoreFailed {
            message,
            previous,
            failed_copy,
            rolled_back,
        } => {
            let shown = |p: &Option<PathBuf>| {
                p.as_deref()
                    .map_or_else(|| "none".to_string(), |p| p.display().to_string())
            };
            let state = if rolled_back {
                "the previous store was put back"
            } else {
                "rollback incomplete; the next start recovers it"
            };
            restore_failed(format!(
                "{message}; {state}; previous store: {}; restored copy set aside at: {}",
                shown(&previous),
                shown(&failed_copy)
            ))
        }
        other => restore_failed(format!("{other}; the live store was not touched")),
    }
}

/// `YYYYMMDDTHHMMSSZ`, safe in a file name on every platform.
fn compact(stamp: &str) -> String {
    stamp.chars().filter(char::is_ascii_alphanumeric).collect()
}

/// The shared store lock this process holds while it has the store open (see [`StoreBackups::hold_shared`]).
static HELD: std::sync::Mutex<Option<StoreLock>> = std::sync::Mutex::new(None);

fn store_lock_options() -> rightkit_fs::LockOptions {
    rightkit_fs::LockOptions::wait(Duration::from_millis(1500))
}

/// The restore journal `rightkit_db::restore_database_locked` writes beside the live store while a restore is in
/// flight (rightkit-db `restore.rs` `journal_path`: `<db>.restore-journal`; the owner keeps it private, so the name is
/// repeated here, see `journal_name_matches_the_owner` in tests.rs).
const RESTORE_JOURNAL_SUFFIX: &str = ".restore-journal";

pub(crate) fn restore_journal(live: &Path) -> PathBuf {
    with_suffix(live, RESTORE_JOURNAL_SUFFIX)
}

impl StoreBackups {
    /// `<db file>.restore-staging` beside the live store.
    fn staging_path(&self, root: &Path) -> PathBuf {
        root.join(format!("{}.restore-staging", self.store.db_file))
    }

    fn stage_snapshot(&self, staging: &Path, loaded: &Loaded) -> Result<Staged, Fail> {
        claim_staging(staging)?;
        match self.stage_into(staging, loaded) {
            Ok((schema_after, counts_after)) => Ok(Staged {
                schema_after,
                counts_after,
            }),
            Err(message) => {
                remove_with_sidecars(staging);
                Err(restore_failed(format!(
                    "{message}; the live store was not touched"
                )))
            }
        }
    }

    /// Copy the verified snapshot to `staging`, prove the copy is byte-identical, then migrate it with the
    /// normal migration path and check it. Nothing here touches the live store.
    fn stage_into(
        &self,
        staging: &Path,
        loaded: &Loaded,
    ) -> Result<(i64, BTreeMap<String, i64>), String> {
        // One owner call: copy, hash the source, compare it with the manifest digest, re-read the written copy and
        // compare again, flush it, and publish it atomically over the claimed (empty) staging file, owner-only.
        let expected = loaded
            .manifest
            .digest
            .strip_prefix("sha256:")
            .unwrap_or(&loaded.manifest.digest);
        let options = rightkit_fs::AtomicWriteOptions {
            private: true,
            ..rightkit_fs::AtomicWriteOptions::default()
        };
        rightkit_fs::copy_verified(&loaded.snapshot, staging, options, Some(expected)).map_err(
            |e| {
                format!(
                    "copy the snapshot to {} and verify it against the manifest digest: {e}",
                    staging.display()
                )
            },
        )?;
        let mut options = DbOptions::new(staging.to_path_buf());
        options.foreign_keys = true;
        options.integrity = IntegrityCheck::Full;
        let migrate = MigrateOptions {
            backup: false,
            ..MigrateOptions::default()
        };
        // The ledger's tables belong to `rightkit-spend`; create them in the staged copy as [`crate::ChannelStore::open`] does.
        let mut ledger_options = DbOptions::new(staging.to_path_buf());
        ledger_options.foreign_keys = true;
        attach_ledger(&ledger_options).map_err(|(code, m)| format!("{code}: {m}"))?;
        let (conn, _report) = options
            .open_writer_migrated(&schema::migrations(self.store.publish_jobs), &migrate)
            .map_err(|e| {
                format!("open and migrate the staged copy (or it fails its integrity check): {e}")
            })?;
        let schema_after = schema_version_of(&conn)?;
        if schema_after != SCHEMA_VERSION {
            return Err(format!(
                "the staged copy is at schema {schema_after}, this engine expects {SCHEMA_VERSION}"
            ));
        }
        // What was approved when the backup was made may have been posted since, and the backup cannot say. No
        // approval is carried over: a queued job is cancelled before it writes and nothing new is queued until a
        // person approves the entry again.
        conn.execute(
            "UPDATE calendar_entries SET approval_state = 'invalidated' WHERE approval_state = 'approved'",
            [],
        )
        .map_err(|e| format!("withdraw the approvals in the staged copy: {e}"))?;
        let counts = table_counts(&conn).map_err(|(_, m)| m)?;
        let _ = rightkit_db::checkpoint_truncate(&conn);
        drop(conn);
        clear_staged_sidecars(staging)?;
        Ok((schema_after, counts))
    }

    /// Open the placed store through the normal path and check it against what was staged.
    fn verify_live(&self, root: &Path, staged: &Staged) -> Result<(), String> {
        let (conn, _report) = self
            .store
            .open(root)
            .map_err(|(code, m)| format!("{code}: {m}"))?;
        let mut check = DbOptions::new(self.store.db_path(root));
        check.integrity = IntegrityCheck::Full;
        check
            .open_read_only()
            .map_err(|e| format!("the placed store fails its integrity check: {e}"))?;
        let version = schema_version_of(&conn)?;
        if version != staged.schema_after {
            return Err(format!(
                "the restored store is at schema {version}, expected {}",
                staged.schema_after
            ));
        }
        let counts = table_counts(&conn).map_err(|(_, m)| m)?;
        if let Some(difference) = first_count_difference(&staged.counts_after, &counts) {
            return Err(format!("row count mismatch: {difference}"));
        }
        let _ = rightkit_db::checkpoint_truncate(&conn);
        Ok(())
    }

    /// Finish a restore a crash left half done (`rightkit_db::recover_interrupted_restore`). Call it before
    /// the store is first opened at startup. Returns a note when it acted.
    pub fn recover_interrupted(&self, root: &Path) -> Result<Option<String>, Fail> {
        let options = DbOptions::new(self.store.db_path(root));
        let lock = rightkit_fs::LockOptions::wait(Duration::from_millis(1500));
        match rightkit_db::recover_interrupted_restore(&options, &lock) {
            Ok(None) => Ok(None),
            Ok(Some(rightkit_db::InterruptedRestore::PutBack { from })) => Ok(Some(format!(
                "the previous store was put back from {}",
                from.display()
            ))),
            Ok(Some(rightkit_db::InterruptedRestore::KeptPlaced { previous })) => {
                Ok(Some(format!(
                    "the restored store stays; the previous store is kept at {}",
                    previous.display()
                )))
            }
            Err(e) => Err(fail("restore_recovery_failed", e.to_string())),
        }
    }

    fn take_shared(&self, store: &Path) -> Result<StoreLock, Fail> {
        StoreLock::shared(&self.store.db_path(store), &store_lock_options()).map_err(|e| {
            (
                "store_busy",
                format!("the store is locked by a restore or another process: {e}"),
            )
        })
    }

    /// Take `StoreLock::shared` and, only when a restore journal says a restore was left half done, finish it under the
    /// exclusive lock first. The shared lock comes first and is the common, no-journal path: it never waits on another
    /// process that is also running (shared locks coexist), so a CLI command or doctor starts while the daemon or the
    /// shell's engine holds the store. Recovery is the rare path: the shared lock is dropped, `recover_interrupted`
    /// takes the exclusive lock (refused while another process holds shared, which is correct: a crashed restore is
    /// only finished when nothing else has the store open), and the shared lock is taken again and the journal checked
    /// again. Bounded: three rounds, then `restore_recovery_failed`.
    fn shared_recovering(&self, store: &Path) -> Result<(StoreLock, Option<String>), Fail> {
        let live = self.store.db_path(store);
        let mut note = None;
        for _ in 0..3 {
            let lock = self.take_shared(store)?;
            if !restore_journal(&live).exists() {
                return Ok((lock, note));
            }
            drop(lock);
            if let Some(done) = self.recover_interrupted(store)? {
                note = Some(done);
            }
        }
        Err(fail(
            "restore_recovery_failed",
            format!(
                "the restore journal {} is still present after recovery",
                restore_journal(&live).display()
            ),
        ))
    }

    /// Hold `StoreLock::shared` for the life of this process (finishing an interrupted restore first, see
    /// `shared_recovering`), so a restore's exclusive lock (in another process) fences it. Every process that opens
    /// the store (the shell's engine, a CLI command, doctor, the daemon) calls this once before its first open. Returns
    /// the recovery note when it acted.
    pub fn hold_shared(&self, store: &Path) -> Result<Option<String>, Fail> {
        let (lock, note) = self.shared_recovering(store)?;
        *HELD.lock().unwrap_or_else(|e| e.into_inner()) = Some(lock);
        Ok(note)
    }

    /// `store.restore` needs the exclusive lock, which this process's own shared hold would refuse: release the hold
    /// for the restore and take it again after, whatever the outcome. A hold that cannot be retaken is a hard error:
    /// the process would otherwise keep serving with the fence silently gone. The error says whether the restore itself
    /// finished.
    pub(crate) fn store_restore(&self, root: &Path, input: Value) -> Result<Value, Fail> {
        let was_held = HELD
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .is_some();
        let result = self.store_restore_locked(root, input);
        if was_held {
            match self.take_shared(root) {
                Ok(lock) => *HELD.lock().unwrap_or_else(|e| e.into_inner()) = Some(lock),
                Err((_, why)) => {
                    let outcome = match &result {
                        Ok(_) => "the restore finished".to_string(),
                        Err((code, message)) => {
                            format!("the restore failed first ({code}: {message})")
                        }
                    };
                    return Err(fail(
                        "store_fence_lost",
                        format!("{outcome}, but this process could not take its shared store lock again ({why}); restart the engine before using the store"),
                    ));
                }
            }
        }
        result
    }

    fn store_restore_locked(&self, root: &Path, input: Value) -> Result<Value, Fail> {
        if input.get("confirm_replace") != Some(&Value::Bool(true)) {
            return Err(fail(
                "confirmation_required",
                "store.restore replaces the live store: pass confirm_replace exactly true",
            ));
        }
        let req: StoreRestoreInput =
            serde_json::from_value(input).map_err(|e| bad(format!("store.restore input: {e}")))?;
        let restored_at = time::format_instant(time::now_secs(req.now.as_deref())?);
        let dir = backup_dir(&req.dir)?;
        let loaded = self.load_backup(&dir)?;
        verify_snapshot(&loaded.snapshot, &loaded.manifest).map_err(invalid)?;
        if loaded.manifest.schema_version > SCHEMA_VERSION {
            return Err(fail(
                "schema_too_new",
                format!(
                    "the backup is at schema {}, newer than this engine's {SCHEMA_VERSION}; install a newer engine to restore it",
                    loaded.manifest.schema_version
                ),
            ));
        }
        fs::create_dir_all(root).map_err(|e| io_fail("create", root, &e))?;
        let live = self.store.db_path(root);
        // Cross-process fence (rightkit-db StoreLock): refuses while any cooperating process holds a shared guard.
        let _lock = StoreLock::exclusive(
            &live,
            &rightkit_fs::LockOptions::wait(Duration::from_millis(1500)),
        )
        .map_err(|_| store_busy(&live))?;
        let schema_before = preflight_live(&live)?;
        let staging = self.staging_path(root);
        let staged = self.stage_snapshot(&staging, &loaded)?;
        let options = DbOptions::new(live.clone());
        let verify = |_: &DbOptions| self.verify_live(root, &staged);
        let restore = RestoreOptions {
            previous_infix: ".pre-restore-",
            verify: Some(&verify),
            ..RestoreOptions::default()
        };
        // The exclusive store lock is held above; rightkit-db journals the move, keeps the previous store,
        // places the staged copy, runs the check, and rolls back on any failure.
        let outcome = rightkit_db::restore_database_locked(&options, &staging, &restore);
        remove_with_sidecars(&staging);
        let previous = outcome.map_err(restore_error)?.previous;

        let digest_part: String = loaded.manifest_digest.chars().skip(7).take(12).collect();
        let base = format!("rr-{}-{digest_part}", compact(&restored_at));
        let receipts = root.join(self.receipt_dir);
        let mut receipt_id = base.clone();
        let mut receipt_path = receipts.join(format!("{receipt_id}.json"));
        for n in 1..1000 {
            if !present(&receipt_path) {
                break;
            }
            receipt_id = format!("{base}-{n}");
            receipt_path = receipts.join(format!("{receipt_id}.json"));
        }
        let receipt = StoreRestoreReceipt {
            format: self.receipt_format.to_string(),
            receipt_id,
            restored_at,
            source_dir: path_text(&dir),
            manifest_digest: loaded.manifest_digest.clone(),
            backup_digest: loaded.manifest.digest.clone(),
            backup_created_at: loaded.manifest.created_at.clone(),
            backup_schema_version: loaded.manifest.schema_version,
            schema_before,
            schema_after: staged.schema_after,
            previous_store: previous.as_deref().map(path_text),
            table_counts_after: staged.counts_after,
        };
        let bytes = serde_json::to_vec_pretty(&receipt).map_err(internal)?;
        let written = fs::create_dir_all(&receipts)
            .map_err(|e| io_fail("create", &receipts, &e))
            .and_then(|()| write_atomic(&receipt_path, &bytes));
        if let Err((_, message)) = written {
            return Err(fail(
                "restore_receipt_failed",
                format!(
                    "the store WAS restored and checked, but the receipt could not be written ({message}); previous store: {}; receipt: {}",
                    receipt.previous_store.as_deref().unwrap_or("none"),
                    String::from_utf8_lossy(&bytes)
                ),
            ));
        }
        let out = StoreRestoreOutput {
            receipt,
            receipt_path: path_text(&receipt_path),
        };
        serde_json::to_value(&out).map_err(internal)
    }

    /// `store.restore_receipts`: every receipt, newest first.
    pub(crate) fn store_restore_receipts(&self, root: &Path) -> Result<Value, Fail> {
        let dir = root.join(self.receipt_dir);
        let mut receipts: Vec<StoreRestoreReceipt> = Vec::new();
        let mut unreadable: Vec<String> = Vec::new();
        match fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') || !name.ends_with(".json") {
                        continue;
                    }
                    let parsed = fs::read(entry.path()).ok().and_then(|bytes| {
                        serde_json::from_slice::<StoreRestoreReceipt>(&bytes).ok()
                    });
                    match parsed {
                        Some(receipt) => receipts.push(receipt),
                        None => unreadable.push(name),
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_fail("list", &dir, &e)),
        }
        receipts
            .sort_by(|a, b| (&b.restored_at, &b.receipt_id).cmp(&(&a.restored_at, &a.receipt_id)));
        unreadable.sort();
        serde_json::to_value(StoreRestoreReceiptsOutput {
            receipts,
            unreadable,
        })
        .map_err(internal)
    }
}
