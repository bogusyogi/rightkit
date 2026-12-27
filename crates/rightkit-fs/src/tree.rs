//! Recursive directory copy that refuses to overwrite by default and keeps symlinks as symlinks,
//! and [`remove_tree`], a recursive remove that never follows a link.
//!
//! [`copy_tree`] copies a file, a symlink or a directory tree to a destination that does not exist
//! yet. It is not atomic as a whole: a failure part-way leaves the entries already copied in place and
//! returns the error, so a caller that needs all-or-nothing copies into a fresh staging directory and
//! publishes that with [`crate::rename_exclusive`] or [`crate::swap_paths`].
//!
//! Each file is written to an exclusive (`O_EXCL`) sibling temporary file and then renamed onto its
//! destination, so a destination that is a symlink or a hard link is replaced as an entry and never
//! written through: its target (or the source, when the destination is a hard link to it) is not
//! truncated. A copy whose destination resolves to the source or below it is refused before anything
//! is created.

use crate::error::{FsError, Result};
use crate::file_key::FileKey;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// How [`copy_tree`] treats existing destinations and symlinks. Both fields are explicit: there is
/// no default, because either choice can lose or silently keep data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyOptions {
    /// When true, an entry that already exists at its destination stops the copy with
    /// [`FsError::AlreadyExists`]; nothing existing is ever written over. When false, an existing
    /// destination file or symlink is replaced, and an existing destination directory is merged
    /// into.
    pub no_overwrite: bool,
    /// When true, a symlink is recreated as a symlink with the same target text, whatever it points
    /// at. When false, a symlink to a file is copied as that file's bytes, and a symlink to a
    /// directory is refused (it is not followed, so a link cycle cannot make the copy run forever).
    pub keep_symlinks: bool,
}

impl CopyOptions {
    /// Options with both choices named, for a call site that reads clearly.
    pub const fn new(no_overwrite: bool, keep_symlinks: bool) -> Self {
        Self {
            no_overwrite,
            keep_symlinks,
        }
    }
}

/// Copy the file, symlink or directory tree at `src` to `dst`.
///
/// Directories are created before their contents; a file keeps its permission bits; a symlink is
/// handled as [`CopyOptions::keep_symlinks`] says. Entries are copied in directory order, not
/// sorted. `dst` must not be the source or inside it: both are resolved through every existing
/// ancestor (relative or absolute spelling, symlinked parents, case) before anything is created, and a
/// path that cannot be resolved is refused. `src` must exist. Errors carry the path they concern.
pub fn copy_tree(src: &Path, dst: &Path, options: CopyOptions) -> Result<()> {
    let inside = || {
        FsError::io(
            dst,
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "the destination is inside the source tree",
            ),
        )
    };
    // Lexical first (cheap, and it holds even if resolution later fails).
    if dst.starts_with(src) {
        return Err(inside());
    }
    let src_meta = fs::symlink_metadata(src).map_err(|e| FsError::io(src, e))?;
    if src_meta.is_dir() {
        let absolute = |p: &Path| std::path::absolute(p).map_err(|e| FsError::io(p, e));
        let (real_src, abs_dst) = (absolute(src)?, absolute(dst)?);
        match crate::contain::resolved_within(&real_src, &abs_dst) {
            Ok(false) => {}
            Ok(true) => return Err(inside()),
            Err(e) => return Err(FsError::io(dst, io::Error::from(e))),
        }
    }
    copy_entry(src, dst, options)
}

fn copy_entry(src: &Path, dst: &Path, options: CopyOptions) -> Result<()> {
    let meta = fs::symlink_metadata(src).map_err(|e| FsError::io(src, e))?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        if options.keep_symlinks {
            return copy_link(src, dst, options.no_overwrite);
        }
        let followed = fs::metadata(src).map_err(|e| FsError::io(src, e))?;
        if followed.is_dir() {
            return Err(FsError::io(
                src,
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "a symlink to a directory is not followed by copy_tree",
                ),
            ));
        }
        return copy_file(src, dst, options.no_overwrite, &followed);
    }
    if kind.is_dir() {
        return copy_dir(src, dst, options);
    }
    if kind.is_file() {
        return copy_file(src, dst, options.no_overwrite, &meta);
    }
    Err(FsError::NotAFile(src.to_path_buf()))
}

