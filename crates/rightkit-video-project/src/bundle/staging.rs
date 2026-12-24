//! The destination check, the private staging folder and the exclusive publish.

use std::fs;
use std::path::{Path, PathBuf};

use super::{io, BundleError};

/// Checks that `dir` does not exist or is an empty folder; `true` when it exists.
pub(super) fn check_target(dir: &Path, what: &str) -> Result<bool, BundleError> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => {
            let occupied = fs::read_dir(dir)
                .map_err(|e| io(format!("reading {}", dir.display()), e))?
                .next()
                .is_some();
            if occupied {
                return Err(BundleError::bad(format!(
                    "{what} {} is not empty; bundles are never merged into existing folders",
                    dir.display()
                )));
            }
            Ok(true)
        }
        Ok(_) => Err(BundleError::bad(format!(
            "{what} {} exists and is not a folder",
            dir.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io(format!("inspecting {}", dir.display()), e)),
    }
}

/// A private staging folder next to the destination, created exclusively by this call. Every
/// member is written into it; [`Staging::publish`] then moves it to the destination only when the
/// destination is absent (or an empty folder, removed non-recursively). Dropped unpublished it
/// removes only the staging folder, so a failure never touches a destination, pre-existing or
/// made by a concurrent writer.
pub(super) struct Staging {
    tmp: tempfile::TempDir,
    dest: PathBuf,
}

impl Staging {
    pub(super) fn new(dest: &Path, prefix: &str) -> Result<Self, BundleError> {
        let parent = match dest.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        fs::create_dir_all(parent).map_err(|e| io(format!("creating {}", parent.display()), e))?;
        let tmp = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(parent)
            .map_err(|e| io(format!("staging beside {}", dest.display()), e))?;
        Ok(Self {
            tmp,
            dest: dest.to_path_buf(),
        })
    }

    pub(super) fn path(&self) -> &Path {
        self.tmp.path()
    }

    /// Moves the staged folder to the destination. A destination that was an empty folder is
    /// removed with a non-recursive `remove_dir` (refused if anything has appeared in it); the
    /// rename then fails onto anything that exists, so nothing a concurrent writer made is replaced.
    pub(super) fn publish(self, existed: bool) -> Result<(), BundleError> {
        let occupied = |dest: &Path, e: std::io::Error| {
            BundleError::bad(format!(
                "destination {} was filled by another writer while the bundle was staged ({e}); nothing was replaced",
                dest.display()
            ))
        };
        if existed {
            match fs::remove_dir(&self.dest) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(occupied(&self.dest, e)),
            }
        }
        // The owner's exclusive rename, with its refusals propagated as they are: it fails with
        // `AlreadyExists` onto anything that exists and refuses a bad destination name; there is no
        // fallback around it, so nothing the owner refuses is retried by a plain rename.
        match rightkit_fs::rename_exclusive(self.path(), &self.dest) {
            Ok(()) => {}
            Err(e @ rightkit_fs::FsError::AlreadyExists(_)) => {
                return Err(occupied(&self.dest, std::io::Error::other(e)));
            }
            Err(e) => {
                return Err(io(
                    format!("publishing the bundle to {}", self.dest.display()),
                    std::io::Error::other(e),
                ));
            }
        }
        // The staging path is now the destination; do not let the guard delete it.
        std::mem::forget(self.tmp);
        Ok(())
    }
}
