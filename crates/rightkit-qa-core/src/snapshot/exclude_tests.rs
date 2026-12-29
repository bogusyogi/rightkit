use super::*;

#[test]
fn excluded_matches_the_path_and_what_is_under_it_only() {
    let ex = vec!["chat".to_string(), "a/b".to_string()];
    assert!(excluded("chat", &ex));
    assert!(excluded("chat/trace.sqlite3", &ex));
    assert!(excluded("a/b/c", &ex));
    assert!(!excluded("chatter", &ex));
    assert!(!excluded("a", &ex));
    assert!(!excluded("a/bc", &ex));
}

#[test]
fn restore_keeps_excluded_live_state_and_restores_the_rest() {
    let tmp =
        std::env::temp_dir().join(format!("rkqa-exclude-{}-{}", std::process::id(), new_id()));
    let live = tmp.join("live");
    let snap = tmp.join("snap");
    fs::create_dir_all(live.join("chat")).unwrap();
    fs::write(live.join("settings.json"), b"before").unwrap();
    fs::write(live.join("chat").join("route.json"), b"r1").unwrap();
    let ex = vec!["chat".to_string()];
    let entries = scan_excluding(&live, &ex).unwrap();
    assert!(entries.iter().all(|e| !e.rel.starts_with("chat")));
    copy_tree(&live, &snap, &entries, None).unwrap();
    // The run changes owned data; another process rewrites and removes chat files meanwhile.
    fs::write(live.join("settings.json"), b"after").unwrap();
    fs::write(live.join("added.txt"), b"x").unwrap();
    fs::remove_file(live.join("chat").join("route.json")).unwrap();
    fs::write(live.join("chat").join("route2.json"), b"r2").unwrap();
    restore_root(&live, &snap, true, &entries, &ex).unwrap();
    assert_eq!(fs::read(live.join("settings.json")).unwrap(), b"before");
    assert!(!live.join("added.txt").exists());
    assert_eq!(
        fs::read(live.join("chat").join("route2.json")).unwrap(),
        b"r2"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn a_second_snapshot_links_unchanged_content_from_the_store_and_restore_never_shares_a_file_with_it(
) {
    let tmp = std::env::temp_dir().join(format!("rkqa-store-{}-{}", std::process::id(), new_id()));
    let (live, store) = (tmp.join("live"), tmp.join("store"));
    fs::create_dir_all(&live).unwrap();
    fs::write(live.join("big.bin"), b"payload").unwrap();
    let entries = scan(&live).unwrap();
    copy_tree(&live, &tmp.join("snap1"), &entries, Some(&store)).unwrap();
    copy_tree(&live, &tmp.join("snap2"), &entries, Some(&store)).unwrap();
    assert_eq!(
        fs::read_dir(&store).unwrap().count(),
        1,
        "one store entry for one content"
    );
    assert_eq!(
        fs::read(tmp.join("snap2").join("big.bin")).unwrap(),
        b"payload"
    );
    assert!(
        diff(&entries, &scan(&tmp.join("snap2")).unwrap(), false).is_empty(),
        "the linked copy matches the manifest"
    );
    // The run rewrites the live file; restore puts the snapshot's bytes back and the store keeps its own.
    fs::write(live.join("big.bin"), b"changed").unwrap();
    restore_root(&live, &tmp.join("snap2"), true, &entries, &[]).unwrap();
    assert_eq!(fs::read(live.join("big.bin")).unwrap(), b"payload");
    fs::write(live.join("big.bin"), b"changed again").unwrap();
    let key = store_key(
        entries
            .iter()
            .find(|e| e.kind == "file")
            .unwrap()
            .sha256
            .as_deref()
            .unwrap(),
        entries.iter().find(|e| e.kind == "file").unwrap().mode,
    );
    assert_eq!(
        fs::read(store.join(&key)).unwrap(),
        b"payload",
        "a write to the live data never reaches the store"
    );
    prune_store(&store, &std::collections::BTreeSet::new());
    assert_eq!(fs::read_dir(&store).unwrap().count(), 0);
    let _ = fs::remove_dir_all(&tmp);
}
