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
