//! The native backend is an error on a host without one, never a silent fallback to notify.

use rightkit_file_watch::{TypedOptions, TypedWatcher, WatchBackend};

#[test]
fn native_backend_on_an_unsupported_host_is_an_error_not_a_fallback() {
    if cfg!(any(target_os = "macos", windows)) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let error = TypedWatcher::watch_with(
        dir.path(),
        TypedOptions::new().backend(WatchBackend::Native),
    )
    .err()
    .expect("Native must not silently fall back");
    assert!(matches!(
        error,
        rightkit_file_watch::WatchError::Backend { .. }
    ));
}