fn copy_dir(src: &Path, dst: &Path, options: CopyOptions) -> Result<()> {
    let created = match fs::create_dir(dst) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if options.no_overwrite {
                return Err(FsError::AlreadyExists(dst.to_path_buf()));
            }
            let existing = fs::symlink_metadata(dst).map_err(|e| FsError::io(dst, e))?;
            if !existing.is_dir() {
                return Err(FsError::io(
                    dst,
                    io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "a non-directory exists where the directory should go",
                    ),
                ));
            }
            false
        }
        Err(e) => return Err(FsError::io(dst, e)),
    };
    let entries = fs::read_dir(src).map_err(|e| FsError::io(src, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| FsError::io(src, e))?;
        copy_entry(&entry.path(), &dst.join(entry.file_name()), options)?;
    }
    // Permissions last: a read-only source directory must not stop its own contents being written.
    // Only a directory this call created takes the source's permissions.
    if created {
        let perms = fs::metadata(src)
            .map_err(|e| FsError::io(src, e))?
            .permissions();
        fs::set_permissions(dst, perms).map_err(|e| FsError::io(dst, e))?;
    }
    Ok(())
}

fn copy_file(src: &Path, dst: &Path, no_overwrite: bool, meta: &fs::Metadata) -> Result<()> {
    let mut input = File::open(src).map_err(|e| FsError::io(src, e))?;
    // A destination that is the very file being read (a hard link to it) is refused, not replaced
    // by a lookalike. A symlink at `dst` is not an alias of its own: it is replaced as an entry.
    if let Ok(existing) = fs::symlink_metadata(dst) {
        if no_overwrite {
            return Err(FsError::AlreadyExists(dst.to_path_buf()));
        }
        if !existing.file_type().is_symlink() {
            if let (Ok(a), Ok(b)) = (FileKey::of_file(&input, src), FileKey::of_path(dst)) {
                if a == b {
                    return Err(FsError::io(
                        dst,
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "the destination is the source file",
                        ),
                    ));
                }
            }
        }
    }
    let (temp, mut output) = create_sibling_temp(dst, meta)?;
    let result = (|| -> Result<()> {
        io::copy(&mut input, &mut output).map_err(|e| FsError::io(&temp, e))?;
        output
            .set_permissions(meta.permissions())
            .map_err(|e| FsError::io(&temp, e))?;
        drop(output);
        if no_overwrite {
            crate::atomic::rename_exclusive(&temp, dst)
        } else {
            fs::rename(&temp, dst).map_err(|e| FsError::io(dst, e))
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// A fresh name next to `dst` (same directory, so a rename onto `dst` stays on one volume).
fn sibling_temp_name(dst: &Path, tag: &str) -> Result<PathBuf> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = match dst.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let name = dst
        .file_name()
        .ok_or_else(|| FsError::BadName(dst.display().to_string()))?
        .to_string_lossy()
        .chars()
        .take(100)
        .collect::<String>();
    Ok(dir.join(format!(
        ".{name}.rk-{tag}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )))
}

/// Create a fresh file next to `dst` (same directory, so a rename onto `dst` stays on one volume)
/// with `create_new`, which never follows a link and never reuses a name. On Unix it is created with
/// the source's permission bits so it is never wider than the file it copies.
fn create_sibling_temp(dst: &Path, meta: &fs::Metadata) -> Result<(PathBuf, File)> {
    let mut last = None;
    for _ in 0..16 {
        let temp = sibling_temp_name(dst, "copy")?;
        let mut open = OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            open.mode(meta.permissions().mode() & 0o7777);
        }
        #[cfg(not(unix))]
        let _ = meta;
        match open.open(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(FsError::io(&temp, e)),
        }
    }
    Err(FsError::io(
        dst,
        last.unwrap_or_else(|| io::Error::other("no free temporary name")),
    ))
}

fn copy_link(src: &Path, dst: &Path, no_overwrite: bool) -> Result<()> {
    let target = fs::read_link(src).map_err(|e| FsError::io(src, e))?;
    // Whether the link points at a directory decides the Windows link kind; a dangling link is a
    // file link.
    let target_is_dir = fs::metadata(src).map(|m| m.is_dir()).unwrap_or(false);
    if no_overwrite {
        // Creating a link never follows or replaces what is at `dst`.
        return create_link(&target, dst, target_is_dir).map_err(|e| map_exists(dst, e, true));
    }
    if let Ok(existing) = fs::symlink_metadata(dst) {
        if existing.is_dir() && !existing.file_type().is_symlink() {
            return Err(FsError::io(
                dst,
                io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "a directory exists where the link should go",
                ),
            ));
        }
    }
    // Build the link under an exclusive temporary name, then rename it over `dst` (replacing the
    // entry, never what an existing link at `dst` points to).
    let mut attempts = 0;
    let temp = loop {
        let temp = sibling_temp_name(dst, "link")?;
        match create_link(&target, &temp, target_is_dir) {
            Ok(()) => break temp,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempts < 16 => attempts += 1,
            Err(e) => return Err(FsError::io(&temp, e)),
        }
    };
    if let Err(e) = fs::rename(&temp, dst) {
        let _ = fs::remove_file(&temp);
        return Err(FsError::io(dst, e));
    }
    Ok(())
}

#[cfg(unix)]
fn create_link(target: &Path, dst: &Path, _target_is_dir: bool) -> io::Result<()> {
    std::os::unix::fs::symlink(target, dst)
}

#[cfg(windows)]
fn create_link(target: &Path, dst: &Path, target_is_dir: bool) -> io::Result<()> {
    if target_is_dir {
        std::os::windows::fs::symlink_dir(target, dst)
    } else {
        std::os::windows::fs::symlink_file(target, dst)
    }
}

#[cfg(not(any(unix, windows)))]
fn create_link(_target: &Path, dst: &Path, _target_is_dir: bool) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!("symlinks are not supported for {}", dst.display()),
    ))
}

