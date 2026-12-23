//! App-root rules a user's data depends on: which app names are accepted, a path cannot leave its
//! root, and a migration copies an old root without overwriting, following links, or leaving a
//! finished marker behind after a refusal.

use std::fs;
use std::path::{Path, PathBuf};

use rightkit_roots::{
    valid_app_name, AppRoot, AppRootError, Suite, MAX_APP_NAME_LEN, MIGRATION_MARKER,
};

fn scratch(label: &str) -> Suite {
    Suite::per_run_temp(label).expect("a private scratch suite")
}

fn write(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().expect("a file has a parent")).expect("make parent");
    fs::write(path, body).expect("write file");
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("read file")
}

/// An old root with a file at the top, a file in a subfolder and an empty folder.
fn old_root(suite: &Suite) -> PathBuf {
    let src = suite.root().join("old");
    write(&src.join("a.txt"), "first");
    write(&src.join("sub").join("b.txt"), "second");
    fs::create_dir_all(src.join("empty")).expect("empty folder");
    src
}

// ---- app names --------------------------------------------------------------------------------

#[test]
fn an_app_name_is_a_plain_name_that_cannot_climb_out_of_the_suite() {
    assert!(valid_app_name("notes"));
    assert!(valid_app_name("ledger-notes_2"));
    assert!(valid_app_name(&"n".repeat(MAX_APP_NAME_LEN)));

    assert!(!valid_app_name(""));
    assert!(!valid_app_name("../escape"));
    assert!(!valid_app_name("a/b"));
    assert!(!valid_app_name("a..b"));
    assert!(!valid_app_name(".hidden"));
    assert!(!valid_app_name("trailing."));
    assert!(!valid_app_name(&"n".repeat(MAX_APP_NAME_LEN + 1)));
}

#[test]
fn the_shared_folder_and_windows_reserved_names_are_not_app_names() {
    assert!(!valid_app_name("shared"));
    assert!(!valid_app_name("Shared"));
    assert!(!valid_app_name("CON"));
    assert!(!valid_app_name("nul.txt"));
}

#[test]
fn an_invalid_name_is_refused_before_any_folder_is_made() {
    let suite = scratch("name-refused");
    assert!(matches!(
        AppRoot::new(&suite, "../escape"),
        Err(AppRootError::InvalidName(_))
    ));
    assert!(!suite.root().join("escape").exists());
}

#[test]
fn two_names_that_differ_only_in_case_cannot_both_have_a_root() {
    let suite = scratch("case-conflict");
    AppRoot::new(&suite, "Notes").expect("the first spelling gets a root");
    match AppRoot::new(&suite, "notes") {
        Err(AppRootError::CaseConflict {
            requested,
            existing,
        }) => {
            assert_eq!(requested, "notes");
            assert_eq!(existing, "Notes");
        }
        Err(other) => panic!("expected a case conflict, got: {other}"),
        Ok(_) => panic!("the second spelling must not get its own root"),
    }
}

// ---- paths inside a root ----------------------------------------------------------------------

#[test]
fn a_path_inside_the_root_is_allowed_and_a_path_out_of_it_is_refused() {
    let suite = scratch("path-escape");
    let root = AppRoot::new(&suite, "notes").expect("app root");

    let inside = root
        .path("docs/one.json")
        .expect("a relative path inside the root");
    assert!(inside.starts_with(root.root()));

    assert!(matches!(
        root.path("../outside.json"),
        Err(AppRootError::PathEscape(_))
    ));
    assert!(matches!(
        root.path("docs/../../outside.json"),
        Err(AppRootError::PathEscape(_))
    ));
}

// ---- migration --------------------------------------------------------------------------------

#[test]
fn a_migration_copies_every_byte_and_folder_and_leaves_the_old_root_alone() {
    let suite = scratch("migrate-copy");
    let src = old_root(&suite);
    let root = AppRoot::new(&suite, "notes").expect("app root");

    root.migrate_from(&src).expect("the migration completes");

    let dest = root.root();
    assert_eq!(read(&dest.join("a.txt")), "first");
    assert_eq!(read(&dest.join("sub").join("b.txt")), "second");
    assert!(dest.join("empty").is_dir(), "empty folders are migrated");
    assert!(
        dest.join(MIGRATION_MARKER).exists(),
        "a finished move leaves its marker"
    );

    assert_eq!(
        read(&src.join("a.txt")),
        "first",
        "the old root is never changed"
    );
    assert!(src.join("sub").join("b.txt").exists());
}

#[test]
fn a_repeated_migration_of_the_same_source_changes_nothing() {
    let suite = scratch("migrate-twice");
    let src = old_root(&suite);
    let root = AppRoot::new(&suite, "notes").expect("app root");

    root.migrate_from(&src).expect("first run");
    root.migrate_from(&src).expect("second run is a no-op");

    assert_eq!(read(&root.root().join("a.txt")), "first");
    assert_eq!(read(&root.root().join("sub").join("b.txt")), "second");
}

#[test]
fn a_migration_refuses_a_different_file_already_in_the_destination_and_never_overwrites_it() {
    let suite = scratch("migrate-collision");
    let src = old_root(&suite);
    let root = AppRoot::new(&suite, "notes").expect("app root");
    write(&root.root().join("a.txt"), "newer and different");

    assert!(matches!(
        root.migrate_from(&src),
        Err(AppRootError::Collision(_))
    ));
    assert_eq!(
        read(&root.root().join("a.txt")),
        "newer and different",
        "the destination file is kept as it was"
    );
    assert!(
        !root.root().join(MIGRATION_MARKER).exists(),
        "a refused migration never leaves a finished marker"
    );
}

#[test]
fn a_destination_file_identical_to_the_source_is_accepted_on_rerun() {
    let suite = scratch("migrate-identical");
    let src = old_root(&suite);
    let root = AppRoot::new(&suite, "notes").expect("app root");
    write(&root.root().join("a.txt"), "first");

    root.migrate_from(&src)
        .expect("an identical file already in place is not a collision");
    assert_eq!(read(&root.root().join("sub").join("b.txt")), "second");
}

#[cfg(unix)]
#[test]
fn a_strict_migration_refuses_a_symlink_in_the_source_and_leaves_no_finished_marker() {
    let suite = scratch("migrate-symlink");
    let src = old_root(&suite);
    std::os::unix::fs::symlink(src.join("a.txt"), src.join("link.txt")).expect("make the link");
    let root = AppRoot::new(&suite, "notes").expect("app root");

    assert!(matches!(
        root.migrate_from(&src),
        Err(AppRootError::UnsupportedSource(_))
    ));
    assert!(
        !root.root().join(MIGRATION_MARKER).exists(),
        "a refused migration never looks finished"
    );
    assert!(
        fs::symlink_metadata(src.join("link.txt"))
            .expect("the old link is still there")
            .file_type()
            .is_symlink(),
        "the old root is never changed"
    );
}
