//! Backup of the store: one consistent snapshot of the live database, a manifest beside it, and the checks
//! both must pass. Restore is in `restore.rs`.
//!
//! * `store.backup` takes one consistent snapshot of the live database with SQLite's online backup API
//!   (`rightkit_db::online_backup_to`, which reads through the source connection's pager, so committed
//!   WAL content is included, checks the copy, narrows it to owner-only, fsyncs it and renames it into
//!   place), describes it (schema version, per-table row counts, SHA-256), verifies it, and only then
//!   writes the manifest and reports success.
//! * `store.backup_verify` re-runs every check against the manifest.
//!
//! The file digest is streamed (`rightkit_fs::digest::sha256_file_with_len`), so there is no size cap. Private
//! atomic writes use `rightkit_fs::atomic_write_private`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use rightkit_db::rusqlite::Connection;
use rightkit_db::{DbOptions, IntegrityCheck, VersionStorage};
use rightkit_social_publish::calendar_time as time;
use serde_json::Value;

use crate::wire::{
    StoreBackupInput, StoreBackupManifest, StoreBackupOutput, StoreBackupVerifyInput,
    StoreBackupVerifyOutput,
};
use crate::{ChannelStore, Fail};

/// Every method [`StoreBackups::dispatch`] routes.
pub const METHODS: &[&str] = &[
    "store.backup",
    "store.backup_verify",
    "store.restore",
    "store.restore_receipts",
];

/// Methods that write. A dry run reports these and writes nothing.
pub const WRITE_METHODS: &[&str] = &["store.backup", "store.restore"];

/// One store's backup settings. File names and format strings are read back from existing backups and receipts,
/// so an application that already has some must pass the same values.
#[derive(Clone, Copy, Debug)]
pub struct StoreBackups {
    pub store: ChannelStore,
    /// Snapshot file name inside a backup directory.
    pub snapshot_file: &'static str,
    /// Manifest file name inside a backup directory.
    pub manifest_file: &'static str,
    /// Directory under the store directory that holds restore receipts.
    pub receipt_dir: &'static str,
    /// `format` of every manifest written and accepted.
    pub manifest_format: &'static str,
    /// `format` of every restore receipt.
    pub receipt_format: &'static str,
    /// Recorded as `engine_version` in a new manifest.
    pub engine_version: &'static str,
}

pub(crate) fn fail(code: &'static str, message: impl Into<String>) -> Fail {
    (code, message.into())
}

pub(crate) fn bad(message: impl Into<String>) -> Fail {
    fail("bad_input", message)
}

fn db_err(e: impl std::fmt::Display) -> Fail {
    fail("db_error", e.to_string())
}

pub(crate) fn invalid(message: String) -> Fail {
    fail("backup_invalid", message)
}

pub(crate) fn restore_failed(message: String) -> Fail {
    fail("restore_failed", message)
}

pub(crate) fn io_fail(what: &str, path: &Path, e: &std::io::Error) -> Fail {
    fail("io_error", format!("{what} {}: {e}", path.display()))
}

pub(crate) fn internal(e: impl std::fmt::Display) -> Fail {
    fail("internal", e.to_string())
}

pub(crate) fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `bad_input` unless `raw` is an absolute path with no `..` component. Callers pass either separator;
/// Windows verbatim paths (`\\?\`) accept only `\`, so separators are normalised first.
pub(crate) fn backup_dir(raw: &str) -> Result<PathBuf, Fail> {
    if raw.trim().is_empty() {
        return Err(bad("dir must not be empty"));
    }
    let path = PathBuf::from(raw.replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR));
    if !path.is_absolute() {
        return Err(bad(format!("dir must be an absolute path, got {raw}")));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(bad("dir must not contain .. components"));
    }
    Ok(path)
}

fn refuse_inside_store(root: &Path, dir: &Path) -> Result<(), Fail> {
    if rightkit_fs::is_within(root, dir) {
        return Err(fail(
            "backup_inside_store",
            format!(
                "dir {} is inside the live store directory {}; a backup must live outside it",
                dir.display(),
                root.display()
            ),
        ));
    }
    Ok(())
}

/// `backup_target_exists` unless the file is absent or empty.
fn refuse_existing(path: &Path) -> Result<(), Fail> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() || meta.len() > 0 => Err(fail(
            "backup_target_exists",
            format!(
                "{} already exists and is not empty; use a new directory",
                path.display()
            ),
        )),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_fail("stat", path, &e)),
    }
}

