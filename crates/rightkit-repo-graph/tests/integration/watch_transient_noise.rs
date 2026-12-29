//! Watch noise (Blueprint OSS gap, chokidar's atomic fold and ignore list). An editor or `sed -i`
//! save writes a scratch file and renames it over the target; the watcher must report one change
//! to the target and nothing for the scratch names (on the Dell, 28 of 81 full constructions
//! began with a `sed` temp file).
//!
//! The watcher is the real native one over a scratch directory. The snapshot backstop is set an
//! hour away so every event comes from the native queue.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rightkit_repo_graph::graph::is_editor_transient_file;
use rightkit_repo_graph::watch::{EventKind, NativeWatcher, SnapshotConfig, WatchEvent};

const SETTLE_MS: u64 = 200;
const HOUR_MS: u64 = 3_600_000;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-watch-noise-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn collect(watcher: &mut NativeWatcher, window: Duration) -> Vec<WatchEvent> {
    let deadline = Instant::now() + window;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        seen.extend(watcher.poll(|_| Ok(())).expect("poll"));
        std::thread::sleep(Duration::from_millis(25));
    }
    seen
}

fn config(root: &Path) -> SnapshotConfig {
    SnapshotConfig::new(root)
        .debounce_ms(SETTLE_MS)
        .snapshot_interval_ms(HOUR_MS)
        .healthy_snapshot_interval_ms(HOUR_MS)
}

#[test]
fn transient_names_are_recognised() {
    if !crate::alone(concat!(module_path!(), "::transient_names_are_recognised")) {
        return;
    }
    for name in [
        "sedAbC123",
        "sed7Hk2Qz",
        "a.rs.tmp.4242.1f3a9c",
        ".tmpAb12Cd",
        "a.rs~",
        ".a.rs.swp",
        "a.rs.swx",
        "4913",
        ".#a.rs",
        "#a.rs#",
        "a.rs___jb_tmp___",
        "a.rs___jb_old___",
        "a.rs.sublime_tmp.tmp",
        "a.subl123.tmp",
    ] {
        assert!(is_editor_transient_file(name), "{name} is a scratch name");
    }
    for name in [
        "a.rs",
        "sed.rs",
        "seduction",
        "sedan.rs",
        "tmp.rs",
        "x.tmp",
        "4914",
        "report.tmp.final",
    ] {
        assert!(!is_editor_transient_file(name), "{name} is source");
    }
}

#[test]
fn atomic_save_is_one_change_to_the_target() {
    if !crate::alone(concat!(
        module_path!(),
        "::atomic_save_is_one_change_to_the_target"
    )) {
        return;
    }
    let root = scratch("atomic");
    fs::write(root.join("a.rs"), "fn a() {}\n").expect("seed");
    let mut watcher = NativeWatcher::new(config(&root)).expect("watcher");

    fs::write(root.join("sedAbC123"), "fn a() { 1 }\n").expect("temp");
    fs::rename(root.join("sedAbC123"), root.join("a.rs")).expect("rename over target");
    fs::write(root.join("4913"), "").expect("vim probe");
    fs::write(root.join(".a.rs.swp"), "swap").expect("swap");

    let events = collect(&mut watcher, Duration::from_millis(SETTLE_MS * 8));
    assert!(
        events
            .iter()
            .all(|event| event.path == "a.rs" && event.rename_to.is_none()),
        "only the target is reported: {events:?}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == EventKind::Modify)
            .count(),
        1,
        "exactly one modify of the target: {events:?}"
    );
    assert_eq!(events.len(), 1, "nothing else is reported: {events:?}");
}

#[test]
fn scratch_files_alone_report_nothing() {
    if !crate::alone(concat!(
        module_path!(),
        "::scratch_files_alone_report_nothing"
    )) {
        return;
    }
    let root = scratch("scratch-only");
    fs::write(root.join("a.rs"), "fn a() {}\n").expect("seed");
    let mut watcher = NativeWatcher::new(config(&root)).expect("watcher");
    // macOS FSEvents can deliver the seed write that landed just before the stream started. That
    // is the target's own change, not scratch noise, so it is drained before the scratch names are
    // written.
    let _ = collect(&mut watcher, Duration::from_millis(SETTLE_MS * 4));

    fs::write(root.join("a.rs.tmp.9001.beef"), "partial").expect("temp");
    fs::remove_file(root.join("a.rs.tmp.9001.beef")).expect("remove temp");
    fs::write(root.join("a.rs~"), "backup").expect("backup");

    let events = collect(&mut watcher, Duration::from_millis(SETTLE_MS * 6));
    assert!(events.is_empty(), "no event for scratch names: {events:?}");
}

#[test]
fn a_busy_path_is_held_until_it_settles() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_busy_path_is_held_until_it_settles"
    )) {
        return;
    }
    let root = scratch("settle");
    fs::write(root.join("a.rs"), "fn a() {}\n").expect("seed");
    let mut watcher = NativeWatcher::new(config(&root)).expect("watcher");

    fs::write(root.join("a.rs"), "fn a() { 1 }\n").expect("edit");
    std::thread::sleep(Duration::from_millis(50));
    let early = watcher.poll(|_| Ok(())).expect("poll");
    assert!(early.is_empty(), "held inside the window: {early:?}");

    let later = collect(&mut watcher, Duration::from_millis(SETTLE_MS * 6));
    assert_eq!(later.len(), 1, "released after the quiet window: {later:?}");
    assert_eq!(later[0].path, "a.rs");
}
