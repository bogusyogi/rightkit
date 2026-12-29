//! Durable ledger bytes. Failures are reported, never swallowed: a pass that
//! cannot persist its progress must not advance the change token.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// One lock name & primitive for every built-in ledger writer.
/// Shared with the sibling `rightkit-sync` crates; hosts do not call it.
#[doc(hidden)]
pub fn ledger_file_lock(path: &Path) -> Result<rightkit_fs::lock::FileLock, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    rightkit_fs::lock::FileLock::acquire(
        &PathBuf::from(name),
        &rightkit_fs::lock::LockOptions::wait(Duration::from_secs(10)),
    )
    .map_err(|_| "cloud sync ledger is locked by another writer".to_string())
}

pub trait LedgerStorage: Send + Sync {
    fn load(&self) -> Result<Option<Vec<u8>>, String>;
    fn save(&self, bytes: &[u8]) -> Result<(), String>;
}

/// Atomic, durable, owner-only write (temp file, fsync, rename, fsync directory) to one file,
/// through `rightkit_fs::atomic_write_private`.
pub struct FileStorage {
    path: PathBuf,
}

impl FileStorage {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Caller must hold `ledger_file_lock` for this path across validation & replacement.
    #[doc(hidden)]
    pub fn save_locked(&self, bytes: &[u8]) -> Result<(), String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        rightkit_fs::atomic_write_private(&self.path, bytes).map_err(|e| e.to_string())
    }
}

impl LedgerStorage for FileStorage {
    fn load(&self) -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(&self.path) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        let _lock = ledger_file_lock(&self.path)?;
        self.save_locked(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_storage_round_trips_replaces_and_leaves_no_temp_files() {
        let dir = std::env::temp_dir().join(format!("rk-sync-storage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = FileStorage::new(dir.join("nested").join("ledger.json"));
        assert_eq!(store.load().unwrap(), None);
        store.save(b"one").unwrap();
        store.save(b"two").unwrap();
        assert_eq!(store.load().unwrap().as_deref(), Some(&b"two"[..]));
        let mut names: Vec<_> = std::fs::read_dir(dir.join("nested"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        // The lock file stays by design: deleting it would let two writers lock different files.
        assert_eq!(names, ["ledger.json", "ledger.json.lock"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
