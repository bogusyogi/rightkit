//! A window state file written before the `version` field holds physical pixels.

use rightkit_tauri_shell::window_state::WindowStateStore;

#[test]
fn an_unversioned_state_file_is_read_in_logical_pixels() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(
        dir.path().join("window-state.json"),
        r#"{"main":{"x":200,"y":100,"width":1600,"height":1200,"maximized":true,"monitor":{"x":0,"y":0,"width":1920,"height":1080,"scale":2}}}"#,
    )
    .expect("old state file");

    let state = WindowStateStore::new(dir.path().to_path_buf())
        .saved("main")
        .expect("the saved window is kept");

    assert_eq!((state.x, state.y), (100.0, 50.0));
    assert_eq!((state.width, state.height), (800.0, 600.0));
    assert!(state.maximized);
    assert!(!state.minimized);
    assert_eq!(state.version, 1);
}
