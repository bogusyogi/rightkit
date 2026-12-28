use std::path::{Path, PathBuf};

use super::{io_error, sha_hex};
use crate::error::{SyncError, SyncResult};
use crate::storage::ledger_file_lock;
use crate::vault::{ConditionalStore, PutResult, StoredObject};

/// A [`ConditionalStore`] that can also list in pages and delete, which an archive needs to
/// reconcile and clean up.
pub trait ArchiveStore: ConditionalStore {
    /// Up to `limit` entries under `prefix` in key order. `cursor` is the opaque `next` of the
    /// page before.
    fn list_page(&self, prefix: &str, cursor: Option<&str>, limit: usize) -> SyncResult<ListPage>;
    /// Removing a key that is not there succeeds.
    fn delete(&self, key: &str) -> SyncResult<()>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListEntry {
    pub key: String,
    pub size: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ListPage {
    pub entries: Vec<ListEntry>,
    /// Pass as the next `cursor`; `None` at the end.
    pub next: Option<String>,
}

/// An object store in a local directory: a cold copy on a drive, and the store the tests use.
pub struct DirectoryStore {
    root: PathBuf,
}

impl DirectoryStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path(&self, key: &str) -> SyncResult<PathBuf> {
        let plain = key
            .split('/')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()));
        if !plain {
            return Err(SyncError::Persistence("archive key refused".into()));
        }
        Ok(self.root.join("objects").join(key))
    }

    fn put(&self, key: &str, body: &[u8], etag: Option<&str>) -> SyncResult<PutResult> {
        let path = self.path(key)?;
        let _lock = ledger_file_lock(&self.root.join("store")).map_err(SyncError::Persistence)?;
        if self.get(key)?.map(|o| o.etag).as_deref() != etag {
            return Ok(PutResult::PreconditionFailed);
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io_error)?;
        }
        rightkit_fs::atomic_write_private(&path, body)
            .map_err(|e| SyncError::Transient(e.to_string()))?;
        Ok(PutResult::Stored {
            etag: sha_hex(body),
        })
    }

    fn walk(dir: &Path, prefix: &str, out: &mut Vec<ListEntry>) -> SyncResult<()> {
        let listing = match std::fs::read_dir(dir) {
            Ok(listing) => listing,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io_error(e)),
        };
        for item in listing {
            let item = item.map_err(io_error)?;
            let name = item.file_name().to_string_lossy().into_owned();
            // Temporary files of an interrupted write carry a dot; object names never do.
            if name.contains('.') {
                continue;
            }
            let key = format!("{prefix}{name}");
            let meta = item.metadata().map_err(io_error)?;
            if meta.is_dir() {
                Self::walk(&item.path(), &format!("{key}/"), out)?;
            } else {
                out.push(ListEntry {
                    key,
                    size: meta.len(),
                });
            }
        }
        Ok(())
    }
}

impl ConditionalStore for DirectoryStore {
    fn get(&self, key: &str) -> SyncResult<Option<StoredObject>> {
        match std::fs::read(self.path(key)?) {
            Ok(body) => Ok(Some(StoredObject {
                etag: sha_hex(&body),
                body,
            })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error(e)),
        }
    }

    fn put_if_absent(&self, key: &str, body: &[u8]) -> SyncResult<PutResult> {
        self.put(key, body, None)
    }

    fn put_if_match(&self, key: &str, body: &[u8], etag: &str) -> SyncResult<PutResult> {
        self.put(key, body, Some(etag))
    }
}

impl ArchiveStore for DirectoryStore {
    fn list_page(&self, prefix: &str, cursor: Option<&str>, limit: usize) -> SyncResult<ListPage> {
        let mut all = Vec::new();
        Self::walk(&self.root.join("objects"), "", &mut all)?;
        all.retain(|e| e.key.starts_with(prefix) && cursor.is_none_or(|c| e.key.as_str() > c));
        all.sort_by(|a, b| a.key.cmp(&b.key));
        let more = all.len() > limit;
        all.truncate(limit);
        let next = all.last().filter(|_| more).map(|e| e.key.clone());
        Ok(ListPage { entries: all, next })
    }

    fn delete(&self, key: &str) -> SyncResult<()> {
        match std::fs::remove_file(self.path(key)?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io_error(e)),
            _ => Ok(()),
        }
    }
}
