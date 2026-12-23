#![cfg(unix)]

use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn a_private_file_verifies_and_a_broad_one_is_too_permissive() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f");
    std::fs::write(&path, b"x").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    verify_owner_only(&path).unwrap();
    assert!(is_owner_only_strict(&path).unwrap());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    assert!(matches!(
        verify_owner_only(&path),
        Err(FsError::TooPermissive(_))
    ));
    assert!(!is_owner_only_strict(&path).unwrap());
}

#[test]
fn a_symlink_is_never_followed_by_the_verify() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("t");
    std::fs::write(&target, b"x").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join("l");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(matches!(verify_owner_only(&link), Err(FsError::Symlink(_))));
}

#[test]
fn a_missing_path_is_an_io_error() {
    let dir = tempfile::tempdir().unwrap();
    assert!(verify_owner_only(&dir.path().join("absent"))
        .unwrap_err()
        .is_not_found());
}
