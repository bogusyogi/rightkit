//! Portable async blob storage trait (`BlobStore`) for sealed attachments (`/v2/files*`)
//! and account erase sweeps, shared between Cloudflare R2 (`R2BlobStore` in `rightkit-vault-sync-worker`),
//! local filesystem (`FsBlobStore` for native self-host), and `MemoryBlobStore` (tests).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use async_trait::async_trait;
use sha2::{Digest, Sha256};

use crate::error::{Result, ServerError};

/// Largest sealed file one upload may carry (`50 MiB + 800 * 16`).
pub const MAX_FILE_BYTES: usize = 50 * 1_048_576 + 800 * 16;
/// Maximum sealed files one account may hold.
pub const MAX_FILES: usize = 1000;
/// Default sealed-file storage quota per account (`1 GiB`).
pub const DEFAULT_FILE_STORAGE_CAP_BYTES: u64 = 1_073_741_824;

/// Metadata returned by [`BlobStore::head`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobHead {
    pub size: u64,
    pub uploaded_ms: i64,
    pub sha256: Option<[u8; 32]>,
}

/// One object summary returned by [`BlobStore::list_prefix`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobEntry {
    pub key: String,
    pub size: u64,
    pub uploaded_ms: i64,
}

/// Paginated prefix listing returned by [`BlobStore::list_prefix`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlobListPage {
    pub objects: Vec<BlobEntry>,
    pub truncated: bool,
    pub cursor: Option<String>,
}

/// State held across a multi-page bulk traversal ([`BlobStore::begin_bulk_list`] /
/// [`BlobStore::next_bulk_page`]).
#[derive(Clone, Debug)]
pub enum BulkListState {
    /// Delegate each page to [`BlobStore::list_prefix`] (R2 / in-memory stores).
    Paged { cursor: Option<String> },
    /// Pre-walked ordered snapshot drained in page-sized chunks without re-walking the directory
    /// tree (`FsBlobStore`).
    Snapshot { entries: VecDeque<BlobEntry> },
}

/// Outcome of an atomic conditional [`BlobStore::put_if_absent`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutBlobResult {
    /// Object did not exist and was stored with verified size and SHA-256.
    Stored,
    /// An object already exists under this key; existing bytes were NOT overwritten.
    AlreadyExists,
}

/// Portable async blob storage backend (`?Send` for Cloudflare Workers `JsFuture`).
#[async_trait(?Send)]
pub trait BlobStore {
    /// Upload payload source (`Vec<u8>` on native/tests, `worker::Data` stream on Cloudflare R2).
    type PutSource: From<Vec<u8>>;

    /// Returns `false` when no blob backend is configured (e.g., Worker without `BLOBS` binding).
    fn is_available(&self) -> bool {
        true
    }

    async fn head(&self, key: &str) -> Result<Option<BlobHead>>;
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>>;

    /// Store an object atomically ONLY if `key` is currently absent (never overwrites existing bytes).
    ///
    /// Implementations MUST verify that actual byte length equals `declared_size` and SHA-256
    /// equals `sha256`, failing with `400 bad_file` without leaving a stored object on mismatch
    /// or truncation.
    async fn put_if_absent(
        &self,
        key: &str,
        source: Self::PutSource,
        declared_size: u64,
        sha256: &[u8; 32],
        now_ms: i64,
    ) -> Result<PutBlobResult>;

    async fn delete_keys(&self, keys: &[String]) -> Result<usize>;
    async fn list_prefix(
        &self,
        prefix: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<BlobListPage>;

    /// Begin a multi-page bulk traversal of `prefix` in lexicographical key order.
    ///
    /// Defaults to cursor-paged [`BlobStore::list_prefix`]; [`FsBlobStore`] overrides this to
    /// walk the filesystem once and drain pages from the resulting ordered snapshot.
    async fn begin_bulk_list(&self, _prefix: &str) -> Result<BulkListState> {
        Ok(BulkListState::Paged { cursor: None })
    }

    /// Fetch the next page of up to `limit` entries from an active [`BulkListState`].
    async fn next_bulk_page(
        &self,
        prefix: &str,
        limit: usize,
        state: &mut BulkListState,
    ) -> Result<BlobListPage> {
        let effective_limit = limit.max(1);
        match state {
            BulkListState::Paged { cursor } => {
                let page = self
                    .list_prefix(prefix, effective_limit, cursor.as_deref())
                    .await?;
                if page.truncated {
                    let Some(next) = page.cursor.clone() else {
                        return Err(ServerError::Storage(
                            "blob listing truncated without continuation cursor".to_owned(),
                        ));
                    };
                    *cursor = Some(next);
                } else {
                    *cursor = None;
                }
                Ok(page)
            }
            BulkListState::Snapshot { entries } => {
                let take = effective_limit.min(entries.len());
                let objects: Vec<BlobEntry> = entries.drain(..take).collect();
                let truncated = !entries.is_empty();
                let cursor = if truncated {
                    objects.last().map(|o| o.key.clone())
                } else {
                    None
                };
                Ok(BlobListPage {
                    objects,
                    truncated,
                    cursor,
                })
            }
        }
    }
}

fn unavailable() -> ServerError {
    ServerError::refused(503, "blob_store_unavailable", "this worker stores no files")
}

fn bad_file() -> ServerError {
    ServerError::refused(
        400,
        "bad_file",
        "the bytes do not match x-rightkit-sha256, or were cut short",
    )
}

/// Classify a Cloudflare R2 `put` error message into `400 bad_file` (client checksum, length,
/// or truncated/aborted stream) versus `503 blob_store_unavailable` (R2 outage / 5xx).
pub fn classify_r2_put_error(msg: &str) -> ServerError {
    let lower = msg.to_ascii_lowercase();
    let is_client_body_error = [
        "sha256",
        "checksum",
        "digest",
        "10037",
        "content-length",
        "short",
        "truncat",
        "abort",
        "disconnect",
        "stream",
        "invalid body",
    ]
    .iter()
    .any(|needle| lower.contains(needle));
    if is_client_body_error {
        bad_file()
    } else {
        ServerError::refused(
            503,
            "blob_store_unavailable",
            "blob store temporarily unavailable",
        )
    }
}

fn verify_bytes_and_sha256(
    body: &[u8],
    declared_size: u64,
    expected_sha256: &[u8; 32],
) -> Result<()> {
    let actual_len = u64::try_from(body.len()).map_err(|_| ServerError::Corrupt)?;
    let digest: [u8; 32] = Sha256::digest(body).into();
    let diff = digest
        .iter()
        .zip(expected_sha256.iter())
        .fold(0u8, |acc, (&a, &b)| acc | (a ^ b));
    if actual_len != declared_size || diff != 0 {
        return Err(bad_file());
    }
    Ok(())
}

/// Placeholder [`BlobStore`] used when no blob backend is bound.
///
/// File endpoints fail closed with `503 blob_store_unavailable`; account erase deletes `0` blobs cleanly.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopBlobStore;

#[async_trait(?Send)]
impl BlobStore for NoopBlobStore {
    type PutSource = Vec<u8>;