/// An `AlreadyExists` from a create at `dst` becomes [`FsError::AlreadyExists`] when the caller
/// asked for no overwrite; every other error keeps its path and kind.
fn map_exists(dst: &Path, error: io::Error, no_overwrite: bool) -> FsError {
    if no_overwrite && error.kind() == io::ErrorKind::AlreadyExists {
        FsError::AlreadyExists(dst.to_path_buf())
    } else {
        FsError::io(dst, error)
    }
}

/// How [`remove_tree`] behaves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RemoveOptions {
    /// Retain the whole tree unless `path`'s own modification time is at least this old. Only
    /// `path` itself is looked at, not its descendants. A modification time that cannot be read,
    /// or that is in the future, counts as recent, so the tree is retained.
    pub min_age: Option<Duration>,
    /// Remove everything inside `path` and keep `path` itself (an empty directory is left). With
    /// this set `path` must be a directory.
    pub contents_only: bool,
    /// Windows: also remove entries that carry the read-only attribute (Git object files, or a
    /// copy of a read-only source). No attribute is changed and no link is followed, so other hard
    /// links of a removed file keep theirs. Every other entry is deleted the ordinary way, so a
    /// filesystem that cannot do this retains only the read-only ones.
    /// No effect on other platforms.
    pub remove_read_only: bool,
}

impl RemoveOptions {
    /// No age guard, `path` itself removed too, read-only entries retained on Windows.
    pub const fn new() -> Self {
        Self {
            min_age: None,
            contents_only: false,
            remove_read_only: false,
        }
    }

    /// Retain the tree unless `path` was last modified at least `age` ago.
    pub const fn min_age(mut self, age: Duration) -> Self {
        self.min_age = Some(age);
        self
    }

