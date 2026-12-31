//! A folder held by handle, so that what is done in it later is done in *that* folder.
//!
//! A program that checks a path and then writes, renames or deletes by the same path leaves a gap: in
//! between, another process can replace a folder on the way with a link, and the operation lands
//! somewhere else. [`PinnedFolder`] closes it: it opens the folder that was checked, asks the
//! operating system where the open handle really is, and refuses if that is not the checked place.
//! [`PinnedFolder::entry`] then names a file *through the handle*, for any path-based call
//! ([`crate::atomic_write`], a rename, a removal):
//!
//! - Linux and Android: `/proc/self/fd/N/name`.
//! - macOS: `/.vol/<device>/<inode>/name`, which addresses the folder by its identity.
//! - Windows: the ordinary path. The handle is open without delete sharing, so neither the folder nor
//!   any folder above it can be renamed or removed while it is held.
//!
//! Where the system offers no such name (no `/proc`, a volume without `/.vol`), the entry is the
//! ordinary path and only the check at the time of the open remains.
//!
//! [`open_exact`] is the same for reading one file.

use crate::handle::{final_path, open_read_nofollow, ReadOptions};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

/// How often [`open_exact`] opens again when the file was replaced between the open and the check.
const OPEN_ATTEMPTS: usize = 4;

/// An open folder whose real place was checked; see the module docs.
#[derive(Debug)]
pub struct PinnedFolder {
    file: File,
    real: PathBuf,
}

impl PinnedFolder {
    /// Hold the existing folder at `real`, a path already resolved (canonical). Refused with
    /// [`io::ErrorKind::PermissionDenied`] when the folder found there is really somewhere else.
    pub fn open(real: &Path) -> io::Result<Self> {
        let file = open_folder(real)?;
        if !same_place(&final_path(&file)?, real) {
            return Err(moved(real));
        }
        Ok(Self {
            file,
            real: crate::plain::plain_path(real.to_path_buf()),
        })
    }

    /// [`open`](Self::open), creating the missing folders at the end of `real` first. Each is made in
    /// the held folder above it, so none is made anywhere else.
    pub fn open_or_create(real: &Path) -> io::Result<Self> {
        let mut existing = real;
        let mut missing: Vec<OsString> = Vec::new();
        let mut folder = loop {
            match Self::open(existing) {
                Ok(folder) => break folder,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let (Some(name), Some(parent)) = (existing.file_name(), existing.parent())
                    else {
                        return Err(error);
                    };
                    missing.push(name.to_os_string());
                    existing = parent;
                }
                Err(error) => return Err(error),
            }
        };
        while let Some(name) = missing.pop() {
            match std::fs::create_dir(folder.entry(&name)?) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            let below = folder.real.join(&name);
            // The folder above stays held until the one below is checked and held.
            let next = Self::open(&below)?;
            folder = next;
        }
        Ok(folder)
    }

    /// The real path of the folder when it was opened.
    pub fn path(&self) -> &Path {
        &self.real
    }

    /// The path to use for `name` in this folder, good while `self` is held. `name` is one plain name.
    pub fn entry(&self, name: &OsStr) -> io::Result<PathBuf> {
        let mut parts = Path::new(name).components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(only)), None) if only == name
        ) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an entry of a held folder must be one plain name",
            ));
        }
        Ok(self.address().join(name))
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn address(&self) -> PathBuf {
        use std::os::fd::AsRawFd;
        self.checked(PathBuf::from(format!(
            "/proc/self/fd/{}",
            self.file.as_raw_fd()
        )))
    }

    #[cfg(target_vendor = "apple")]
    fn address(&self) -> PathBuf {
        use std::os::unix::fs::MetadataExt;
        match self.file.metadata() {
            Ok(meta) => self.checked(PathBuf::from(format!(
                "/.vol/{}/{}",
                meta.dev(),
                meta.ino()
            ))),
            Err(_) => self.real.clone(),
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    fn address(&self) -> PathBuf {
        // Reading the handle keeps the field's purpose visible: holding it is what pins the path.
        let _ = &self.file;
        self.real.clone()
    }

    /// `address` when it leads to the held folder, else the ordinary path.
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    fn checked(&self, address: PathBuf) -> PathBuf {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(&address), self.file.metadata()) {
            (Ok(there), Ok(held)) if there.dev() == held.dev() && there.ino() == held.ino() => {
                address
            }
            _ => self.real.clone(),
        }
    }
}

