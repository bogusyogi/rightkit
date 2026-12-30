use super::*;
use std::path::PathBuf;

fn monitor() -> MonitorSnapshot {
    MonitorSnapshot {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
        scale: 1.0,
        work_x: 0.0,
        work_y: 0.0,
        work_width: 1920.0,
        work_height: 1080.0,
    }
}

fn saved(minimized: bool) -> WindowState {
    WindowState {
        x: 100.0,
        y: 80.0,
        width: 1000.0,
        height: 700.0,
        maximized: false,
        minimized,
        monitor: monitor(),
        version: 1,
    }
}

#[test]
fn a_minimised_window_is_saved_without_losing_its_normal_geometry() {
    let prev = saved(false);
    let next = next_state(Some(&prev), monitor(), false, true, None);
    assert!(next.minimized);
    assert_eq!(
        (next.x, next.y, next.width, next.height),
        (100.0, 80.0, 1000.0, 700.0)
    );

    // Un-minimised again: live geometry wins and the flag clears.
    let live = Some((5.0, 6.0, 800.0, 500.0));
    let back = next_state(Some(&next), monitor(), false, false, live);
    assert!(!back.minimized);
    assert_eq!(
        (back.x, back.y, back.width, back.height),
        (5.0, 6.0, 800.0, 500.0)
    );

    // Minimised with nothing saved yet falls back to the default normal rectangle.
    let first = next_state(None, monitor(), false, true, None);
    assert!(first.minimized && first.width > 0.0);
}

#[test]
fn old_state_files_without_the_flag_still_load() {
    let raw = r#"{"x":1.0,"y":2.0,"width":900.0,"height":600.0,"maximized":false,
        "monitor":{"x":0.0,"y":0.0,"width":1920.0,"height":1080.0,"scale":1.0},"version":1}"#;
    let s: WindowState = serde_json::from_str(raw).unwrap();
    assert!(!s.minimized);
}

#[test]
fn the_store_works_standalone_with_an_explicit_directory_and_never_restores_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(PathBuf::from(dir.path()));
    assert_eq!(store.dir(), dir.path());
    assert!(store.saved("main").is_none());

    store.save_state("main", saved(true)).unwrap();
    assert_eq!(store.saved("main"), Some(saved(true)));
    assert!(dir.path().join("window-state.json").is_file());

    // A second store over the same directory sees it; nothing here touched a window.
    let again = WindowStateStore::new(dir.path().to_path_buf());
    assert_eq!(again.saved("main"), Some(saved(true)));
}

#[test]
fn a_state_file_that_does_not_parse_is_set_aside_whole() {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(PathBuf::from(dir.path()));
    let path = dir.path().join("window-state.json");
    std::fs::write(&path, "{ \"states\": ").unwrap();

    store.save_state("other", saved(false)).unwrap();
    let aside = dir.path().join("window-state.damaged.json");
    assert_eq!(std::fs::read_to_string(aside).unwrap(), "{ \"states\": ");
    assert_eq!(store.saved("other"), Some(saved(false)));
}

#[test]
fn concurrent_saves_keep_every_label_and_leave_no_staging_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = std::sync::Arc::new(WindowStateStore::new(dir.path().to_path_buf()));
    std::thread::scope(|scope| {
        for i in 0..8 {
            let store = store.clone();
            scope.spawn(move || {
                for round in 0..10 {
                    let mut state = saved(false);
                    state.x = f64::from(i * 100 + round);
                    store.save_state(&format!("w{i}"), state).unwrap();
                }
            });
        }
    });
    for i in 0..8 {
        let state = store.saved(&format!("w{i}")).expect("label kept");
        assert_eq!(state.x, f64::from(i * 100 + 9), "newest save wins for w{i}");
    }
    // The live file is valid JSON and unique staging files never linger after publication.
    let raw = std::fs::read_to_string(dir.path().join("window-state.json")).unwrap();
    assert!(serde_json::from_str::<serde_json::Value>(&raw).is_ok());
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.contains(".tmp"))
        .collect();
    assert_eq!(leftovers, Vec::<String>::new());
}