    /// Keep `path` itself and remove only what is inside it.
    pub const fn contents_only(mut self, contents_only: bool) -> Self {
        self.contents_only = contents_only;
        self
    }

    /// Also remove entries with the Windows read-only attribute.
    pub const fn remove_read_only(mut self, remove_read_only: bool) -> Self {
        self.remove_read_only = remove_read_only;
        self
    }
}

/// What [`remove_tree`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct RemoveReport {
    /// Entries removed: files, links (as themselves) and directories.
    pub removed: usize,
    /// The summed length of the regular files removed. A file that has other hard links frees its
    /// space only when the last name goes, but its length is counted here.
    pub bytes_freed: u64,
    /// Entries that could not be removed (an error on one of them), plus one when the whole tree
    /// was kept because it was too recent. A directory is not attempted, and not counted again,
    /// when something inside it was retained.
    pub retained: usize,
}

impl RemoveReport {
    /// The report itself when nothing was retained, else an I/O error on `path` (the path given to
    /// [`remove_tree`]) with the retained count. A tree kept by [`RemoveOptions::min_age`] counts
    /// as retained.
    pub fn require_complete(self, path: &Path) -> Result<Self> {
        if self.retained == 0 {
            return Ok(self);
        }
        Err(FsError::io(
            path,
            io::Error::other(format!("{} entries were not removed", self.retained)),
        ))
    }
}

/// Remove the file or directory tree at `path`, never following a symlink, junction or reparse
/// point.
///
/// * `path` itself may be reached through links in its parent chain (the caller named it); the
///   tree below it is walked with directory handles pinned without following links
///   ([`crate::StateDir`] machinery: `O_NOFOLLOW` and fd-relative `unlinkat` on Unix, handle-relative
///   deletes on Windows), so a link swapped in during the walk is removed as itself or refused,
///   and its target is never entered. A link as `path` is refused with [`FsError::Symlink`]; a
///   link inside the tree is removed as the link.
/// * A missing `path` is an empty report, not an error.
/// * [`RemoveOptions::min_age`] guards a tree something may still be producing.
/// * A child that cannot be removed is counted in [`RemoveReport::retained`] and does not stop its
///   siblings. A directory that is not owned by the current user cannot be pinned and is retained.
/// * Windows: each delete is retried on a sharing or lock violation (error 5, 32 or 33) with the
///   crate's bounded schedule ([`crate::transient`]). A read-only file is refused by the delete and
///   retained unless [`RemoveOptions::remove_read_only`] is set.
/// * No per-entry directory flush is made; removal is not made durable.
pub fn remove_tree(path: &Path, options: &RemoveOptions) -> Result<RemoveReport> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| FsError::BadName(path.display().to_string()))?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let real_parent = match crate::plain::canonicalize_plain(&parent) {
        Ok(p) => p,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(RemoveReport::default()),
        Err(e) => return Err(FsError::io(&parent, e)),
    };
    let pinned = crate::state::StateDir::open_shared(&real_parent)?;
    let stat = match pinned.raw_stat(name)? {
        Some(stat) => stat,
        None => return Ok(RemoveReport::default()),
    };
    if stat.kind == crate::state::EntryKind::Symlink {
        return Err(FsError::Symlink(path.to_path_buf()));
    }
    let is_dir = stat.kind == crate::state::EntryKind::Dir;
    if options.contents_only && !is_dir {
        return Err(FsError::NotADirectory(path.to_path_buf()));
    }
    let mut report = RemoveReport::default();
    if let Some(min_age) = options.min_age {
        if !is_old_enough(path, min_age) {
            report.retained = 1;
            return Ok(report);
        }
    }
    if is_dir {
        let dir = pinned.raw_open_child(name)?;
        remove_children(&dir, options.remove_read_only, &mut report)?;
        dir.raw_sync();
        // Windows refuses to delete a directory that is held open without delete sharing.
        drop(dir);
        if !options.contents_only && report.retained == 0 {
            let kind = crate::state::EntryKind::Dir;
            match crate::transient::retry_transient_fs(|| {
                delete_entry(&pinned, name, kind, options.remove_read_only)
            }) {
                Ok(()) => report.removed += 1,
                Err(_) => report.retained += 1,
            }
        }
    } else {
        match crate::transient::retry_transient_fs(|| {
            delete_entry(&pinned, name, stat.kind, options.remove_read_only)
        }) {
            Ok(()) => {
                report.removed += 1;
                report.bytes_freed += stat.size;
            }
            Err(e) => return Err(e),
        }
    }
    pinned.raw_sync();
    Ok(report)
}

