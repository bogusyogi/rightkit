//! Atomic tar.gz model install — ported from HeardRight's
//! `heardright-model-store::archive_install` and adapted to the store layout:
//! archives carry a single wrapper directory (matching `tar --strip-components=1`
//! semantics in package.ps1), extracted into a staging sibling, then swapped
//! into `<entry-dir>` with the previous install moved aside first and restored
//! on failure. A deterministic aside name lets the next startup recover from a
//! kill in the narrow rename window.

use super::manifest;
pub use crate::archive_core::ExtractLimits;
use crate::archive_core::{self, Compression};
use crate::store::{is_link, remove_tree};
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Extract `archive` (a `.tar.gz` whose members live under one wrapper dir)
/// and install it as `dest_root/<installed_name>`. Any previous install is
/// preserved until the replacement verifies and commits. The extraction is bounded by
/// [`ExtractLimits::DEFAULT`]; [`install_tar_gz_limited`] takes the caller's own.
pub fn install_tar_gz(
    archive: &Path,
    dest_root: &Path,
    installed_name: &str,
) -> Result<(), String> {
    install_tar_gz_limited(archive, dest_root, installed_name, &ExtractLimits::DEFAULT)
}

/// [`install_tar_gz`] within `limits`: a member count, a per-file size or a total size past a
/// limit fails the install before the previous install is touched.
pub fn install_tar_gz_limited(
    archive: &Path,
    dest_root: &Path,
    installed_name: &str,
    limits: &ExtractLimits,
) -> Result<(), String> {
    install_inner(archive, dest_root, None, installed_name, limits)
}

/// Like [`install_tar_gz`], but the archive's single top-level directory must be named
/// exactly `expected_wrapper`. A different top-level name, or a second top-level entry, is
/// refused before anything is installed: the previous install (if any) is untouched and
/// nothing is left behind. `expected_wrapper` must be one plain path component. Bounded by
/// [`ExtractLimits::DEFAULT`]; [`install_tar_gz_expecting_limited`] takes the caller's own.
pub fn install_tar_gz_expecting(
    archive: &Path,
    dest_root: &Path,
    expected_wrapper: &str,
    installed_name: &str,
) -> Result<(), String> {
    install_tar_gz_expecting_limited(
        archive,
        dest_root,
        expected_wrapper,
        installed_name,
        &ExtractLimits::DEFAULT,
    )
}

/// [`install_tar_gz_expecting`] within `limits` (see [`install_tar_gz_limited`]).
pub fn install_tar_gz_expecting_limited(
    archive: &Path,
    dest_root: &Path,
    expected_wrapper: &str,
    installed_name: &str,
    limits: &ExtractLimits,
) -> Result<(), String> {
    validate_dir_name(expected_wrapper)?;
    install_inner(
        archive,
        dest_root,
        Some(expected_wrapper),
        installed_name,
        limits,
    )
}

