//! Portable async blob storage trait (`BlobStore`) for sealed attachments (`/v2/files*`)
//! and account erase sweeps, shared between Cloudflare R2 (`R2BlobStore` in `rightkit-vault-sync-worker`),
//! local filesystem (`FsBlobStore` for native self-host), and `MemoryBlobStore` (tests).

use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::error::{Result, ServerError};

/// Largest sealed file one upload may carry (`50 MiB + 800 * 16` matching `packages/sync-worker/src/v2/limits.ts`).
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

/// Portable async blob storage backend (`?Send` for Cloudflare Workers `JsFuture`).
#[async_trait(?Send)]
pub trait BlobStore {
    /// Returns `false` when no blob backend is configured (e.g., Worker without `BLOBS` binding).
    fn is_available(&self) -> bool {
        true
    }

    async fn head(&self, key: &str) -> Result<Option<BlobHead>>;
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>>;
    async fn put(&self, key: &str, body: Vec<u8>, sha256: &[u8; 32], now_ms: i64) -> Result<()>;
    async fn delete_keys(&self, keys: &[String]) -> Result<usize>;
    async fn list_prefix(
        &self,
        prefix: &str,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<BlobListPage>;
}

fn unavailable() -> ServerError {
    ServerError::refused(503, "blob_store_unavailable", "this worker stores no files")
}

/// Placeholder [`BlobStore`] used when no blob backend is bound.
///
/// File endpoints fail closed with `503 blob_store_unavailable`; account erase deletes `0` blobs cleanly.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopBlobStore;

#[async_trait(?Send)]
impl BlobStore for NoopBlobStore {
    fn is_available(&self) -> bool {
        false
    }

    async fn head(&self, _key: &str) -> Result<Option<BlobHead>> {
        Err(unavailable())
    }

    async fn get(&self, _key: &str) -> Result<Option<Vec<u8>>> {
        Err(unavailable())
    }

    async fn put(
        &self,
        _key: &str,
        _body: Vec<u8>,
        _sha256: &[u8; 32],
        _now_ms: i64,
    ) -> Result<()> {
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

    async fn put(&self, key: &str, body: Vec<u8>, sha256: &[u8; 32], now_ms: i64) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| ServerError::Storage("memory blob lock poisoned".to_owned()))?;
        guard.insert(
            key.to_owned(),
            MemoryBlob {
                body,
                sha256: *sha256,
                uploaded_ms: now_ms,
            },
        );
        Ok(())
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

fn is_safe_key_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 128
        && seg != "."
        && seg != ".."
        && !seg.starts_with('.')
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'-'))
}

/// Validate a logical blob key (`seg1/seg2/...`) against path traversal, absolute paths,
/// empty segments, dotfiles, backslashes, or non-ASCII characters.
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

/// Filesystem-backed [`BlobStore`] for the native self-host carrier.
///
/// Enforces strict segment validation against path traversal, writes atomically via a same-directory
/// temporary file + `sync_all` + `rename`, and verifies SHA-256 on writes and heads.
#[cfg(not(target_arch = "wasm32"))]
pub struct FsBlobStore {
    root: std::path::PathBuf,
    tmp_counter: std::sync::atomic::AtomicU64,
}

