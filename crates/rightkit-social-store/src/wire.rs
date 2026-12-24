//! Payload shapes for backup and restore of the store (`store.backup`, `store.backup_verify`,
//! `store.restore`, `store.restore_receipts`). The commands act on the whole store, not on one scope. A backup
//! is one database snapshot file plus a manifest JSON beside it; a restore leaves a receipt JSON in the store
//! directory. Local files only: nothing here names a network location.
//!
//! Field names are on disk in existing manifests and receipts: do not rename them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The manifest file beside the snapshot. It is written last, so a directory with a manifest holds a
/// complete backup. It names the snapshot by file name only, never by path, so a backup directory can be
/// moved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoreBackupManifest {
    pub format: String,
    /// The snapshot's schema version (`PRAGMA user_version`, the migration version).
    pub schema_version: i64,
    /// File name of the snapshot inside the backup directory.
    pub snapshot_file: String,
    /// `sha256:` plus the lower-case hex SHA-256 of the snapshot file.
    pub digest: String,
    pub size_bytes: u64,
    /// Row count of every table in the snapshot, by table name.
    pub table_counts: BTreeMap<String, i64>,
    pub engine_version: String,
    /// The `now` of the backup, `YYYY-MM-DDTHH:MM:SSZ`.
    pub created_at: String,
}

/// `store.backup` input. `dir` must be an absolute directory outside the live store directory. It is
/// created when missing. `now` is the stamp written to the manifest; absent means the current time.
#[derive(Debug, Clone, Deserialize)]
pub struct StoreBackupInput {
    pub dir: String,
    #[serde(default)]
    pub now: Option<String>,
}

/// `store.backup` output: the manifest, the paths written, and the SHA-256 of the manifest file itself
/// (what a restore receipt records as its source).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreBackupOutput {
    #[serde(flatten)]
    pub manifest: StoreBackupManifest,
    pub dir: String,
    pub snapshot_path: String,
    pub manifest_path: String,
    pub manifest_digest: String,
}

/// `store.backup_verify` input.
#[derive(Debug, Clone, Deserialize)]
pub struct StoreBackupVerifyInput {
    pub dir: String,
}

/// `store.backup_verify` output when every check passed. A failed check is the error `backup_invalid`
/// whose message names the first mismatch; a directory with no manifest is `backup_missing`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreBackupVerifyOutput {
    pub ok: bool,
    pub dir: String,
    pub manifest_digest: String,
    /// The checks that ran, in order.
    pub checks: Vec<String>,
    pub manifest: StoreBackupManifest,
}

/// `store.restore` input. `confirm_replace` must be exactly `true`; the raw value is checked before anything
/// else is read, so a string, a number or an absent field is `confirmation_required`.
#[derive(Debug, Clone, Deserialize)]
pub struct StoreRestoreInput {
    pub dir: String,
    #[serde(default)]
    pub confirm_replace: Option<bool>,
    #[serde(default)]
    pub now: Option<String>,
}

/// The restore receipt, one JSON file per restore in the receipt directory of the store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoreRestoreReceipt {
    pub format: String,
    pub receipt_id: String,
    pub restored_at: String,
    pub source_dir: String,
    /// `sha256:` digest of the source manifest file.
    pub manifest_digest: String,
    /// The snapshot digest the manifest recorded.
    pub backup_digest: String,
    pub backup_created_at: String,
    pub backup_schema_version: i64,
    /// Schema version of the store that was replaced; absent when there was none or it was unreadable.
    #[serde(default)]
    pub schema_before: Option<i64>,
    pub schema_after: i64,
    /// Where the replaced store now lives; absent when there was no store to replace.
    #[serde(default)]
    pub previous_store: Option<String>,
    pub table_counts_after: BTreeMap<String, i64>,
}

/// `store.restore` output: the receipt and the file it was written to.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreRestoreOutput {
    #[serde(flatten)]
    pub receipt: StoreRestoreReceipt,
    pub receipt_path: String,
}

/// `store.restore_receipts` output, newest first. `unreadable` names receipt files that did not parse.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreRestoreReceiptsOutput {
    pub receipts: Vec<StoreRestoreReceipt>,
    pub unreadable: Vec<String>,
}