/// `path`'s own modification time is at least `min_age` in the past.
fn is_old_enough(path: &Path, min_age: Duration) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    match SystemTime::now().duration_since(modified) {
        Ok(age) => age >= min_age,
        Err(_) => false,
    }
}

/// Delete the one entry `name` of `dir` as `kind`; a directory must already be empty.
fn delete_entry(
    dir: &crate::state::StateDir,
    name: &str,
    kind: crate::state::EntryKind,
    remove_read_only: bool,
) -> Result<()> {
    let deleted = match kind {
        crate::state::EntryKind::Dir => dir.raw_remove_dir(name),
        crate::state::EntryKind::Symlink => dir.raw_remove_link(name),
        crate::state::EntryKind::File | crate::state::EntryKind::Other => dir.raw_unlink(name),
    };
    #[cfg(windows)]
    if remove_read_only {
        // The ordinary error is kept when the second way fails too: it is the one the retry reads.
        return deleted.or_else(|refused| {
            dir.raw_delete_read_only(name, kind)
                .map_err(|_unsupported| refused)
        });
    }
    #[cfg(not(windows))]
    let _ = remove_read_only;
    deleted
}

/// Remove every child of `dir`. Only a failure to list `dir` itself is an error; a child that
/// cannot be removed is counted.
fn remove_children(
    dir: &crate::state::StateDir,
    remove_read_only: bool,
    report: &mut RemoveReport,
) -> Result<()> {
    for entry in dir.raw_entries()? {
        remove_entry(dir, &entry, remove_read_only, report);
    }
    Ok(())
}

fn remove_entry(
    dir: &crate::state::StateDir,
    entry: &crate::state::DirEntry,
    remove_read_only: bool,
    report: &mut RemoveReport,
) {
    use crate::state::EntryKind;
    let name = entry.name.as_str();
    match entry.kind {
        EntryKind::Dir => {
            let before = report.retained;
            let Ok(child) = dir.raw_open_child(name) else {
                report.retained += 1;
                return;
            };
            if remove_children(&child, remove_read_only, report).is_err() {
                report.retained += 1;
                return;
            }
            drop(child);
            if report.retained != before {
                return;
            }
            match crate::transient::retry_transient_fs(|| {
                delete_entry(dir, name, entry.kind, remove_read_only)
            }) {
                Ok(()) => report.removed += 1,
                Err(_) => report.retained += 1,
            }
        }
        EntryKind::Symlink => {
            match crate::transient::retry_transient_fs(|| {
                delete_entry(dir, name, entry.kind, remove_read_only)
            }) {
                Ok(()) => report.removed += 1,
                Err(_) => report.retained += 1,
            }
        }
        EntryKind::File | EntryKind::Other => {
            let size = match dir.raw_stat(name) {
                Ok(Some(stat)) if stat.kind == EntryKind::File => stat.size,
                _ => 0,
            };
            match crate::transient::retry_transient_fs(|| {
                delete_entry(dir, name, entry.kind, remove_read_only)
            }) {
                Ok(()) => {
                    report.removed += 1;
                    report.bytes_freed += size;
                }
                Err(_) => report.retained += 1,
            }
        }
    }
}