#[test]
fn restore_against_a_runtime_with_no_shell_state_is_a_clean_no() {
    let app = tauri::test::mock_app();
    let _w = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(dir.path().to_path_buf());
    store.save_state("main", saved(false)).unwrap();
    // The mock runtime lists no monitors, so nothing can be positioned: false, not a panic or error.
    assert_eq!(store.restore(app.handle(), "main"), Ok(false));
    let show = RestoreOptions {
        show: true,
        ..Default::default()
    };
    assert_eq!(store.restore_with(app.handle(), "main", &show), Ok(false));
    assert_eq!(store.restore(app.handle(), "absent"), Ok(false));
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rk-ws-legacy-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const LEGACY_V0: &str = r#"{"main":{"x":200.0,"y":100.0,"width":2400.0,"height":1600.0,"maximized":true,
"monitor":{"x":0.0,"y":0.0,"width":1440.0,"height":900.0,"scale":2.0}},
"settings":{"x":10.0,"y":10.0,"width":700.0,"height":500.0,"maximized":false,"version":1,
"monitor":{"x":0.0,"y":0.0,"width":1440.0,"height":900.0,"scale":2.0}}}"#;

#[test]
fn import_legacy_migrates_v0_maps_labels_and_is_idempotent() {
    let dir = tmp("import");
    let legacy = dir.join("legacy.json");
    std::fs::write(&legacy, LEGACY_V0).unwrap();
    let store = WindowStateStore::new(dir.join("shell"));
    let r = store
        .import_legacy("coderight", &legacy, &[("main", "main")])
        .unwrap();
    assert_eq!(r, LegacyImport::Imported { entries: 1 });
    let main = store.saved("main").unwrap();
    // v0 physical pixels divided by the scale; version stamped; unmapped label skipped.
    assert_eq!(
        (main.x, main.y, main.width, main.height),
        (100.0, 50.0, 1200.0, 800.0)
    );
    assert!(main.maximized && !main.minimized);
    assert_eq!(main.version, 1);
    assert!(store.saved("settings").is_none());
    // Second call changes nothing, even if the legacy file changed.
    std::fs::write(&legacy, "{}").unwrap();
    assert_eq!(
        store.import_legacy("coderight", &legacy, &[]).unwrap(),
        LegacyImport::AlreadyImported
    );
    assert_eq!(store.saved("main").unwrap().width, 1200.0);
}

#[test]
fn import_legacy_never_overwrites_and_empty_map_keeps_all_labels() {
    let dir = tmp("keep");
    let legacy = dir.join("legacy.json");
    std::fs::write(&legacy, LEGACY_V0).unwrap();
    let store = WindowStateStore::new(dir.join("shell"));
    store.save_state("main", saved(false)).unwrap();
    let r = store.import_legacy("cr", &legacy, &[]).unwrap();
    assert_eq!(r, LegacyImport::Imported { entries: 1 });
    assert_eq!(store.saved("main").unwrap().width, 1000.0);
    assert_eq!(store.saved("settings").unwrap().width, 700.0);
}

#[test]
fn import_legacy_missing_file_is_not_marked_and_bad_input_errors() {
    let dir = tmp("missing");
    let legacy = dir.join("legacy.json");
    let store = WindowStateStore::new(dir.join("shell"));
    assert_eq!(
        store.import_legacy("cr", &legacy, &[]).unwrap(),
        LegacyImport::NoLegacyFile
    );
    std::fs::write(&legacy, LEGACY_V0).unwrap();
    assert_eq!(
        store.import_legacy("cr", &legacy, &[]).unwrap(),
        LegacyImport::Imported { entries: 2 }
    );
    assert!(store.import_legacy("../x", &legacy, &[]).is_err());
    let bad = dir.join("bad.json");
    std::fs::write(&bad, "{not json").unwrap();
    assert!(store.import_legacy("other", &bad, &[]).is_err());
    assert_eq!(
        store
            .import_legacy("other", &dir.join("none.json"), &[])
            .unwrap(),
        LegacyImport::NoLegacyFile
    );
}

// rk-test: pure
#[test]
fn a_skipped_window_is_neither_read_nor_kept() {
    let dir = tempfile::tempdir().unwrap();
    let state = saved(false);
    let before = WindowStateStore::new(dir.path().to_owned());
    before.save_state("main", state.clone()).unwrap();
    before.save_state("popup-0", state.clone()).unwrap();

    let store = WindowStateStore::new(dir.path().to_owned()).skipping(vec!["popup-".into()]);
    assert!(store.saved("popup-0").is_none());
    assert!(store.saved("main").is_some());
    store.save_state("popup-1", state.clone()).unwrap();
    store.save_state("main", state).unwrap();

    let file = WindowStateStore::new(dir.path().to_owned());
    assert!(
        file.saved("popup-0").is_none(),
        "the earlier entry left the file"
    );
    assert!(
        file.saved("popup-1").is_none(),
        "a skipped window is not saved"
    );
    assert!(file.saved("main").is_some());
}