pub(crate) fn present(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

pub(crate) fn digest_of(bytes: &[u8]) -> String {
    format!("sha256:{}", rightkit_fs::digest::sha256_bytes(bytes))
}

/// `sha256:` digest and byte size of a file, streamed in chunks (`rightkit_fs::digest`), so no size cap applies.
fn file_digest(path: &Path) -> Result<(String, u64), String> {
    let (hex, len) = rightkit_fs::digest::sha256_file_with_len(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok((format!("sha256:{hex}"), len))
}

/// Owner-only atomic replace (`rightkit_fs::atomic_write_private`: private temp, fsync, rename, directory
/// sync). A failure leaves the destination as it was.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Fail> {
    rightkit_fs::atomic_write_private(path, bytes)
        .map_err(|e| fail("io_error", format!("write {}: {e}", path.display())))
}

pub(crate) fn remove_with_sidecars(path: &Path) {
    // The owner deletes the file and its -wal, -shm and -journal sidecars; `.migrating` is this store's own marker.
    let _ = rightkit_db::remove_database_files(path);
    let _ = fs::remove_file(with_suffix(path, ".migrating"));
}

/// Row count of every user table, by name.
pub(crate) fn table_counts(conn: &Connection) -> Result<BTreeMap<String, i64>, Fail> {
    let mut statement = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND substr(name, 1, 7) <> 'sqlite_' ORDER BY name",
        )
        .map_err(db_err)?;
    let names = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    let mut counts = BTreeMap::new();
    for name in names {
        let sql = format!("SELECT COUNT(*) FROM \"{}\"", name.replace('"', "\"\""));
        let n: i64 = conn.query_row(&sql, [], |row| row.get(0)).map_err(db_err)?;
        counts.insert(name, n);
    }
    Ok(counts)
}

pub(crate) fn first_count_difference(
    expected: &BTreeMap<String, i64>,
    actual: &BTreeMap<String, i64>,
) -> Option<String> {
    for (table, want) in expected {
        match actual.get(table) {
            Some(got) if got == want => {}
            Some(got) => {
                return Some(format!(
                    "table {table} has {got} rows, the manifest recorded {want}"
                ))
            }
            None => return Some(format!("table {table} is missing from the snapshot")),
        }
    }
    actual
        .keys()
        .find(|table| !expected.contains_key(*table))
        .map(|table| format!("table {table} is in the snapshot but not in the manifest"))
}

pub(crate) fn schema_version_of(conn: &Connection) -> Result<i64, String> {
    rightkit_db::migration_version(conn, &VersionStorage::UserVersion).map_err(|e| e.to_string())
}

/// Open a snapshot read-only with a full integrity check; return its schema version and row counts.
fn inspect_snapshot(snapshot: &Path) -> Result<(i64, BTreeMap<String, i64>), String> {
    let mut options = DbOptions::new(snapshot.to_path_buf());
    options.integrity = IntegrityCheck::Full;
    let conn = options.open_read_only().map_err(|e| {
        format!(
            "snapshot {} does not open read-only or fails its integrity check: {e}",
            snapshot.display()
        )
    })?;
    let version = schema_version_of(&conn)?;
    let counts = table_counts(&conn).map_err(|(_, m)| m)?;
    Ok((version, counts))
}

/// Every check a backup must pass. The error names the first mismatch.
pub(crate) fn verify_snapshot(
    snapshot: &Path,
    manifest: &StoreBackupManifest,
) -> Result<Vec<String>, String> {
    let meta = fs::metadata(snapshot)
        .map_err(|e| format!("snapshot {} cannot be read: {e}", snapshot.display()))?;
    if !meta.is_file() {
        return Err(format!("snapshot {} is not a file", snapshot.display()));
    }
    if meta.len() != manifest.size_bytes {
        return Err(format!(
            "size mismatch: the manifest recorded {} bytes, the snapshot has {}",
            manifest.size_bytes,
            meta.len()
        ));
    }
    let (digest, _) = file_digest(snapshot)?;
    if digest != manifest.digest {
        return Err(format!(
            "digest mismatch: the manifest recorded {}, the snapshot is {digest}",
            manifest.digest
        ));
    }
    let (version, counts) = inspect_snapshot(snapshot)?;
    if version != manifest.schema_version {
        return Err(format!(
            "schema version mismatch: the manifest recorded {}, the snapshot is at {version}",
            manifest.schema_version
        ));
    }
    if let Some(difference) = first_count_difference(&manifest.table_counts, &counts) {
        return Err(format!("row count mismatch: {difference}"));
    }
    Ok([
        "size",
        "digest",
        "integrity",
        "schema_version",
        "table_counts",
    ]
    .iter()
    .map(|c| (*c).to_string())
    .collect())
}

/// A manifest read from a backup directory and checked for shape (not yet against the snapshot).
pub(crate) struct Loaded {
    pub(crate) manifest: StoreBackupManifest,
    pub(crate) manifest_digest: String,
    pub(crate) snapshot: PathBuf,
}

