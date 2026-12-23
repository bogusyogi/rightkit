use super::*;

#[test]
fn model_operation_lock_serializes_same_model_only() {
    let model = format!("lock-test-{}", std::process::id());
    let first = model_operation_lock(&model);
    let first_guard = first.lock().unwrap();
    let second = model_operation_lock(&model);
    assert!(Arc::ptr_eq(&first, &second));
    let other = model_operation_lock("lock-test-other");
    assert!(other.try_lock().is_ok());
    assert!(second.try_lock().is_err());
    drop(first_guard);
    assert!(second.try_lock().is_ok());
}

#[test]
fn partial_archive_path_is_scoped_to_artifact_checksum() {
    let root = Path::new("/tmp/models");
    let first = partial_archive_path(root, "parakeet-tdt", &"AA".repeat(32)).unwrap();
    let second = partial_archive_path(root, "parakeet-tdt", &"BB".repeat(32)).unwrap();
    assert_ne!(first, second);
    assert!(first.to_string_lossy().contains("aa"));
    assert!(second.to_string_lossy().contains("bb"));
}
