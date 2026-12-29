//! `atomic_write_creating_parents`. The Windows case is the one a plain rename gets wrong: a
//! reader opened through `std` still holds the destination.
#![cfg(feature = "fs")]

use std::fs;
#[cfg(windows)]
use std::path::Path;

use rightkit_fs::atomic::atomic_write_creating_parents;

#[cfg(windows)]
fn leftovers(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".rktmp-") || name.ends_with(".tmp"))
        .collect()
}

#[test]
fn creates_the_missing_parent_folders() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("a/b/settings.json");

    atomic_write_creating_parents(&path, b"new").unwrap();

    assert_eq!(fs::read(&path).unwrap(), b"new");
}

#[cfg(windows)]
#[test]
fn replaces_while_a_std_reader_holds_the_file_open() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings.json");
    fs::write(&path, b"old").unwrap();
    let reader = fs::File::open(&path).unwrap();

    atomic_write_creating_parents(&path, b"new").unwrap();

    drop(reader);
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert!(
        leftovers(root.path()).is_empty(),
        "{:?}",
        leftovers(root.path())
    );
}