impl StoreBackups {
    pub(crate) fn load_backup(&self, dir: &Path) -> Result<Loaded, Fail> {
        let manifest_path = dir.join(self.manifest_file);
        let bytes = match fs::read(&manifest_path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(fail(
                    "backup_missing",
                    format!("no backup manifest at {}", manifest_path.display()),
                ))
            }
            Err(e) => return Err(io_fail("read", &manifest_path, &e)),
        };
        let manifest: StoreBackupManifest = serde_json::from_slice(&bytes).map_err(|e| {
            invalid(format!(
                "manifest {} is not valid: {e}",
                manifest_path.display()
            ))
        })?;
        if manifest.format != self.manifest_format {
            return Err(invalid(format!(
                "manifest format is {}, this engine reads {}",
                manifest.format, self.manifest_format
            )));
        }
        let name = manifest.snapshot_file.as_str();
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
            return Err(invalid(format!(
                "manifest snapshot_file must be a plain file name, got {name:?}"
            )));
        }
        if manifest.schema_version < 1 || !manifest.digest.starts_with("sha256:") {
            return Err(invalid(
                "manifest has no usable schema_version or sha256 digest".into(),
            ));
        }
        Ok(Loaded {
            snapshot: dir.join(name),
            manifest_digest: digest_of(&bytes),
            manifest,
        })
    }

    /// `store.backup`: snapshot, describe, verify, then write the manifest.
    fn store_backup(&self, root: &Path, input: Value) -> Result<Value, Fail> {
        let req: StoreBackupInput =
            serde_json::from_value(input).map_err(|e| bad(format!("store.backup input: {e}")))?;
        let created_at = time::format_instant(time::now_secs(req.now.as_deref())?);
        let dir = backup_dir(&req.dir)?;
        refuse_inside_store(root, &dir)?;
        let live = self.store.db_path(root);
        if !live.is_file() {
            return Err(fail(
                "backup_no_store",
                format!("there is no store at {} to back up", live.display()),
            ));
        }
        let snapshot = dir.join(self.snapshot_file);
        let manifest_path = dir.join(self.manifest_file);
        refuse_existing(&snapshot)?;
        refuse_existing(&manifest_path)?;
        fs::create_dir_all(&dir).map_err(|e| io_fail("create", &dir, &e))?;

        // The online backup API copies through the live connection's pager, so committed WAL content is in.
        let options = DbOptions::new(live.clone());
        let source = options.open_existing_writer().map_err(|e| {
            fail(
                "backup_failed",
                format!("open the live store {}: {e}", live.display()),
            )
        })?;
        let taken = rightkit_db::online_backup_to(&options, &source, &snapshot, None);
        drop(source);
        taken.map_err(|e| {
            fail(
                "backup_failed",
                format!("snapshot of {}: {e}", live.display()),
            )
        })?;

        // Everything after the snapshot exists either completes or removes the snapshot (our own new file).
        let finished = (|| -> Result<(StoreBackupManifest, String), Fail> {
            let (digest, size_bytes) = file_digest(&snapshot).map_err(invalid)?;
            let (schema_version, table_counts) = inspect_snapshot(&snapshot).map_err(invalid)?;
            let manifest = StoreBackupManifest {
                format: self.manifest_format.to_string(),
                schema_version,
                snapshot_file: self.snapshot_file.to_string(),
                digest,
                size_bytes,
                table_counts,
                engine_version: self.engine_version.to_string(),
                created_at,
            };
            verify_snapshot(&snapshot, &manifest).map_err(invalid)?;
            let bytes = serde_json::to_vec_pretty(&manifest).map_err(internal)?;
            write_atomic(&manifest_path, &bytes)?;
            Ok((manifest, digest_of(&bytes)))
        })();
        let (manifest, manifest_digest) = match finished {
            Ok(done) => done,
            Err(e) => {
                let _ = fs::remove_file(&snapshot);
                return Err(e);
            }
        };
        let out = StoreBackupOutput {
            manifest,
            dir: path_text(&dir),
            snapshot_path: path_text(&snapshot),
            manifest_path: path_text(&manifest_path),
            manifest_digest,
        };
        serde_json::to_value(&out).map_err(internal)
    }

    /// `store.backup_verify`: re-run every check against the manifest.
    fn store_backup_verify(&self, input: Value) -> Result<Value, Fail> {
        let req: StoreBackupVerifyInput = serde_json::from_value(input)
            .map_err(|e| bad(format!("store.backup_verify input: {e}")))?;
        let dir = backup_dir(&req.dir)?;
        let loaded = self.load_backup(&dir)?;
        let checks = verify_snapshot(&loaded.snapshot, &loaded.manifest).map_err(invalid)?;
        let out = StoreBackupVerifyOutput {
            ok: true,
            dir: path_text(&dir),
            manifest_digest: loaded.manifest_digest,
            checks,
            manifest: loaded.manifest,
        };
        serde_json::to_value(&out).map_err(internal)
    }

    /// Route one `store.*` method. `root` is the private store directory.
    pub fn dispatch(&self, root: &Path, method: &str, input: Value) -> Result<Value, Fail> {
        match method {
            "store.backup" => self.store_backup(root, input),
            "store.backup_verify" => self.store_backup_verify(input),
            "store.restore" => self.store_restore(root, input),
            "store.restore_receipts" => self.store_restore_receipts(root),
            other => Err(fail("unknown_method", format!("unknown method: {other}"))),
        }
    }
}
