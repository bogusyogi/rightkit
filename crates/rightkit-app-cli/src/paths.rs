//! Paths named on a command line.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// `value`, made absolute against the current directory.
pub fn resolve_path(value: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(path))
    }
}
/// `path`, canonical up to its nearest existing ancestor, with the missing components appended.
pub fn canonical_nearest_existing(path: &Path) -> Result<PathBuf, String> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        resolve_path(&path.to_string_lossy())?
    };
    let mut cursor = absolute.as_path();
    let mut missing = Vec::<OsString>::new();
    loop {
        match fs::symlink_metadata(cursor) {
            Ok(_) => {
                let mut canonical = fs::canonicalize(cursor).map_err(|e| e.to_string())?;
                for component in missing.iter().rev() {
                    canonical.push(component);
                }
                return Ok(canonical);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let name = cursor
                    .file_name()
                    .ok_or("cannot normalize path without existing ancestor")?;
                missing.push(name.to_os_string());
                cursor = cursor
                    .parent()
                    .ok_or("cannot normalize path without existing ancestor")?;
            }
            Err(error) => return Err(format!("cannot inspect path: {error}")),
        }
    }
}

/// Refuses a state directory inside any selected root, comparing canonical paths.
pub fn ensure_state_directory_outside_roots(
    state_directory: &Path,
    roots: &[PathBuf],
) -> Result<(), String> {
    let state = canonical_nearest_existing(state_directory)?;
    for root in roots {
        let root = canonical_nearest_existing(root)?;
        if state == root || state.starts_with(&root) {
            return Err(format!(
                "--state-dir must be outside selected scan roots (state: {}; root: {})",
                state.display(),
                root.display()
            ));
        }
    }
    Ok(())
}