#[cfg(not(target_arch = "wasm32"))]
impl FsBlobStore {
    pub fn open(root: impl Into<std::path::PathBuf>) -> Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root).map_err(|e| ServerError::Storage(e.to_string()))?;
        Ok(Self {
            root,
            tmp_counter: std::sync::atomic::AtomicU64::new(1),
        })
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

    fn collect_files(
        dir: &std::path::Path,
        logical_prefix: &str,
        out: &mut Vec<BlobEntry>,
    ) -> Result<()> {
        let read_dir = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(ServerError::Storage(err.to_string())),
        };
        for entry_res in read_dir {
            let entry = entry_res.map_err(|e| ServerError::Storage(e.to_string()))?;
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else {
                continue;
            };
            // Skip in-flight atomic temp files or dotfiles.
            if name.starts_with('.') {
                continue;
            }
            let file_type = entry
                .file_type()
                .map_err(|e| ServerError::Storage(e.to_string()))?;
            let key = format!("{logical_prefix}/{name}");
            if file_type.is_dir() {
                Self::collect_files(&entry.path(), &key, out)?;
            } else if file_type.is_file() {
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
        Ok(())
    }

    fn hash_file(path: &std::path::Path) -> Result<[u8; 32]> {
        use sha2::{Digest, Sha256};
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

    async fn put(&self, key: &str, body: Vec<u8>, sha256: &[u8; 32], _now_ms: i64) -> Result<()> {
        use sha2::{Digest, Sha256};
        use std::io::Write as _;

        let digest: [u8; 32] = Sha256::digest(&body).into();
        if digest != *sha256 {
            return Err(ServerError::refused(
                400,
                "bad_file",
                "the bytes do not match x-rightkit-sha256",
            ));
        }

        let target = self.key_path(key)?;
        let Some(parent) = target.parent() else {
            return Err(ServerError::Storage("missing blob parent dir".to_owned()));
        };
        std::fs::create_dir_all(parent).map_err(|e| ServerError::Storage(e.to_string()))?;

        let seq = self
            .tmp_counter
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_path = parent.join(format!(".tmp-{}-{seq}", std::process::id()));

        let write_result = (|| -> std::io::Result<()> {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(&body)?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(ServerError::Storage(err.to_string()));
        }
        if let Err(err) = std::fs::rename(&tmp_path, &target) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(ServerError::Storage(err.to_string()));
        }
        Ok(())
    }

    async fn delete_keys(&self, keys: &[String]) -> Result<usize> {
        let mut removed = 0usize;
        for key in keys {
            let path = self.key_path(key)?;
            match std::fs::remove_file(&path) {
                Ok(()) => removed = removed.saturating_add(1),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(ServerError::Storage(err.to_string())),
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
        let (dir, segments) = self.prefix_dir(prefix)?;
        let logical_base = segments.join("/");
        let mut all = Vec::new();
        Self::collect_files(&dir, &logical_base, &mut all)?;
        all.sort_by(|a, b| a.key.cmp(&b.key));

        let effective_limit = limit.max(1);
        let mut objects = Vec::new();
        let mut truncated = false;
        for entry in all {
            if !entry.key.starts_with(prefix) {
                continue;
            }
            if let Some(after) = cursor {
                if entry.key.as_str() <= after {
                    continue;
                }
            }
            if objects.len() >= effective_limit {
                truncated = true;
                break;
            }
            objects.push(entry);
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::service::block_on;
    use sha2::{Digest, Sha256};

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
    fn fs_blob_store_round_trip_pagination_delete_and_path_traversal_rejection(
    ) -> core::result::Result<(), Box<dyn std::error::Error>> {
        let temp = TempBlobDir::new("fs-roundtrip")?;
        let store = FsBlobStore::open(&temp.0)?;

        // Path traversal, absolute path, dotfile, backslash, and empty segment are all refused.
        for bad_key in [
            "../escape",
            "ward/alice/../bob/file",
            "/etc/passwd",
            "ward\\alice\\file",
            "ward/alice/.hidden",
            "ward//alice/file",
            "",
        ] {
            assert!(validate_blob_key(bad_key).is_err());
            assert!(block_on(store.head(bad_key)).is_err());
            assert!(block_on(store.get(bad_key)).is_err());
            assert!(block_on(store.put(bad_key, b"x".to_vec(), &[0u8; 32], 1_000)).is_err());
        }

        let key1 = "ward/alice/v2-files/00000000000000000000000000000001";
        let key2 = "ward/alice/v2-files/00000000000000000000000000000002";
        let body1 = b"sealed-attachment-1".to_vec();
        let body2 = b"sealed-attachment-22".to_vec();
        let sha1: [u8; 32] = Sha256::digest(&body1).into();
        let sha2: [u8; 32] = Sha256::digest(&body2).into();

        // Wrong sha256 rejected without storing.
        assert!(block_on(store.put(key1, body1.clone(), &[0xffu8; 32], 1_000)).is_err());
        assert_eq!(block_on(store.head(key1))?, None);

        // Store two files atomically.
        block_on(store.put(key1, body1.clone(), &sha1, 1_000))?;
        block_on(store.put(key2, body2.clone(), &sha2, 2_000))?;

        let head1 = block_on(store.head(key1))?.ok_or("missing head1")?;
        assert_eq!(head1.size, u64::try_from(body1.len())?);
        assert_eq!(head1.sha256, Some(sha1));
        assert_eq!(block_on(store.get(key1))?, Some(body1));

        // Paginated listing (limit = 1).
        let page1 = block_on(store.list_prefix("ward/alice/v2-files/", 1, None))?;
        assert_eq!(page1.objects.len(), 1);
        assert!(page1.truncated);
        assert_eq!(page1.objects.first().map(|o| o.key.as_str()), Some(key1));
        let page2 =
            block_on(store.list_prefix("ward/alice/v2-files/", 1, page1.cursor.as_deref()))?;
        assert_eq!(page2.objects.len(), 1);
        assert!(!page2.truncated);
        assert_eq!(page2.objects.first().map(|o| o.key.as_str()), Some(key2));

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
}
