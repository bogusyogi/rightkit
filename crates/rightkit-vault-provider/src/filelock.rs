//! One writer at a time across processes. On Apple the app and the AutoFill extension are two processes over one vault
//! file in the App Group, and each write is a read-modify-write of that file. [`hold`] takes an advisory lock on a
//! sibling `<vault>.lock` file for the length of one such write; readers need no lock, because the vault replaces its
//! file atomically.
//!
//! The lock is held for one local step and never across a request: iOS ends a process that is suspended while it holds a
//! file lock in a shared container.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use crate::error::Failure;

/// Released when dropped.
pub(crate) struct WriteLock {
    _file: File,
}

fn lock_path(vault_path: &Path) -> PathBuf {
    let mut name = vault_path.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

/// Waits for every other writer of the vault at `vault_path`.
pub(crate) fn hold(vault_path: &Path) -> Result<WriteLock, Failure> {
    let failed = |_| Failure::internal("the vault write lock could not be taken");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path(vault_path))
        .map_err(failed)?;
    file.lock().map_err(failed)?;
    Ok(WriteLock { _file: file })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_writer_waits_for_the_first() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let vault = dir.path().join("v.rkpv");
        let first = hold(&vault)?;
        let other = OpenOptions::new().write(true).open(lock_path(&vault))?;
        assert!(other.try_lock().is_err());
        drop(first);
        assert!(other.try_lock().is_ok());
        Ok(())
    }
}