fn install_inner(
    archive: &Path,
    dest_root: &Path,
    expected_wrapper: Option<&str>,
    installed_name: &str,
    limits: &ExtractLimits,
) -> Result<(), String> {
    validate_dir_name(installed_name)?;
    fs::create_dir_all(dest_root)
        .map_err(|err| format!("create {}: {err}", dest_root.display()))?;

    let staging = dest_root.join(format!(
        ".{installed_name}.installing-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|err| format!("create {}: {err}", staging.display()))?;

    let result = archive_core::unpack_wrapped_limited(
        archive,
        Compression::Gzip,
        &staging,
        expected_wrapper,
        limits,
    )
    .and_then(|()| {
        let dest = dest_root.join(installed_name);
        // An aside an earlier kill left may be the only copy, or hold an app's files: settle it
        // before its name is used again.
        recover_orphaned_install(dest_root, installed_name)?;
        // Never delete `dest` before the replacement is in place: a crash or a
        // failed rename between the two would leave no model at all. Move the
        // existing install aside, commit the new one, and only then drop the
        // aside copy; restore it if the commit fails.
        let aside = dest
            .exists()
            .then(|| previous_aside_path(dest_root, installed_name));
        if let Some(aside) = aside.as_ref() {
            let _ = drop_aside(aside);
            fs::rename(&dest, aside)
                .map_err(|err| format!("stage previous {}: {err}", dest.display()))?;
        }
        match fs::rename(&staging, &dest) {
            // The replacement stands: move an app's own files over, then drop the aside.
            Ok(()) => recover_orphaned_install(dest_root, installed_name).map(|_| ()),
            Err(err) => {
                if let Some(aside) = aside.as_ref() {
                    let _ = fs::rename(aside, &dest);
                }
                Err(format!("install {}: {err}", dest.display()))
            }
        }
    });

    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Deterministic aside path — a fixed name (no PID or timestamp), so
/// [`recover_orphaned_install`] can find it after a crash without guessing.
/// Only one install of a given `installed_name` is ever in flight at a time
/// (the entry lock guarantees it), so a fixed name cannot collide.
pub(crate) fn previous_aside_path(dest_root: &Path, installed_name: &str) -> PathBuf {
    dest_root.join(format!(".{installed_name}.previous-aside"))
}

/// Move what the replaced entry `aside` holds beside the model over into its replacement `dest`:
/// every file the old `manifest.json` does not list is the app's. Without a readable manifest
/// that is every file. When it fails, `aside` still holds what was not moved, and the error
/// names it.
pub(crate) fn carry_own_files(aside: &Path, dest: &Path) -> Result<(), String> {
    let owned: Vec<String> = match manifest::read_manifest(aside) {
        Ok(Some(manifest)) => manifest
            .files
            .into_iter()
            .filter(|f| f.shared.is_none())
            .map(|f| f.path)
            .collect(),
        _ => Vec::new(),
    };
    crate::legacy_layout::carry_foreign(aside, dest, &owned, true).map_err(|e| {
        format!(
            "{}; the new files are in place, and the app's own files not yet moved over are kept in {}",
            e.message,
            aside.display()
        )
    })
}

/// Delete a replaced entry, its `manifest.json` last: a kill part way through leaves an aside
/// that still says which of its files are the model's.
pub(crate) fn drop_aside(aside: &Path) -> Result<(), String> {
    if !is_link(aside) {
        let manifest = super::paths::manifest_path(aside);
        let entries: Vec<_> = fs::read_dir(aside)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        for path in entries.iter().filter(|path| **path != manifest) {
            remove_tree(path).map_err(|e| e.message)?;
        }
    }
    remove_tree(aside).map_err(|e| e.message)
}

/// Recover from a process death during a swap ([`install_tar_gz`] and the store's install).
///
/// Killed between `rename(dest -> aside)` and `rename(staging -> dest)`, `dest` is missing and
/// the previously-working install sits one rename away at the deterministic aside path: it is
/// put back, and the answer is `true`.
///
/// Killed after the second rename, the replacement stands and the aside is dropped, but not
/// before the files an app kept in it are moved over. When they cannot be, that is an error, and
/// the aside stays. Only when neither side has a `manifest.json` is there nothing to move: that
/// is an archive install outside the store, whose folder is the archive's alone.
///
/// Call before trusting `dest` — the store's readiness check runs it so
/// recovery happens the next time anything asks "is this model installed?".
pub fn recover_orphaned_install(dest_root: &Path, installed_name: &str) -> Result<bool, String> {
    let aside = previous_aside_path(dest_root, installed_name);
    if !aside.exists() {
        return Ok(false);
    }
    let dest = dest_root.join(installed_name);
    if dest.exists() {
        let has_manifest = |dir: &Path| matches!(manifest::read_manifest(dir), Ok(Some(_)));
        if has_manifest(&aside) || has_manifest(&dest) {
            carry_own_files(&aside, &dest)?;
        }
        let _ = drop_aside(&aside);
        return Ok(false);
    }
    fs::rename(&aside, &dest).map_err(|err| {
        format!(
            "recover orphaned previous install at {}: {err}",
            aside.display()
        )
    })?;
    Ok(true)
}

/// Stale staging dirs from dead installs: `<name>.installing-*` siblings in
/// `dest_root`; they are never valid installs. A `.previous-aside` is not touched: it can be the
/// only copy of a model or hold an app's files, and [`recover_orphaned_install`] settles it.
/// Nothing in RightKit calls this; it goes in the next breaking release.
pub fn cleanup_staging_dirs(dest_root: &Path) {
    let Ok(entries) = fs::read_dir(dest_root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with('.') && name.contains(".installing-") {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn validate_dir_name(name: &str) -> Result<(), String> {
    let path = Path::new(name);
    let mut components = path.components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(part)), None) if part == OsStr::new(name) => Ok(()),
        _ => Err(format!("invalid store entry name {name:?}")),
    }
}