    fn is_available(&self) -> bool {
        false
    }

    async fn head(&self, _key: &str) -> Result<Option<BlobHead>> {
        Err(unavailable())
    }

    async fn get(&self, _key: &str) -> Result<Option<Vec<u8>>> {
        Err(unavailable())
    }

    async fn put_if_absent(
        &self,
        _key: &str,
        _source: Vec<u8>,
        _declared_size: u64,
        _sha256: &[u8; 32],
        _now_ms: i64,
    ) -> Result<PutBlobResult> {
        Err(unavailable())
    }

    async fn delete_keys(&self, _keys: &[String]) -> Result<usize> {
        Ok(0)
    }

    async fn list_prefix(
        &self,
        _prefix: &str,
        _limit: usize,
        _cursor: Option<&str>,
    ) -> Result<BlobListPage> {
        Err(unavailable())
    }
}

#[derive(Clone)]
struct MemoryBlob {
    body: Vec<u8>,
    sha256: [u8; 32],
    uploaded_ms: i64,
}

/// In-memory [`BlobStore`] for unit tests and protocol conformance checks.
#[derive(Default)]
pub struct MemoryBlobStore {
    inner: Mutex<BTreeMap<String, MemoryBlob>>,
}

impl MemoryBlobStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait(?Send)]
impl BlobStore for MemoryBlobStore {
    type PutSource = Vec<u8>;

    async fn head(&self, key: &str) -> Result<Option<BlobHead>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory blob lock poisoned".to_owned()))?;
        let Some(blob) = guard.get(key) else {
            return Ok(None);
        };
        let size = u64::try_from(blob.body.len()).map_err(|_| ServerError::Corrupt)?;
        Ok(Some(BlobHead {
            size,
            uploaded_ms: blob.uploaded_ms,
            sha256: Some(blob.sha256),
        }))
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory blob lock poisoned".to_owned()))?;
        Ok(guard.get(key).map(|b| b.body.clone()))
    }

    async fn put_if_absent(
        &self,
        key: &str,
        body: Vec<u8>,
        declared_size: u64,
        sha256: &[u8; 32],
        now_ms: i64,
    ) -> Result<PutBlobResult> {
        verify_bytes_and_sha256(&body, declared_size, sha256)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory blob lock poisoned".to_owned()))?;
        if guard.contains_key(key) {
            return Ok(PutBlobResult::AlreadyExists);
        }
        guard.insert(
            key.to_owned(),
            MemoryBlob {
                body,
                sha256: *sha256,
                uploaded_ms: now_ms,
            },
        );
        Ok(PutBlobResult::Stored)
    }

    async fn delete_keys(&self, keys: &[String]) -> Result<usize> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory blob lock poisoned".to_owned()))?;
        let mut removed = 0usize;
        for key in keys {
            if guard.remove(key).is_some() {
                removed = removed.saturating_add(1);
            }
        }
        Ok(removed)
    }

    async fn list_prefix(
        &self,
        prefix: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<BlobListPage> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory blob lock poisoned".to_owned()))?;
        let effective_limit = limit.max(1);
        let mut objects = Vec::new();
        let mut truncated = false;
        for (key, blob) in guard.iter() {
            if !key.starts_with(prefix) {
                continue;
            }
            if let Some(after) = cursor {
                if key.as_str() <= after {
                    continue;
                }
            }
            if objects.len() >= effective_limit {
                truncated = true;
                break;
            }
            let size = u64::try_from(blob.body.len()).map_err(|_| ServerError::Corrupt)?;
            objects.push(BlobEntry {
                key: key.clone(),
                size,
                uploaded_ms: blob.uploaded_ms,
            });
        }
        let next_cursor = if truncated {
            objects.last().map(|o| o.key.clone())
        } else {
            None
        };
        Ok(BlobListPage {
            objects,
            truncated,
            cursor: next_cursor,
        })
    }
}

