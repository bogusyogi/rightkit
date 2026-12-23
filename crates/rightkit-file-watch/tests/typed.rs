//! The typed watcher and the async `FileWatcher` report a missing root as an error, not a silent watch.

use rightkit_file_watch::TypedWatcher;

#[test]
fn typed_start_returns_failure_for_unavailable_root() {
    let dir = tempfile::tempdir().unwrap();
    assert!(TypedWatcher::watch(dir.path().join("missing")).is_err());
}

#[cfg(feature = "async")]
#[test]
fn file_watcher_watch_typed_delegates_to_typed_watcher() {
    let dir = tempfile::tempdir().unwrap();
    assert!(rightkit_file_watch::FileWatcher::watch_typed(dir.path()).is_ok());
    assert!(rightkit_file_watch::FileWatcher::watch_typed(dir.path().join("missing")).is_err());
}
