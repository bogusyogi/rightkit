use super::*;

fn install_host() {
    crate::test_host::install_test_host();
}

#[test]
fn queue_lock_is_released_on_drop() {
    install_host();
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("queue.json");
    let first = acquire_queue_lock(&state).expect("first engine takes the lock");
    drop(first);
    let again = acquire_queue_lock(&state);
    assert!(again.is_ok(), "lock must free after the holder drops");
}

#[test]
fn second_engine_is_refused_while_first_holds_the_queue() {
    install_host();
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("queue.json");
    let first = acquire_queue_lock(&state).expect("first engine takes the lock");
    let second = acquire_queue_lock(&state);
    let err = second.expect_err("second engine must be refused");
    assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
    assert!(
        err.to_string().contains("in use by another engine"),
        "{err}"
    );
    drop(first);
}

#[test]
fn lock_file_sits_beside_queue_json() {
    let state = PathBuf::from(r"C:\data\ScrapeRight\queue.json");
    assert_eq!(
        queue_lock_path(&state),
        PathBuf::from(r"C:\data\ScrapeRight\queue.lock")
    );
}

#[test]
fn init_rejects_empty_and_relative_app_data_dir() {
    assert_eq!(validated_app_data_dir(""), Err(AppDataDirError::Empty));
    assert_eq!(validated_app_data_dir("  "), Err(AppDataDirError::Empty));
    for rel in [".", "data", r"..\data"] {
        assert_eq!(
            validated_app_data_dir(rel),
            Err(AppDataDirError::Relative(rel.to_string()))
        );
    }
    let err = io::Error::from(AppDataDirError::Empty);
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(err.to_string().contains("app_data_dir_empty"), "{err}");
    let dir = tempfile::tempdir().unwrap();
    let abs = dir.path().to_str().unwrap();
    assert_eq!(validated_app_data_dir(abs), Ok(dir.path().to_path_buf()));
}

#[test]
fn data_dir_is_the_one_stdio_flag() {
    let dir = tempfile::tempdir().unwrap();
    let abs = dir.path().to_path_buf();
    let abs_text = abs.display().to_string();
    let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<String>>();
    assert!(matches!(stdio_data_dir(&args(&[])), StdioArgs::Plain));
    assert!(matches!(
        stdio_data_dir(&args(&["--request", "{}"])),
        StdioArgs::Plain
    ));
    assert!(matches!(
        stdio_data_dir(&args(&["--data-dir", &abs_text])),
        StdioArgs::DataDir(root) if root == abs
    ));
    for bad in [
        args(&["--data-dir"]),
        args(&["--data-dir", "relative"]),
        args(&["--data-dir", &abs_text, "--request", "{}"]),
    ] {
        assert!(
            matches!(stdio_data_dir(&bad), StdioArgs::Invalid),
            "{bad:?}"
        );
    }
}
