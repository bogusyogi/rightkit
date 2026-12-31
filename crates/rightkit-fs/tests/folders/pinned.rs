//! A held folder and an exact open are not moved by a folder replaced with a link.

use rightkit_fs::{open_exact, PinnedFolder};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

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
    let real = rightkit_fs::canonicalize_plain(base.path()).unwrap();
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
    let moved = std::fs::rename(&inside, &aside).is_ok();
    // Windows refuses the rename itself.
    assert_eq!(moved, cfg!(unix));
    if moved {
        link(&outside, &inside);
    }
    rightkit_fs::atomic_write(&entry, b"mine").unwrap();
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
    io::Read::read_to_string(&mut open_exact(&inside.join("x/y/f")).unwrap(), &mut text).unwrap();
    assert_eq!(text, "1");
}