fn is_windows_reserved_name(seg: &str) -> bool {
    let stem = seg.split('.').next().unwrap_or(seg);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn is_safe_key_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 128
        && seg != "."
        && seg != ".."
        && !seg.starts_with('.')
        && !seg.ends_with('.')
        && !seg.ends_with(' ')
        && !is_windows_reserved_name(seg)
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b'-'))
}

/// Validate a logical blob key (`seg1/seg2/...`) against path traversal, absolute paths,
/// empty segments, dotfiles, trailing dots/spaces, backslashes, Windows-reserved characters
/// (`< > : " | ? *`), Windows-reserved device names (`CON`, `NUL`, `COM1`..`LPT9`), and non-ASCII.
pub fn validate_blob_key(key: &str) -> Result<Vec<&str>> {
    if key.is_empty()
        || key.len() > 512
        || key.starts_with('/')
        || key.ends_with('/')
        || key.contains('\\')
        || key.contains('\0')
    {
        return Err(ServerError::refused(400, "bad_key", "invalid blob key"));
    }
    let segments: Vec<&str> = key.split('/').collect();
    if segments.is_empty() || !segments.iter().all(|s| is_safe_key_segment(s)) {
        return Err(ServerError::refused(400, "bad_key", "invalid blob key"));
    }
    Ok(segments)
}

/// Validate a logical blob prefix (`seg1/seg2/.../`) for directory-scoped listings.
pub fn validate_blob_prefix(prefix: &str) -> Result<Vec<&str>> {
    let trimmed = prefix.strip_suffix('/').unwrap_or(prefix);
    if trimmed.is_empty() {
        return Err(ServerError::refused(400, "bad_key", "invalid blob prefix"));
    }
    validate_blob_key(trimmed)
}

