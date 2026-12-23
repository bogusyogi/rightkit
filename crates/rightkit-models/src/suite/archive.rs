//! Atomic tar.gz model install — ported from HeardRight's
//! `heardright-model-store::archive_install` and adapted to the store layout:
//! archives carry a single wrapper directory (matching `tar --strip-components=1`
//! semantics in package.ps1), extracted into a staging sibling, then swapped
//! into `<entry-dir>` with the previous install moved aside first and restored
//! on failure. A deterministic aside name lets the next startup recover from a
//! kill in the narrow rename window.

use super::manifest::Manifest;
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
    install_inner(archive, dest_root, None, installed_name, limits, None)
}

/// [`install_tar_gz_limited`] of the catalogue model `spec` describes, as `dest_root/<spec.id>`:
/// an entry without a readable `manifest.json` is judged by the files `spec` lists.
pub(crate) fn install_model_tar_gz(
    archive: &Path,
    dest_root: &Path,
    spec: &Manifest,
    limits: &ExtractLimits,
) -> Result<(), String> {
    install_inner(archive, dest_root, None, &spec.id, limits, Some(spec))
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
        None,
    )
}

fn install_inner(
    archive: &Path,
    dest_root: &Path,
    expected_wrapper: Option<&str>,
    installed_name: &str,
    limits: &ExtractLimits,
    known: Option<&Manifest>,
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
        let previous = previous_aside_path(dest_root, installed_name);
        settle_replaced(&previous, &dest, known)?;
        // Never delete `dest` before the replacement is in place: a crash or a
        // failed rename between the two would leave no model at all. Move the
        // existing install aside, commit the new one, and only then drop the
        // aside copy; restore it if the commit fails.
        let aside = dest.exists().then_some(previous.as_path());
        if let Some(aside) = aside {
            let _ = drop_aside(aside);
            fs::rename(&dest, aside)
                .map_err(|err| format!("stage previous {}: {err}", dest.display()))?;
        }
        let landed = match (aside, known) {
            (Some(aside), Some(known)) => record_files(aside, known),
            _ => Ok(()),
        }
        .and_then(|()| {
            fs::rename(&staging, &dest).map_err(|err| format!("install {}: {err}", dest.display()))
        });
        match landed {
            // The replacement stands: move an app's own files over, then drop the aside.
            Ok(()) => settle_replaced(&previous, &dest, known).map(|_| ()),
            Err(err) => {
                if let Some(aside) = aside {
                    let _ = put_back(aside, &dest);
                }
                Err(err)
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

/// In a replaced entry that has no manifest: the model's files as the catalogue lists them. A
/// recovery after a kill does not know the catalogue.
pub(crate) const REPLACED_FILES: &str = ".replaced-files.json";

/// Leave the list `known` in the replaced entry `aside` when it has no manifest of its own.
fn record_files(aside: &Path, known: &Manifest) -> Result<(), String> {
    if is_link(aside) || manifest_in(aside)?.is_some() {
        return Ok(());
    }
    let json = serde_json::to_vec(known).map_err(|e| format!("serialize file list: {e}"))?;
    super::manifest::write_atomic(&aside.join(REPLACED_FILES), &json)
}

/// Make the replaced entry `aside` the installed one again.
fn put_back(aside: &Path, dest: &Path) -> std::io::Result<()> {
    fs::rename(aside, dest)?;
    if !is_link(dest) {
        let _ = fs::remove_file(dest.join(REPLACED_FILES));
    }
    Ok(())
}

/// The `manifest.json` in `dir`, `None` when there is none or it is not a store's. One that is
/// there but cannot be read is an error: nobody may guess whose files are whose.
fn manifest_in(dir: &Path) -> Result<Option<Manifest>, String> {
    read_list(&super::paths::manifest_path(dir))
}

fn read_list(path: &Path) -> Result<Option<Manifest>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}

/// Move what the replaced entry `aside` holds beside the model over into its replacement `dest`.
/// Every file the old `manifest.json` does not list is the app's; without one, `known` or the list
/// the install left ([`REPLACED_FILES`]) says what the model's files are, and without those too,
/// all of them are the app's. When it fails, `aside` still holds what was not moved, and the
/// error names it.
///
/// A replaced entry that was a link has nothing to move: the folder it points to stays as it is.
///
/// With no list on either side there is nothing to move: that is an archive install outside the
/// store, whose folder is the archive's alone.
pub(crate) fn carry_own_files(
    aside: &Path,
    dest: &Path,
    known: Option<&Manifest>,
) -> Result<(), String> {
    let carry = || -> Result<(), String> {
        if is_link(aside) {
            return Ok(());
        }
        let old = manifest_in(aside)?;
        let left = read_list(&aside.join(REPLACED_FILES))?;
        let list = old.as_ref().or(known).or(left.as_ref());
        if list.is_none() && manifest_in(dest)?.is_none() {
            return Ok(());
        }
        let owned: Vec<String> = list
            .into_iter()
            .flat_map(|manifest| &manifest.files)
            .filter(|f| f.shared.is_none())
            .map(|f| f.path.clone())
            .collect();
        crate::legacy_layout::carry_foreign(aside, dest, &owned, true).map_err(|e| e.message)
    };
    carry().map_err(|e| {
        format!(
            "{e}; the new files are in place, and the app's own files not yet moved over are kept in {}",
            aside.display()
        )
    })
}

/// Delete a replaced entry, last the files that say whose the others are: a kill part way
/// through leaves an aside that can still be told apart.
pub(crate) fn drop_aside(aside: &Path) -> Result<(), String> {
    if !is_link(aside) {
        let last = [
            super::paths::manifest_path(aside),
            aside.join(REPLACED_FILES),
            aside.join("state.json"),
        ];
        let entries: Vec<_> = fs::read_dir(aside)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        for path in entries.iter().filter(|path| !last.contains(path)) {
            remove_tree(path).map_err(|e| e.message)?;
        }
    }
    remove_tree(aside).map_err(|e| e.message)
}

/// Finish a swap that moved the entry `dest` to `aside`, whether it was cut short or not.
///
/// `dest` missing: the replacement never landed, `aside` is put back, and the answer is `true`.
/// Otherwise the replacement stands, and `aside` is dropped once the app's own files are moved
/// over ([`carry_own_files`]). When they cannot be, that is an error, and `aside` stays.
pub(crate) fn settle_replaced(
    aside: &Path,
    dest: &Path,
    known: Option<&Manifest>,
) -> Result<bool, String> {
    if !aside.exists() {
        return Ok(false);
    }
    if dest.exists() {
        carry_own_files(aside, dest, known)?;
        let _ = drop_aside(aside);
        return Ok(false);
    }
    put_back(aside, dest).map_err(|err| {
        format!(
            "recover orphaned previous install at {}: {err}",
            aside.display()
        )
    })?;
    Ok(true)
}

/// Recover from a process death during a swap ([`install_tar_gz`] and the store's install).
///
/// Killed between `rename(dest -> aside)` and `rename(staging -> dest)`, `dest` is missing and
/// the previously-working install sits one rename away at the deterministic aside path: it is
/// put back, and the answer is `true`. Killed later, the replacement stands and the aside is
/// dropped, but not before the files an app kept in it are moved over; when they cannot be, that
/// is an error, and the aside stays.
///
/// Call before trusting `dest` — the store's readiness check runs it so
/// recovery happens the next time anything asks "is this model installed?".
pub fn recover_orphaned_install(dest_root: &Path, installed_name: &str) -> Result<bool, String> {
    settle_replaced(
        &previous_aside_path(dest_root, installed_name),
        &dest_root.join(installed_name),
        None,
    )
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