/// Open the regular file at `real`, a path already resolved (canonical), for reading, and check that
/// the opened file really is there. A link at the last name is refused, and so is a file reached
/// through a folder that was replaced with a link since `real` was resolved
/// ([`io::ErrorKind::PermissionDenied`]).
pub fn open_exact(real: &Path) -> io::Result<File> {
    for _ in 0..OPEN_ATTEMPTS {
        let file = open_read_nofollow(real, &ReadOptions::new()).map_err(io::Error::from)?;
        if same_place(&final_path(&file)?, real) {
            return Ok(file);
        }
        // An atomic replace between the open and the check leaves a handle on the old, now nameless
        // file: open the new one.
    }
    Err(moved(real))
}

fn moved(real: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "'{}' now leads somewhere else than when it was checked",
            real.display()
        ),
    )
}

/// Whether the path a handle reports is the resolved path `real`.
fn same_place(reported: &Path, real: &Path) -> bool {
    comparable(reported) == comparable(real)
}

#[cfg(windows)]
fn comparable(path: &Path) -> PathBuf {
    PathBuf::from(
        crate::plain::plain_path(path.to_path_buf())
            .to_string_lossy()
            .to_lowercase(),
    )
}

/// The data volume's own mount point and the merged tree name the same files.
#[cfg(target_vendor = "apple")]
fn comparable(path: &Path) -> PathBuf {
    match path.strip_prefix("/System/Volumes/Data") {
        Ok(rest) => Path::new("/").join(rest),
        Err(_) => path.to_path_buf(),
    }
}

#[cfg(not(any(windows, target_vendor = "apple")))]
fn comparable(path: &Path) -> PathBuf {
    path.to_path_buf()
}

#[cfg(unix)]
fn open_folder(real: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(real)
}

#[cfg(windows)]
fn open_folder(real: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_SHARE_READ_WRITE: u32 = 0x3;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(real)?;
    if !file.metadata()?.is_dir() {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn open_folder(real: &Path) -> io::Result<File> {
    File::open(real)
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn link(target: &Path, at: &Path) {
        std::os::unix::fs::symlink(target, at).unwrap();
    }

    /// A junction needs no privilege, unlike a symlink.
    #[cfg(windows)]
    fn link(target: &Path, at: &Path) {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(at)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let base = tempfile::tempdir().unwrap();
        let real = crate::canonicalize_plain(base.path()).unwrap();
        let (inside, outside) = (real.join("inside"), real.join("outside"));
        std::fs::create_dir(&inside).unwrap();
        std::fs::create_dir(&outside).unwrap();
        (base, inside, outside)
    }

    #[test]
    fn a_folder_replaced_by_a_link_after_the_check_is_refused() {
        let (_base, inside, outside) = folders();
        std::fs::write(inside.join("a"), b"mine").unwrap();
        std::fs::write(outside.join("a"), b"theirs").unwrap();
        let checked = inside.join("a");
        std::fs::remove_dir_all(&inside).unwrap();
        link(&outside, &inside);
        assert!(PinnedFolder::open(&inside).is_err());
        assert!(PinnedFolder::open_or_create(&inside.join("new/deep")).is_err());
        assert!(!outside.join("new").exists());
        assert_eq!(
            open_exact(&checked).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn a_folder_swapped_while_held_does_not_redirect_a_write() {
        let (base, inside, outside) = folders();
        let held = PinnedFolder::open(&inside).unwrap();
        let entry = held.entry(OsStr::new("a")).unwrap();
        let aside = base.path().join("aside");
        if std::fs::rename(&inside, &aside).is_ok() {
            link(&outside, &inside);
        } else {
            // Windows refuses the rename itself.
            assert!(cfg!(windows));
        }
        crate::atomic_write(&entry, b"mine").unwrap();
        assert!(!outside.join("a").exists());
        let landed = if aside.exists() { &aside } else { &inside };
        assert_eq!(std::fs::read(landed.join("a")).unwrap(), b"mine");
    }

    #[test]
    fn missing_folders_are_created_and_entries_are_plain_names() {
        let (_base, inside, _outside) = folders();
        let held = PinnedFolder::open_or_create(&inside.join("x/y")).unwrap();
        assert_eq!(held.path(), inside.join("x/y"));
        assert!(inside.join("x/y").is_dir());
        for bad in ["", ".", "..", "a/b", "/a"] {
            assert!(held.entry(OsStr::new(bad)).is_err(), "{bad:?}");
        }
        std::fs::write(held.entry(OsStr::new("f")).unwrap(), b"1").unwrap();
        let mut text = String::new();
        io::Read::read_to_string(&mut open_exact(&inside.join("x/y/f")).unwrap(), &mut text)
            .unwrap();
        assert_eq!(text, "1");
    }
}