/// [`remove_tree`] with default options, where an entry left behind is an error.
pub fn remove_tree_fully(path: &Path) -> std::io::Result<()> {
    let report = remove_tree(path, &RemoveOptions::new()).map_err(std::io::Error::from)?;
    if report.retained > 0 {
        return Err(std::io::Error::other(format!(
            "{} entries could not be removed",
            report.retained
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn copies_a_nested_tree_with_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("a/b")).unwrap();
        write(&src.join("a/b/leaf.txt"), "leaf");
        write(&src.join("top.txt"), "top");
        let dst = dir.path().join("dst");
        copy_tree(&src, &dst, CopyOptions::new(true, true)).unwrap();
        assert_eq!(
            std::fs::read_to_string(dst.join("a/b/leaf.txt")).unwrap(),
            "leaf"
        );
        assert_eq!(std::fs::read_to_string(dst.join("top.txt")).unwrap(), "top");
    }

    #[test]
    fn refuses_to_overwrite_an_existing_file_and_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        write(&src.join("f"), "new");
        let dst = dir.path().join("dst");
        std::fs::create_dir(&dst).unwrap();
        write(&dst.join("f"), "old");
        let err = copy_tree(&src, &dst, CopyOptions::new(true, true)).unwrap_err();
        assert!(matches!(err, FsError::AlreadyExists(_)), "{err:?}");
        assert_eq!(std::fs::read_to_string(dst.join("f")).unwrap(), "old");
    }

    #[test]
    fn overwrite_mode_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        write(&src.join("f"), "new");
        let dst = dir.path().join("dst");
        std::fs::create_dir(&dst).unwrap();
        write(&dst.join("f"), "old");
        copy_tree(&src, &dst, CopyOptions::new(false, true)).unwrap();
        assert_eq!(std::fs::read_to_string(dst.join("f")).unwrap(), "new");
    }

    #[test]
    fn refuses_a_destination_inside_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        let err = copy_tree(&src, &src.join("inner"), CopyOptions::new(true, true)).unwrap_err();
        assert_eq!(err.kind(), Some(io::ErrorKind::InvalidInput));
    }

    #[cfg(unix)]
    #[test]
    fn keeps_a_symlink_as_a_symlink_and_refuses_a_directory_link_when_not_keeping() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        write(&src.join("real"), "bytes");
        std::os::unix::fs::symlink("real", src.join("link")).unwrap();
        let kept = dir.path().join("kept");
        copy_tree(&src, &kept, CopyOptions::new(true, true)).unwrap();
        assert!(std::fs::symlink_metadata(kept.join("link"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::read_link(kept.join("link")).unwrap(),
            Path::new("real")
        );

        std::fs::create_dir(src.join("sub")).unwrap();
        std::os::unix::fs::symlink("sub", src.join("dirlink")).unwrap();
        let followed = dir.path().join("followed");
        let err = copy_tree(&src, &followed, CopyOptions::new(true, false)).unwrap_err();
        assert_eq!(err.kind(), Some(io::ErrorKind::Unsupported));
    }

    #[test]
    fn a_failed_no_overwrite_copy_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        write(&src.join("f"), "new");
        let dst = dir.path().join("dst");
        std::fs::create_dir(&dst).unwrap();
        write(&dst.join("f"), "old");
        copy_tree(&src, &dst, CopyOptions::new(true, true)).unwrap_err();
        let names: Vec<_> = std::fs::read_dir(&dst)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("f")]);
    }

    #[test]
    fn a_destination_hard_linked_to_the_source_is_refused_and_the_source_survives() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.txt");
        write(&src, "precious");
        let dst = dir.path().join("alias.txt");
        std::fs::hard_link(&src, &dst).unwrap();
        let err = copy_tree(&src, &dst, CopyOptions::new(false, true)).unwrap_err();
        assert_eq!(err.kind(), Some(io::ErrorKind::InvalidInput), "{err:?}");
        assert_eq!(std::fs::read_to_string(&src).unwrap(), "precious");
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "precious");
    }

    #[test]
    fn a_dot_dot_spelling_of_a_destination_inside_the_source_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        write(&src.join("f"), "x");
        std::fs::create_dir(dir.path().join("other")).unwrap();
        // Not lexically below `src`, but resolves to `src/inner`.
        let sneaky = dir.path().join("other/../src/inner");
        assert!(!sneaky.starts_with(&src));
        let err = copy_tree(&src, &sneaky, CopyOptions::new(true, true)).unwrap_err();
        assert_eq!(err.kind(), Some(io::ErrorKind::InvalidInput), "{err:?}");
        assert!(!src.join("inner").exists(), "nothing was created");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_parent_leading_into_the_source_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        write(&src.join("f"), "x");
        std::os::unix::fs::symlink(&src, dir.path().join("door")).unwrap();
        let through = dir.path().join("door").join("inner");
        let err = copy_tree(&src, &through, CopyOptions::new(true, true)).unwrap_err();
        assert_eq!(err.kind(), Some(io::ErrorKind::InvalidInput), "{err:?}");
        assert!(!src.join("inner").exists(), "nothing was created");
    }

    #[cfg(unix)]
    #[test]
    fn a_destination_whose_parent_cannot_be_resolved_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        std::os::unix::fs::symlink(dir.path().join("missing"), dir.path().join("dangling"))
            .unwrap();
        let err = copy_tree(
            &src,
            &dir.path().join("dangling").join("x"),
            CopyOptions::new(true, true),
        )
        .unwrap_err();
        assert!(err.kind().is_some(), "{err:?}");
        assert!(!dir.path().join("missing").exists());
    }

    #[cfg(unix)]
    #[test]
    fn overwrite_replaces_a_destination_symlink_and_never_writes_through_it() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.txt");
        write(&outside, "outside must stay");
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        write(&src.join("f"), "fresh");
        let dst = dir.path().join("dst");
        std::fs::create_dir(&dst).unwrap();
        std::os::unix::fs::symlink(&outside, dst.join("f")).unwrap();
        copy_tree(&src, &dst, CopyOptions::new(false, true)).unwrap();
        assert_eq!(
            std::fs::read_to_string(&outside).unwrap(),
            "outside must stay"
        );
        let meta = std::fs::symlink_metadata(dst.join("f")).unwrap();
        assert!(meta.is_file(), "the link entry was replaced by a file");
        assert_eq!(std::fs::read_to_string(dst.join("f")).unwrap(), "fresh");
    }

    #[cfg(unix)]
    #[test]
    fn overwrite_with_a_kept_symlink_replaces_the_destination_link_not_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.txt");
        write(&outside, "outside must stay");
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        std::os::unix::fs::symlink("elsewhere", src.join("l")).unwrap();
        let dst = dir.path().join("dst");
        std::fs::create_dir(&dst).unwrap();
        std::os::unix::fs::symlink(&outside, dst.join("l")).unwrap();
        copy_tree(&src, &dst, CopyOptions::new(false, true)).unwrap();
        assert_eq!(
            std::fs::read_link(dst.join("l")).unwrap(),
            Path::new("elsewhere")
        );
        assert_eq!(
            std::fs::read_to_string(&outside).unwrap(),
            "outside must stay"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_copied_file_is_never_wider_than_its_source_while_it_is_written() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("secret");
        write(&src, "s");
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o600)).unwrap();
        let dst = dir.path().join("copy");
        copy_tree(&src, &dst, CopyOptions::new(true, true)).unwrap();
        let mode = std::fs::metadata(&dst).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[cfg(windows)]
    #[test]
    fn a_tree_whose_paths_pass_260_characters_is_copied() {
        let root = tempfile::tempdir().unwrap();
        let deep: std::path::PathBuf =
            std::iter::repeat_n("a-folder-of-thirty-two-character", 8).collect();
        let source = root.path().join("source");
        fs::create_dir_all(source.join(&deep)).unwrap();
        fs::write(source.join(&deep).join("the-real-index"), b"index").unwrap();
        for (name, no_overwrite) in [("fresh", true), ("replacing", false)] {
            let copy = root.path().join(name);
            copy_tree(&source, &copy, CopyOptions::new(no_overwrite, true)).unwrap();
            let copied = fs::read(copy.join(&deep).join("the-real-index")).unwrap();
            assert_eq!(copied, b"index");
        }
    }
}
