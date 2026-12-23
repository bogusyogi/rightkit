#![cfg(unix)]

use rightkit_context_runtime::push::recovery::{RecoveryError, RecoveryScope, RecoveryStore};
use std::os::unix::fs::symlink;

#[test]
fn a_store_opens_behind_a_linked_parent_but_never_through_its_own_link() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let root = folder.path().canonicalize().expect("real folder");
    std::fs::create_dir_all(root.join("home/state")).expect("home");
    symlink(root.join("home"), root.join("linked-home")).expect("link the home");

    let store = RecoveryStore::at(root.join("linked-home/state/runc"));
    let scope = RecoveryScope::new(&root, "session").expect("scope");
    let now = rightkit_context_runtime::push::recovery::now_ms();
    store
        .publish(&scope, b"left out", 60_000, now)
        .expect("keep a text behind a linked parent");

    symlink(root.join("home/state/runc"), root.join("home/state/link")).expect("link the store");
    let refused = RecoveryStore::at(root.join("home/state/link")).identity();
    assert!(
        matches!(refused, Err(RecoveryError::Unavailable)),
        "{refused:?}"
    );
}

#[test]
fn a_link_in_place_of_the_store_file_is_refused_and_its_target_stays_untouched() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let root = folder.path().canonicalize().expect("real folder");
    let store = root.join("runc");
    std::fs::create_dir(&store).expect("store folder");
    let target = root.join("elsewhere.sqlite");
    symlink(&target, store.join("push-artifacts.sqlite")).expect("link the file");

    let refused = RecoveryStore::at(&store).identity();
    assert!(matches!(refused, Err(RecoveryError::Denied)), "{refused:?}");
    assert!(!target.exists(), "the store was created through the link");
}

/// A link at the store path is refused before SQLite opens it: an existing target's bytes stay
/// unchanged, and a dangling link does not make SQLite create its target.
#[test]
fn symlinked_store_path_is_denied_and_target_untouched() {
    let dir = tempfile::tempdir().expect("temporary folder");
    // macOS's default temp folder is under /var, itself a symlink.
    let root = dir.path().canonicalize().expect("real folder");
    let anchors = root.join("anchors");
    std::fs::create_dir_all(&anchors).expect("store folder");
    let target = root.join("victim.bin");
    std::fs::write(&target, b"not a database").expect("victim");
    let link = anchors.join("push-artifacts.sqlite");
    symlink(&target, &link).expect("link the file");
    assert_eq!(
        RecoveryStore::at(&anchors).identity(),
        Err(RecoveryError::Denied)
    );
    assert_eq!(std::fs::read(&target).expect("victim"), b"not a database");

    std::fs::remove_file(&link).expect("unlink");
    let dangling = root.join("never-created");
    symlink(&dangling, &link).expect("dangling link");
    assert_eq!(
        RecoveryStore::at(&anchors).identity(),
        Err(RecoveryError::Denied)
    );
    assert!(!dangling.exists());
}