#[cfg(not(target_arch = "wasm32"))]
fn sync_dir(dir: &std::path::Path) -> Result<()> {
    #[cfg(unix)]
    {
        let file = std::fs::File::open(dir).map_err(|e| ServerError::Storage(e.to_string()))?;
        file.sync_all()
            .map_err(|e| ServerError::Storage(e.to_string()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

/// Filesystem-backed [`BlobStore`] for the native self-host carrier.
///
/// Enforces strict cross-platform segment validation (including Windows reserved names and
/// characters), writes atomically without overwrite (same-directory temp file, `sync_all`,
/// `hard_link`, temp unlink, parent directory fsync), verifies size and SHA-256 on writes,
/// ignores `.tmp-*` files on listing, and cleans stale `.tmp-*` artifacts on open.
#[cfg(not(target_arch = "wasm32"))]
pub struct FsBlobStore {
    root: std::path::PathBuf,
    #[cfg(test)]
    metadata_visits: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    dir_reads: std::sync::atomic::AtomicUsize,
}

/// Holds the date, in milliseconds, of the file stored last, and is the lock for storing one.
#[cfg(not(target_arch = "wasm32"))]
const COMMIT_ORDER_FILE: &str = ".commit-order";

#[cfg(not(target_arch = "wasm32"))]
fn format_hardlink_unsupported_error(err: std::io::Error) -> ServerError {
    ServerError::Storage(format!(
        "FsBlobStore requires a filesystem supporting hard links for atomic no-overwrite writes: {err}"
    ))
}

#[cfg(not(target_arch = "wasm32"))]
fn create_private_dir_all(dir: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn open_private_new(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    opts.open(path)
}

#[cfg(not(target_arch = "wasm32"))]
fn open_private_rw(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        opts.mode(0o600);
        let file = opts.open(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        opts.open(path)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn probe_hard_links(root: &std::path::Path) -> Result<()> {
    let suffix = rightkit_vault_sync::random_id("")
        .map_err(|_| ServerError::Storage("no random probe name".to_owned()))?;
    let probe_a = root.join(format!(".hardlink-probe-a-{suffix}"));
    let probe_b = root.join(format!(".hardlink-probe-b-{suffix}"));
    let file = open_private_new(&probe_a)
        .map_err(|err| ServerError::Storage(format!("blob root is not writable: {err}")))?;
    // Windows cannot unlink an open file.
    drop(file);
    let link_res = std::fs::hard_link(&probe_a, &probe_b);
    let _ = std::fs::remove_file(&probe_b);
    let _ = std::fs::remove_file(&probe_a);
    link_res.map_err(format_hardlink_unsupported_error)
}

#[cfg(not(target_arch = "wasm32"))]
impl FsBlobStore {
    /// Open or create a filesystem blob root, verify hard-link support for atomic no-overwrite
    /// writes, and sweep stale `.tmp-*` files older than 1 hour.
    pub fn open(root: impl Into<std::path::PathBuf>) -> Result<Self> {
        let root = root.into();
        create_private_dir_all(&root).map_err(|e| ServerError::Storage(e.to_string()))?;
        probe_hard_links(&root)?;
        let store = Self {
            root,
            #[cfg(test)]
            metadata_visits: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            dir_reads: std::sync::atomic::AtomicUsize::new(0),
        };
        let _ = store.cleanup_stale_temps(std::time::Duration::from_secs(3_600));
        Ok(store)
    }

    /// Date `file` later than every file stored before it, and keep other writers out until the
    /// returned handle is dropped. The quota ranks files by this date, so a file that gets its name
    /// later must never look older, whatever the clock or a slow disk does.
    fn take_commit_turn(&self, file: &std::fs::File) -> std::io::Result<std::fs::File> {
        use std::io::{Read as _, Seek as _, Write as _};

        let mut order = open_private_rw(&self.root.join(COMMIT_ORDER_FILE))?;
        order.lock()?;
        let mut text = String::new();
        order.read_to_string(&mut text)?;
        let last = text.trim().parse::<u64>().unwrap_or(0);
        let millis = |at: std::time::SystemTime| {
            at.duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|d| u64::try_from(d.as_millis()).ok())
                .unwrap_or(0)
        };
        let mut at = millis(std::time::SystemTime::now()).max(last.saturating_add(1));
        // Some disks keep whole seconds, so what counts is the date the disk gives back.
        let kept = loop {
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(at))?;
            let kept = millis(file.metadata()?.modified()?);
            if kept > last {
                break kept;
            }
            if at > last.saturating_add(10_000) {
                return Err(std::io::Error::other("the disk does not keep file dates"));
            }
            at = at.saturating_add(1_000);
        };
        file.sync_all()?;
        order.rewind()?;
        // A fixed width, so a shorter number never leaves old digits behind.
        write!(order, "{kept:020}")?;
        order.sync_all()?;
        Ok(order)
    }

    /// Recursively remove abandoned `.tmp-*` files whose modification age is at least `max_age`.
    pub fn cleanup_stale_temps(&self, max_age: std::time::Duration) -> Result<usize> {
        let now = std::time::SystemTime::now();
        let mut removed = 0usize;
        Self::sweep_temps_in(&self.root, now, max_age, &mut removed)?;
        Ok(removed)
    }

    fn sweep_temps_in(
        dir: &std::path::Path,
        now: std::time::SystemTime,
        max_age: std::time::Duration,
        removed: &mut usize,
    ) -> Result<()> {
        let read_dir = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(ServerError::Storage(err.to_string())),
        };
        let mut dir_changed = false;
        for entry_res in read_dir {
            let entry = entry_res.map_err(|e| ServerError::Storage(e.to_string()))?;
            let file_type = entry
                .file_type()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if file_type.is_dir() {
                Self::sweep_temps_in(&entry.path(), now, max_age, removed)?;
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else {
                continue;
            };
            if !name.starts_with(".tmp-") {
                continue;
            }
            let age_ok = if max_age.is_zero() {
                true
            } else {
                entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|mtime| now.duration_since(mtime).ok())
                    .is_some_and(|age| age >= max_age)
            };
            if age_ok && std::fs::remove_file(entry.path()).is_ok() {
                *removed = removed.saturating_add(1);
                dir_changed = true;
            }
        }
        if dir_changed {
            let _ = sync_dir(dir);
        }
        Ok(())
    }

    fn key_path(&self, key: &str) -> Result<std::path::PathBuf> {
        let segments = validate_blob_key(key)?;
        let mut path = self.root.clone();
        for seg in segments {
            path.push(seg);
        }
        Ok(path)
    }

    fn prefix_dir(&self, prefix: &str) -> Result<(std::path::PathBuf, Vec<String>)> {
        let segments = validate_blob_prefix(prefix)?;
        let mut dir = self.root.clone();
        let mut owned = Vec::with_capacity(segments.len());
        for seg in segments {
            dir.push(seg);
            owned.push(seg.to_owned());
        }
        Ok((dir, owned))
    }

    fn cmp_entry_key_order(
        a_name: &str,
        a_is_dir: bool,
        b_name: &str,
        b_is_dir: bool,
    ) -> std::cmp::Ordering {
        let a_iter = a_name
            .as_bytes()
            .iter()
            .copied()
            .chain(a_is_dir.then_some(b'/'));
        let b_iter = b_name
            .as_bytes()
            .iter()
            .copied()
            .chain(b_is_dir.then_some(b'/'));
        a_iter.cmp(b_iter)
    }

    #[cfg(test)]
    fn reset_walk_counters(&self) {
        self.metadata_visits
            .store(0, std::sync::atomic::Ordering::Relaxed);
        self.dir_reads
            .store(0, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(test)]
    fn walk_counters(&self) -> (usize, usize) {
        (
            self.metadata_visits
                .load(std::sync::atomic::Ordering::Relaxed),
            self.dir_reads.load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    /// Walk `dir` in exact lexicographical key order, pruning subtrees strictly behind `cursor`,
    /// skipping file entries `<= cursor` without calling `metadata()`, and stopping as soon as
    /// `limit` entries have been collected and one more matching file confirms truncation.
    /// Returns `true` when additional matching files remain after `out`.
    fn collect_ordered(
        &self,
        dir: &std::path::Path,
        logical_prefix: &str,
        prefix: &str,
        cursor: Option<&str>,
        limit: Option<usize>,
        out: &mut Vec<BlobEntry>,
    ) -> Result<bool> {
        let read_dir = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(ServerError::Storage(err.to_string())),
        };
        #[cfg(test)]
        self.dir_reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);

        let mut entries: Vec<(String, std::fs::DirEntry, bool)> = Vec::new();
        for entry_res in read_dir {
            let entry = entry_res.map_err(|e| ServerError::Storage(e.to_string()))?;
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else {
                continue;
            };
            // Skip in-flight atomic `.tmp-*` files and dotfiles.
            if name.starts_with('.') {
                continue;
            }
            let file_type = entry
                .file_type()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if file_type.is_dir() {
                entries.push((name.to_owned(), entry, true));
            } else if file_type.is_file() {
                entries.push((name.to_owned(), entry, false));
            }
        }
        entries.sort_by(|a, b| Self::cmp_entry_key_order(&a.0, a.2, &b.0, b.2));

        for (name, entry, is_dir) in entries {
            let key = format!("{logical_prefix}/{name}");
            if is_dir {
                let dir_prefix = format!("{key}/");
                if let Some(after) = cursor {
                    if !after.starts_with(&dir_prefix) && after > dir_prefix.as_str() {
                        continue;
                    }
                }
                if self.collect_ordered(&entry.path(), &key, prefix, cursor, limit, out)? {
                    return Ok(true);
                }
            } else {
                if !key.starts_with(prefix) {
                    continue;
                }
                if let Some(after) = cursor {
                    if key.as_str() <= after {
                        continue;
                    }
                }
                if let Some(max) = limit {
                    if out.len() >= max {
                        return Ok(true);
                    }
                }
                #[cfg(test)]
                self.metadata_visits
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let meta = entry
                    .metadata()
                    .map_err(|e| ServerError::Storage(e.to_string()))?;
                let uploaded_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|d| i64::try_from(d.as_millis()).ok())
                    .unwrap_or(0);
                out.push(BlobEntry {
                    key,
                    size: meta.len(),
                    uploaded_ms,
                });
            }
        }
        Ok(false)
    }

    fn hash_file(path: &std::path::Path) -> Result<[u8; 32]> {
        use std::io::Read as _;

        let mut file =
            std::fs::File::open(path).map_err(|e| ServerError::Storage(e.to_string()))?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            if n == 0 {
                break;
            }
            if let Some(chunk) = buf.get(..n) {
                hasher.update(chunk);
            }
        }
        Ok(hasher.finalize().into())
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait(?Send)]
impl BlobStore for FsBlobStore {
    type PutSource = Vec<u8>;

    async fn head(&self, key: &str) -> Result<Option<BlobHead>> {
        let path = self.key_path(key)?;
        let meta = match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => m,
            Ok(_) => return Ok(None),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(ServerError::Storage(err.to_string())),
        };
        let uploaded_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .unwrap_or(0);
        let sha256 = Self::hash_file(&path)?;
        Ok(Some(BlobHead {
            size: meta.len(),
            uploaded_ms,
            sha256: Some(sha256),
        }))
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let path = self.key_path(key)?;
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(ServerError::Storage(err.to_string())),
        }
    }

    async fn put_if_absent(
        &self,
        key: &str,
        body: Vec<u8>,
        declared_size: u64,
        sha256: &[u8; 32],
        _now_ms: i64,
    ) -> Result<PutBlobResult> {
        use std::io::Write as _;

        verify_bytes_and_sha256(&body, declared_size, sha256)?;

        let target = self.key_path(key)?;
        let Some(parent) = target.parent() else {
            return Err(ServerError::Storage("missing blob parent dir".to_owned()));
        };
        create_private_dir_all(parent).map_err(|e| ServerError::Storage(e.to_string()))?;

        // Random, so two stores over one root (or a restarted container with the same process id)
        // never share a temp file.
        let suffix = rightkit_vault_sync::random_id("")
            .map_err(|_| ServerError::Storage("no random temp name".to_owned()))?;
        let tmp_path = parent.join(format!(".tmp-{suffix}"));
        let mut file =
            open_private_new(&tmp_path).map_err(|e| ServerError::Storage(e.to_string()))?;

        // The slow part is done before the lock; the turn is held until the file has its name.
        let turn = file
            .write_all(&body)
            .and_then(|()| file.sync_all())
            .and_then(|()| self.take_commit_turn(&file));
        // Windows cannot unlink an open file.
        drop(file);
        let _turn = match turn {
            Ok(turn) => turn,
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(ServerError::Storage(err.to_string()));
            }
        };

        // `hard_link` is atomic and fails with `AlreadyExists` without overwriting `target`.
        match std::fs::hard_link(&tmp_path, &target) {
            Ok(()) => {
                let _ = std::fs::remove_file(&tmp_path);
                sync_dir(parent)?;
                Ok(PutBlobResult::Stored)
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = std::fs::remove_file(&tmp_path);
                Ok(PutBlobResult::AlreadyExists)
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_path);
                Err(ServerError::Storage(err.to_string()))
            }
        }
    }

    async fn delete_keys(&self, keys: &[String]) -> Result<usize> {
        let mut removed = 0usize;
        let mut touched_dirs = std::collections::BTreeSet::new();
        for key in keys {
            let path = self.key_path(key)?;
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    removed = removed.saturating_add(1);
                    if let Some(parent) = path.parent() {
                        touched_dirs.insert(parent.to_path_buf());
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(ServerError::Storage(err.to_string())),
            }
        }
        for dir in touched_dirs {
            sync_dir(&dir)?;
        }
        Ok(removed)
    }

    async fn list_prefix(
        &self,
        prefix: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<BlobListPage> {
        let (dir, segments) = self.prefix_dir(prefix)?;
        let logical_base = segments.join("/");
        let effective_limit = limit.max(1);
        let mut objects = Vec::with_capacity(effective_limit.min(MAX_FILES));
        let truncated = self.collect_ordered(
            &dir,
            &logical_base,
            prefix,
            cursor,
            Some(effective_limit),
            &mut objects,
        )?;
        let next_cursor = if truncated {
            objects.last().map(|o| o.key.clone())
        } else {
            None
        };
        Ok(BlobListPage {
            objects,
            truncated,
            cursor: next_cursor,
        })
    }

    async fn begin_bulk_list(&self, prefix: &str) -> Result<BulkListState> {
        let (dir, segments) = self.prefix_dir(prefix)?;
        let logical_base = segments.join("/");
        let mut all = Vec::new();
        let _ = self.collect_ordered(&dir, &logical_base, prefix, None, None, &mut all)?;
        Ok(BulkListState::Snapshot {
            entries: all.into(),
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::service::block_on;
    use std::sync::{Arc, Barrier};

    struct TempBlobDir(std::path::PathBuf);

    impl TempBlobDir {
        fn new(label: &str) -> core::result::Result<Self, Box<dyn std::error::Error>> {
            let suffix = rightkit_vault_sync::random_id("")?;
            let dir = std::env::temp_dir().join(format!(
                "rk-sync-blobs-{label}-{}-{suffix}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir)?;
            Ok(Self(dir))
        }
    }

    impl Drop for TempBlobDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn fs_blob_store_round_trip_windows_hardening_and_stale_tmp_cleanup(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let temp = TempBlobDir::new("fs-roundtrip")?;
        let store = FsBlobStore::open(&temp.0)?;

        // Path traversal, absolute paths, dotfiles, backslashes, Windows reserved chars & device
        // names, trailing dots/spaces, and empty segments are all refused.
        let x_sha: [u8; 32] = Sha256::digest(b"x").into();
        for bad_key in [
            "../escape",
            "ward/alice/../bob/file",
            "/etc/passwd",
            "ward\\alice\\file",
            "ward/alice/.hidden",
            "ward//alice/file",
            "",
            "C:/ward/file",
            "ward/a:b/file",
            "ward/alice/CON",
            "ward/alice/nul.txt",
            "ward/alice/com1.bin",
            "ward/alice/LPT9",
            "ward/alice/trailing.",
            "ward/alice/trailing ",
            "ward/alice/bad*name",
            "ward/alice/bad?name",
            "ward/alice/bad<name>",
        ] {
            assert!(
                validate_blob_key(bad_key).is_err(),
                "expected bad key to be rejected: {bad_key}"
            );
            assert!(block_on(store.head(bad_key)).is_err());
            assert!(block_on(store.get(bad_key)).is_err());
            assert!(
                block_on(store.put_if_absent(bad_key, b"x".to_vec(), 1, &x_sha, 1_000,)).is_err()
            );
        }

        let key1 = "ward/alice/v2-files/00000000000000000000000000000001";
        let key2 = "ward/alice/v2-files/00000000000000000000000000000002";
        let body1 = b"sealed-attachment-1".to_vec();
        let body2 = b"sealed-attachment-22".to_vec();
        let sha1: [u8; 32] = Sha256::digest(&body1).into();
        let sha2: [u8; 32] = Sha256::digest(&body2).into();

        // Wrong sha256 or cut-short length rejected without storing.
        assert!(block_on(store.put_if_absent(
            key1,
            body1.clone(),
            u64::try_from(body1.len())?,
            &[0xffu8; 32],
            1_000,
        ))
        .is_err());
        assert!(block_on(store.put_if_absent(
            key1,
            body1.clone(),
            u64::try_from(body1.len())? + 1,
            &sha1,
            1_000,
        ))
        .is_err());
        assert_eq!(block_on(store.head(key1))?, None);

        // Store two files atomically.
        assert_eq!(
            block_on(store.put_if_absent(
                key1,
                body1.clone(),
                u64::try_from(body1.len())?,
                &sha1,
                1_000,
            ))?,
            PutBlobResult::Stored
        );
        assert_eq!(
            block_on(store.put_if_absent(
                key2,
                body2.clone(),
                u64::try_from(body2.len())?,
                &sha2,
                2_000,
            ))?,
            PutBlobResult::Stored
        );

        // Second put on same key never overwrites existing bytes.
        assert_eq!(
            block_on(store.put_if_absent(
                key1,
                body2.clone(),
                u64::try_from(body2.len())?,
                &sha2,
                3_000,
            ))?,
            PutBlobResult::AlreadyExists
        );
        assert_eq!(block_on(store.get(key1))?, Some(body1.clone()));

        let head1 = block_on(store.head(key1))?.ok_or("missing head1")?;
        assert_eq!(head1.size, u64::try_from(body1.len())?);
        assert_eq!(head1.sha256, Some(sha1));

        // Seed a stray `.tmp-*` file: list_prefix ignores it and cleanup_stale_temps sweeps it.
        let stray_tmp = temp
            .0
            .join("ward")
            .join("alice")
            .join("v2-files")
            .join(".tmp-stale-999");
        std::fs::write(&stray_tmp, b"partial-write")?;
        let page1 = block_on(store.list_prefix("ward/alice/v2-files/", 1, None))?;
        assert_eq!(page1.objects.len(), 1);
        assert!(page1.truncated);
        assert_eq!(page1.objects.first().map(|o| o.key.as_str()), Some(key1));
        let page2 =
            block_on(store.list_prefix("ward/alice/v2-files/", 1, page1.cursor.as_deref()))?;
        assert_eq!(page2.objects.len(), 1);
        assert!(!page2.truncated);
        assert_eq!(page2.objects.first().map(|o| o.key.as_str()), Some(key2));
        let cleaned = store.cleanup_stale_temps(std::time::Duration::ZERO)?;
        assert_eq!(cleaned, 1);
        assert!(!stray_tmp.exists());

        // Delete removes files cleanly and ignores missing keys.
        let removed = block_on(store.delete_keys(&[
            key1.to_owned(),
            "ward/alice/v2-files/ffffffffffffffffffffffffffffffff".to_owned(),
        ]))?;
        assert_eq!(removed, 1);
        assert_eq!(block_on(store.head(key1))?, None);
        assert!(block_on(store.head(key2))?.is_some());
        Ok(())
    }

    #[test]
    fn fs_blob_store_dates_files_in_the_order_they_are_stored(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let temp = TempBlobDir::new("commit-order")?;
        // The last file was stored while the clock ran a day ahead.
        let ahead = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
            .saturating_add(86_400_000);
        std::fs::create_dir_all(&temp.0)?;
        std::fs::write(temp.0.join(COMMIT_ORDER_FILE), ahead.to_string())?;
        let (one, two) = (FsBlobStore::open(&temp.0)?, FsBlobStore::open(&temp.0)?);
        let body = b"sealed".to_vec();
        let sha: [u8; 32] = Sha256::digest(&body).into();
        let mut last = i64::try_from(ahead)?;
        for (store, id) in [(&one, "c"), (&two, "b"), (&one, "a")] {
            let key = format!("ward/alice/v2-files/{id}");
            block_on(store.put_if_absent(&key, body.clone(), 6, &sha, 0))?;
            let at = block_on(store.head(&key))?.ok_or("stored")?.uploaded_ms;
            assert!(at > last, "{id}: {at} is not after {last}");
            last = at;
        }
        Ok(())
    }

    #[test]
    fn fs_and_memory_blob_store_concurrent_same_key_never_overwrites(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let key = "ward/alice/v2-files/00000000000000000000000000000099";
        let body_a = b"concurrent-winner-alpha-bytes".to_vec();
        let body_b = b"concurrent-winner-bravo-bytes!".to_vec();
        let sha_a: [u8; 32] = Sha256::digest(&body_a).into();
        let sha_b: [u8; 32] = Sha256::digest(&body_b).into();

        // 1. FsBlobStore concurrent threads.
        let temp = TempBlobDir::new("fs-concurrent-same-key")?;
        let fs_store = Arc::new(FsBlobStore::open(&temp.0)?);
        let barrier = Arc::new(Barrier::new(2));
        let (fs_r1, fs_r2) = std::thread::scope(|s| {
            let st1 = Arc::clone(&fs_store);
            let b1 = Arc::clone(&barrier);
            let body1 = body_a.clone();
            let t1 = s.spawn(move || {
                b1.wait();
                block_on(st1.put_if_absent(key, body1, 29, &sha_a, 1_000))
            });
            let st2 = Arc::clone(&fs_store);
            let b2 = Arc::clone(&barrier);
            let body2 = body_b.clone();
            let t2 = s.spawn(move || {
                b2.wait();
                block_on(st2.put_if_absent(key, body2, 30, &sha_b, 1_000))
            });
            (t1.join(), t2.join())
        });
        let r1 = fs_r1.map_err(|_| "fs thread A panicked")??;
        let r2 = fs_r2.map_err(|_| "fs thread B panicked")??;
        assert!(matches!(
            (r1, r2),
            (PutBlobResult::Stored, PutBlobResult::AlreadyExists)
                | (PutBlobResult::AlreadyExists, PutBlobResult::Stored)
        ));
        let stored_fs = block_on(fs_store.get(key))?.ok_or("missing fs stored blob")?;
        if r1 == PutBlobResult::Stored {
            assert_eq!(stored_fs, body_a);
        } else {
            assert_eq!(stored_fs, body_b);
        }

        // 2. MemoryBlobStore concurrent threads.
        let mem_store = Arc::new(MemoryBlobStore::new());
        let barrier2 = Arc::new(Barrier::new(2));
        let (m_r1, m_r2) = std::thread::scope(|s| {
            let st1 = Arc::clone(&mem_store);
            let b1 = Arc::clone(&barrier2);
            let body1 = body_a.clone();
            let t1 = s.spawn(move || {
                b1.wait();
                block_on(st1.put_if_absent(key, body1, 29, &sha_a, 1_000))
            });
            let st2 = Arc::clone(&mem_store);
            let b2 = Arc::clone(&barrier2);
            let body2 = body_b.clone();
            let t2 = s.spawn(move || {
                b2.wait();
                block_on(st2.put_if_absent(key, body2, 30, &sha_b, 1_000))
            });
            (t1.join(), t2.join())
        });
        let mr1 = m_r1.map_err(|_| "mem thread A panicked")??;
        let mr2 = m_r2.map_err(|_| "mem thread B panicked")??;
        assert!(matches!(
            (mr1, mr2),
            (PutBlobResult::Stored, PutBlobResult::AlreadyExists)
                | (PutBlobResult::AlreadyExists, PutBlobResult::Stored)
        ));
        let stored_mem = block_on(mem_store.get(key))?.ok_or("missing mem stored blob")?;
        if mr1 == PutBlobResult::Stored {
            assert_eq!(stored_mem, body_a);
        } else {
            assert_eq!(stored_mem, body_b);
        }
        Ok(())
    }

    #[test]
    fn fs_blob_store_open_leaves_zero_probe_files_and_r2_error_classification_is_split(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let temp = TempBlobDir::new("hardlink-probe")?;
        let _store = FsBlobStore::open(&temp.0)?;
        let leftover: Vec<_> = std::fs::read_dir(&temp.0)?.collect::<std::io::Result<Vec<_>>>()?;
        assert!(
            leftover.is_empty(),
            "expected 0 probe files left in root after open"
        );

        let err = format_hardlink_unsupported_error(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "operation not supported",
        ));
        assert!(err.to_string().contains("hard links"));

        // Client checksum / truncation errors map to 400 bad_file; outages map to 503.
        for client_msg in [
            "R2 put failed: Your provided SHA256 checksum did not match (10037)",
            "Content-Length mismatch on upload",
            "Request body stream was aborted before completion",
            "Unexpected short body / truncated input",
        ] {
            assert!(
                matches!(
                    classify_r2_put_error(client_msg),
                    ServerError::Refused {
                        status: 400,
                        code: "bad_file",
                        ..
                    }
                ),
                "expected 400 bad_file for {client_msg}"
            );
        }
        for outage_msg in [
            "Internal error (500): R2 backend unavailable",
            "Service temporarily overloaded (503)",
            "network timeout contacting object store",
        ] {
            assert!(
                matches!(
                    classify_r2_put_error(outage_msg),
                    ServerError::Refused {
                        status: 503,
                        code: "blob_store_unavailable",
                        ..
                    }
                ),
                "expected 503 blob_store_unavailable for {outage_msg}"
            );
        }
        Ok(())
    }

    #[test]
    fn fs_blob_store_pagination_and_bulk_list_preserve_order_with_linear_metadata_visits(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let temp = TempBlobDir::new("linear-pagination")?;
        let store = FsBlobStore::open(&temp.0)?;
        let payload = b"blob-data".to_vec();
        let sha: [u8; 32] = Sha256::digest(&payload).into();

        // Mix flat files and nested directories whose names exercise '-', '/', and '0' ASCII
        // ordering (`a-b` < `a/00` < `a0`).
        let mut expected = Vec::new();
        for key in [
            "ward/alice/a-b",
            "ward/alice/a/00",
            "ward/alice/a/01",
            "ward/alice/a0",
        ] {
            block_on(store.put_if_absent(key, payload.clone(), 9, &sha, 1_000))?;
            expected.push(key.to_owned());
        }
        for i in 0..25usize {
            let key = format!("ward/alice/v2-files/{i:032x}");
            block_on(store.put_if_absent(&key, payload.clone(), 9, &sha, 1_000))?;
            expected.push(key);
        }
        expected.sort();
        let total = expected.len();

        // 1. Multi-page `list_prefix` visits file metadata O(N) times total (exactly once per
        //    returned object across all pages) and preserves exact lexicographical cursor order.
        store.reset_walk_counters();
        let mut paged_keys = Vec::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let page = block_on(store.list_prefix("ward/alice/", 5, cursor.as_deref()))?;
            pages = pages.saturating_add(1);
            paged_keys.extend(page.objects.into_iter().map(|o| o.key));
            if !page.truncated {
                assert!(page.cursor.is_none());
                break;
            }
            cursor = page.cursor;
            assert!(cursor.is_some());
        }
        assert!(pages >= 5, "expected multiple pages, got {pages}");
        assert_eq!(paged_keys, expected);
        let (paged_meta_visits, _paged_dir_reads) = store.walk_counters();
        assert_eq!(
            paged_meta_visits, total,
            "list_prefix should stat each returned file once across all pages"
        );

        // 2. Bulk traversal (`begin_bulk_list` + `next_bulk_page`) walks the directory tree once
        //    total across all pages and visits each file's metadata exactly once.
        store.reset_walk_counters();
        let mut state = block_on(store.begin_bulk_list("ward/alice/"))?;
        let mut bulk_keys = Vec::new();
        let mut bulk_pages = 0usize;
        loop {
            let page = block_on(store.next_bulk_page("ward/alice/", 5, &mut state))?;
            bulk_pages = bulk_pages.saturating_add(1);
            bulk_keys.extend(page.objects.into_iter().map(|o| o.key));
            if !page.truncated {
                assert!(page.cursor.is_none());
                break;
            }
            assert!(page.cursor.is_some());
        }
        assert_eq!(bulk_pages, pages);
        assert_eq!(bulk_keys, expected);
        let (bulk_meta_visits, bulk_dir_reads) = store.walk_counters();
        assert_eq!(bulk_meta_visits, total);
        // Directories under `ward/alice/`: root `ward/alice`, `a`, and `v2-files` = 3 dir reads total.
        assert_eq!(bulk_dir_reads, 3);
        Ok(())
    }
}
