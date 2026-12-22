//! The host home lookup and tree removal of rightkit#1849, driven through the public API. Every file
//! removed here is inside a temporary folder the test created.
#![cfg(feature = "app-dirs")]

use rightkit_fs::app_dirs::user_dirs::host_home;
use rightkit_fs::{remove_tree, RemoveOptions};
use std::fs;
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-fs-{tag}-{}", std::process::id()));
    fs::create_dir(&dir).expect("create the scratch folder");
    dir
}

#[test]
fn host_home_follows_home() {
    let home = scratch("home");
    std::env::set_var("HOME", &home);
    assert_eq!(host_home(), Some(home.clone()));
    fs::remove_dir(&home).expect("remove the scratch folder");
}

#[test]
fn a_read_only_file_is_removed_only_when_asked_and_a_leftover_is_an_error() {
    let dir = scratch("tree");
    let tree = dir.join("tree");
    fs::create_dir(&tree).unwrap();
    let file = tree.join("object");
    fs::write(&file, b"data").unwrap();
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions).unwrap();

    // Only Windows refuses to delete a read-only file.
    if cfg!(windows) {
        let report = remove_tree(&tree, &RemoveOptions::new()).expect("walk the tree");
        assert!(report.retained > 0);
        assert!(report.require_complete(&tree).is_err());
        assert!(file.exists());
    }

    let options = RemoveOptions::new().remove_read_only(true);
    remove_tree(&tree, &options)
        .and_then(|report| report.require_complete(&tree))
        .expect("remove the whole tree");
    assert!(!tree.exists());
    fs::remove_dir(&dir).expect("remove the scratch folder");
}
