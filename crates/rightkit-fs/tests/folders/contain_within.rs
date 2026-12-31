//! `is_within`: path containment by whole components.

use rightkit_fs::contain::*;
use std::fs;
use std::path::{Path, PathBuf};

fn root() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("store");
    fs::create_dir_all(root.join("sub")).unwrap();
    (tmp, root)
}

#[test]
fn same_path_and_children_are_within() {
    let (_t, root) = root();
    assert!(is_within(&root, &root));
    assert!(is_within(&root, &root.join("sub")));
    assert!(is_within(&root, &root.join("sub").join("file.db")));
}

#[test]
fn a_missing_tail_is_resolved_through_the_existing_ancestor() {
    let (_t, root) = root();
    assert!(is_within(
        &root,
        &root.join("not").join("yet").join("made.db")
    ));
    assert!(!is_within(&root.join("sub"), &root.join("not").join("yet")));
}

#[test]
fn a_sibling_sharing_a_name_prefix_is_not_within() {
    let (t, root) = root();
    let sibling = t.path().join("store2");
    fs::create_dir_all(&sibling).unwrap();
    assert!(!is_within(&root, &sibling));
    assert!(!is_within(&root, &sibling.join("x")));
    assert!(!is_within(&root, t.path()));
}

#[test]
fn a_dot_dot_in_the_missing_part_is_refused() {
    let (t, root) = root();
    let escape = root.join("missing").join("..").join("..").join("elsewhere");
    assert!(!is_within(&root, &escape));
    assert!(!is_within(&root, &root.join("missing").join("..")));
    let _ = t;
}

#[test]
fn a_dot_dot_through_existing_directories_is_resolved() {
    let (t, root) = root();
    assert!(is_within(&root, &root.join("sub").join("..").join("sub")));
    assert!(!is_within(&root, &root.join("sub").join("..").join("..")));
    let _ = t;
}

#[test]
fn relative_paths_and_nul_bytes_are_refused() {
    let (_t, root) = root();
    assert!(!is_within(Path::new("store"), &root));
    assert!(!is_within(&root, Path::new("store/sub")));
    assert!(!is_within(Path::new(""), Path::new("")));
    assert!(!is_within(&root, &root.join("a\0b")));
}

#[cfg(any(windows, target_vendor = "apple"))]
#[test]
fn case_differences_are_ignored_on_windows_and_macos() {
    let (_t, root) = root();
    let upper = PathBuf::from(root.to_string_lossy().to_uppercase());
    assert!(is_within(&upper, &root.join("sub")));
    assert!(is_within(&root, &upper.join("Sub").join("New.db")));
}

#[cfg(not(any(windows, target_vendor = "apple")))]
#[test]
fn case_matters_elsewhere() {
    let (t, root) = root();
    let other = t.path().join("STORE");
    assert!(!is_within(&root, &other.join("x")));
    assert!(!is_within(&other, &root));
}

#[cfg(unix)]
#[test]
fn a_symlink_out_of_the_root_is_not_within_and_into_it_is() {
    let (t, root) = root();
    let outside = t.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("out")).unwrap();
    assert!(!is_within(&root, &root.join("out").join("f.db")));
    let link_in = t.path().join("alias");
    std::os::unix::fs::symlink(&root, &link_in).unwrap();
    assert!(is_within(&root, &link_in.join("sub").join("f.db")));
    assert!(is_within(&link_in, &root.join("sub")));
}

#[cfg(unix)]
#[test]
fn a_dangling_symlink_is_refused_not_treated_as_missing() {
    let (t, root) = root();
    let outside = t.path().join("nowhere");
    std::os::unix::fs::symlink(&outside, root.join("dangling")).unwrap();
    assert!(!is_within(&root, &root.join("dangling").join("f.db")));
    assert!(!is_within(&root, &root.join("dangling")));
}

#[cfg(windows)]
#[test]
fn verbatim_and_plain_drive_paths_compare_equal() {
    let (_t, root) = root();
    let verbatim = fs::canonicalize(&root).unwrap();
    assert!(verbatim.to_string_lossy().starts_with(r"\\?\"));
    let plain = rightkit_fs::plain_path(verbatim.clone());
    assert!(is_within(&verbatim, &plain.join("sub")));
    assert!(is_within(&plain, &verbatim.join("sub").join("new.db")));
}
