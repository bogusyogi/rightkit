//! Store-wide advisory lock on the database, from rightkit-db (`StoreLock`).
//!
//! A process that keeps connections to `<db>` open holds the shared guard for as long as they
//! live. The lock file is `<db>.store-lock` beside the database (`rightkit_db::store_lock_path`).
use rightkit_db::encrypted_lifecycle::Key;
use rightkit_db::StoreLock;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The open database, its shared guard and the key that opened it.
static HELD: Mutex<Option<(PathBuf, StoreLock, Key)>> = Mutex::new(None);

/// Keep the shared guard and key of an open until [`release`]. Returns true when this call kept the
/// guard, false when this process already holds one for the same path (the new guard is dropped;
/// the key is still updated).
pub(crate) fn adopt(db_path: &Path, guard: StoreLock, key: Key) -> bool {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((path, _, opened)) = held.as_mut() {
        if path == db_path {
            *opened = key;
            return false;
        }
    }
    // A guard for another path (a moved folder) is dropped here.
    *held = Some((db_path.to_path_buf(), guard, key));
    true
}

/// The key that opened the database this process holds, restricted to `db_path` when given.
pub(crate) fn opened_key(db_path: Option<&Path>) -> Option<Key> {
    HELD.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|(path, _, _)| db_path.is_none_or(|wanted| wanted == path))
        .map(|(_, _, key)| key.clone())
}

/// Drop the shared guard and key taken by an open. Call after the writer and every pooled reader are
/// closed (for example before a replace or a lock transition hands the store to another process).
pub fn release() {
    *HELD.lock().unwrap_or_else(|e| e.into_inner()) = None;
}
