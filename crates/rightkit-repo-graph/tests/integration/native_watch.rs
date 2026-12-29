//! The native (rightkit-file-watch) backend surfaces source changes on its own: the snapshot
//! interval is set far beyond the test window, so a periodic reconcile cannot stand in for native
//! events.
use rightkit_repo_graph::watch::{NativeWatcher, SnapshotConfig};
use std::fs;
use std::time::{Duration, Instant};

fn wait_for_event(watcher: &mut NativeWatcher, file: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let events = watcher.poll(|_| Ok(())).expect("poll succeeds");
        if events.iter().any(|event| event.path.ends_with(file)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn native_backend_reports_created_and_modified_source_files() {
    if !crate::alone(concat!(
        module_path!(),
        "::native_backend_reports_created_and_modified_source_files"
    )) {
        return;
    }
    // The only test in this binary: keep the watcher's git away from the developer's config.
    let none =
        std::env::temp_dir().join(format!("rk-native-watch-no-config-{}", std::process::id()));
    std::env::set_var("GIT_CONFIG_GLOBAL", none.join("gitconfig"));
    std::env::set_var("XDG_CONFIG_HOME", &none);
    std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    // A git hook exports these, and they would aim git at the real repository.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_NAMESPACE",
    ] {
        std::env::remove_var(name);
    }
    let root = std::env::temp_dir().join(format!("rk-native-watch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
    let config = SnapshotConfig::new(&root)
        .debounce_ms(20)
        .snapshot_interval_ms(600_000);
    let mut watcher = NativeWatcher::start(config).expect("native watcher starts");

    fs::write(root.join("src/added.rs"), "pub fn b() {}\n").unwrap();
    assert!(
        wait_for_event(&mut watcher, "added.rs"),
        "no native event for a created file"
    );

    fs::write(root.join("src/lib.rs"), "pub fn a() { let _ = 1; }\n").unwrap();
    assert!(
        wait_for_event(&mut watcher, "lib.rs"),
        "no native event for a modified file"
    );

    // A refresh that could not read a file has it reported once more, though it did not change.
    watcher
        .reconcile_now(|_| Ok(()))
        .expect("snapshot succeeds");
    watcher.mark_unread(["src"]);
    let again = watcher
        .reconcile_now(|_| Ok(()))
        .expect("snapshot succeeds");
    for file in ["src/added.rs", "src/lib.rs"] {
        assert!(
            again.iter().any(|event| event.path == file),
            "{file} is not reported again: {again:?}"
        );
    }
    let settled = watcher
        .reconcile_now(|_| Ok(()))
        .expect("snapshot succeeds");
    assert!(settled.is_empty(), "reported without end: {settled:?}");
    watcher.shutdown().expect("watcher shuts down");
    let _ = fs::remove_dir_all(&root);
}
