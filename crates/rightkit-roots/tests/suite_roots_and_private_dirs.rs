//! The suite root and the private directories under it: an explicit root must be absolute and
//! without parent steps, a scratch suite is removed with its last copy, and every directory the
//! suite says is private is owner-only.

#[cfg(unix)]
use std::fs;
use std::path::PathBuf;

use rightkit_roots::{make_private_dir, Suite, SuiteError};

#[test]
fn an_explicit_suite_root_must_be_absolute_and_without_parent_steps() {
    assert!(matches!(
        Suite::at("relative/root"),
        Err(SuiteError::NotAbsolute(_))
    ));

    let climbing: PathBuf = std::env::temp_dir().join("x").join("..").join("y");
    assert!(matches!(
        Suite::at(climbing),
        Err(SuiteError::NotAbsolute(_))
    ));

    let plain = std::env::temp_dir().join("rk-roots-suite-plain");
    let suite = Suite::at(plain.clone()).expect("an absolute root without parent steps");
    assert_eq!(suite.root(), plain.as_path());
}

#[test]
fn a_scratch_suite_is_removed_only_when_its_last_copy_is_dropped() {
    let first = Suite::per_run_temp("scratch-life").expect("scratch suite");
    let root = first.root().to_path_buf();
    assert!(root.is_dir());
    assert!(root.starts_with(std::env::temp_dir()));

    let second = first.clone();
    drop(first);
    assert!(root.is_dir(), "a copy still holds the scratch folder");

    drop(second);
    assert!(!root.exists(), "the scratch folder goes with its last copy");
}

#[test]
fn a_directory_made_private_creates_its_parents_and_is_made_for_its_owner_only() {
    let suite = Suite::per_run_temp("private-create").expect("scratch suite");
    let deep = suite.root().join("a").join("b").join("c");
    make_private_dir(&deep).expect("a private directory with its parents");
    assert!(deep.is_dir());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&deep).expect("metadata").permissions().mode();
        assert_eq!(mode & 0o077, 0, "no group or other access, got {mode:o}");
    }
}

#[cfg(unix)]
#[test]
fn an_existing_open_directory_is_narrowed_to_its_owner_when_made_private() {
    use std::os::unix::fs::PermissionsExt;

    let suite = Suite::per_run_temp("private-narrow").expect("scratch suite");
    let open = suite.root().join("open");
    fs::create_dir_all(&open).expect("an open folder");
    fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).expect("make it open");

    make_private_dir(&open).expect("narrowed to the owner");
    let mode = fs::metadata(&open).expect("metadata").permissions().mode();
    assert_eq!(
        mode & 0o077,
        0,
        "group and other access removed, got {mode:o}"
    );
}

#[cfg(unix)]
#[test]
fn the_suite_data_and_service_folders_are_private_and_sit_under_the_suite_root() {
    use std::os::unix::fs::PermissionsExt;

    let suite = Suite::per_run_temp("suite-folders").expect("scratch suite");

    let data = suite.data_dir("shots").expect("a private data folder");
    assert_eq!(data, suite.root().join("shots"));
    let mode = fs::metadata(&data).expect("metadata").permissions().mode();
    assert_eq!(mode & 0o077, 0, "data folder is owner-only, got {mode:o}");

    let service = suite
        .private_service_subdir("screen", "captures")
        .expect("a private service folder");
    assert_eq!(
        service,
        suite.root().join("runtime").join("screen").join("captures")
    );
    assert!(service.is_dir());
    assert!(service.starts_with(suite.root()));
}
