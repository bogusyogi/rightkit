//! Versioned snapshot files: `{"version": N, "data": ...}`, used by a host app to retain
//! rebuildable state.
//!
//! The file is read and replaced through `rightkit-app-settings`'
//! [`read_rebuildable_snapshot`] and [`replace_rebuildable_snapshot`], which keep the flat-file
//! rules of the owner's store without its whole-document tree: a write is an atomic, owner-only
//! replace, a file that does not parse is treated as absent (the damaged bytes are kept beside it
//! as a quarantined copy, never silently replaced), and a file from a newer version is left as it
//! is. The data is deserialised straight from the file's bytes and serialised once on a save, so a
//! large history costs about its own size in memory, not many copies of it. The bytes on disk keep
//! the shape earlier builds wrote and read (`version`, `data`, in either key order), so no
//! snapshot is invalidated and an older build still reads what a newer one saves at the same
//! version.

use rightkit_app_settings::{read_rebuildable_snapshot, replace_rebuildable_snapshot};
use serde::{Serialize, de::DeserializeOwned};
use std::io;
use std::path::Path;

/// The data saved at `version` in `path`, or `None` when the file is missing, unreadable, does not
/// parse, is from another version, or its data is not a `T`.
pub fn load<T: DeserializeOwned>(path: &Path, version: u32) -> Option<T> {
    read_rebuildable_snapshot(path, version).ok().flatten()
}

/// [`load`], or `T::default()`.
pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path, version: u32) -> T {
    load(path, version).unwrap_or_default()
}

/// Replace the snapshot in `path` with `data` at `version`, creating the folder. Atomic: a reader
/// never sees a partial file, and a failed write leaves the old file in place. A file from a newer
/// version is not overwritten (the write fails).
pub fn save<T: Serialize>(path: &Path, version: u32, data: &T) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    replace_rebuildable_snapshot(path, version, data).map_err(io::Error::other)
}
