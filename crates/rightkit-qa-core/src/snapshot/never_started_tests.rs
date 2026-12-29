use super::*;

#[test]
fn a_run_that_never_started_leaves_live_data_alone() {
    let root = std::env::temp_dir().join(format!("rkqa-set-aside-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let live = root.join("data");
    fs::create_dir_all(&live).unwrap();
    fs::write(live.join("note.txt"), "the owner's later work").unwrap();
    let managed = root.join("managed");
    let app_dir = managed.join(SNAPSHOTS_DIR).join("sample");
    let snap_dir = app_dir.join("one");
    fs::create_dir_all(&snap_dir).unwrap();
    fs::write(snap_dir.join("copy.txt"), "before").unwrap();
    let marker = serde_json::json!({
        "schema": SCHEMA, "snapshotId": "one", "app": "sample", "state": STATE_ARMED,
        "ownerPid": 4_000_000_000u32, "ownerCommand": null, "createdAt": now_iso(),
        "snapshotDir": snap_dir, "credentials": [], "started": false,
        "roots": [{"index": 0, "livePath": live, "existed": true}],
    });
    fs::write(app_dir.join(MARKER_FILE), marker.to_string()).unwrap();

    let notes = recover_all(&managed).unwrap();
    assert!(notes[0].contains("never started"), "{notes:?}");
    assert!(!app_dir.join(MARKER_FILE).exists());
    let kept = managed.join(SET_ASIDE_DIR).join("sample-one");
    assert_eq!(fs::read_to_string(kept.join("copy.txt")).unwrap(), "before");
    assert_eq!(
        fs::read_to_string(live.join("note.txt")).unwrap(),
        "the owner's later work"
    );
    fs::remove_dir_all(&root).unwrap();
}
