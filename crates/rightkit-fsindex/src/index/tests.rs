#![cfg(target_os = "macos")]

use super::*;

#[test]
fn a_mount_point_stays_out_unless_a_root_of_its_own_covers_it() {
    let dir = |flags| EntryData {
        kind: KIND_DIR,
        flags,
        ..EntryData::default()
    };
    let mut store = Store::create(None, Vec::new(), 1).unwrap();
    let boot = store.add_root(b"/", dir(0)).unwrap();
    let volumes = store.add_child(boot, b"Volumes", dir(0)).unwrap();
    store.add_child(volumes, b"X", dir(FLAG_MOUNT)).unwrap();
    assert_eq!(
        mount_entry(&store, b"/Volumes/X/a"),
        Some(&b"/Volumes/X"[..])
    );
    // A folder on the drive that is a root of its own is listed.
    store.add_root(b"/Volumes/X/Photos", dir(0)).unwrap();
    assert_eq!(mount_entry(&store, b"/Volumes/X/Photos/a"), None);
    assert!(mount_entry(&store, b"/Volumes/X/other").is_some());
}

#[test]
fn a_folder_swapped_for_another_of_the_same_name_is_listed_again() {
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let root = base.join("root");
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::fs::write(root.join("app/before"), b"before").unwrap();
    let mut cfg = Config::new(vec![root.clone()]);
    cfg.watch = false;
    cfg.home_dirs = Some(Vec::new());
    std::env::set_var("HOME", &base);
    let index = Index::open(cfg).unwrap();

    // Kept beside the root, so the new folder cannot get its file id.
    std::fs::rename(root.join("app"), base.join("old-app")).unwrap();
    std::fs::create_dir(root.join("app")).unwrap();
    std::fs::write(root.join("app/after"), b"after").unwrap();
    let mut worker = Worker {
        shared: index.shared.clone(),
        max_seen: 0,
        pending: Pending::default(),
        last_commit: Instant::now(),
        last_compact: Instant::now(),
        compaction_requested: None,
        last_trim: Instant::now(),
        rescans: RescanGovernor::with_defaults(),
        relists: RelistBudget::from_config(None, Instant::now()),
        state_dir: None,
    };
    worker.sync_path(&pb(&root), &mut HashSet::new());

    let store = rd(&index.shared);
    assert!(store.lookup(&pb(&root.join("app/after"))).is_some());
    assert!(store.lookup(&pb(&root.join("app/before"))).is_none());
}

#[test]
fn capped_subtree_and_full_rebuild_preserve_existing_children() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::write(root.join("keep"), b"keep").unwrap();
    let mut cfg = Config::new(vec![root.clone()]);
    cfg.watch = false;
    cfg.include_build_output = true;
    cfg.home_dirs = Some(Vec::new());
    // Opening probes `$HOME/Library` for Full Disk Access; keep it out of the real home.
    std::env::set_var("HOME", &root);
    // Initial crawl may be capped; seed the old store explicitly to represent a
    // previously complete index whose persisted footprint now exceeds its limit.
    cfg.write_budget = Some(crate::WriteBudgetConfig::new(u64::MAX).with_max_footprint(1));
    let index = Index::open(cfg).unwrap();
    {
        let mut store = wr(&index.shared);
        store.set_max_footprint(None);
        let parent = store.lookup(&pb(&root)).unwrap();
        if store.lookup(&pb(&root.join("keep"))).is_none() {
            store
                .add_child(parent, b"keep", EntryData::default())
                .unwrap();
        }
        store.set_max_footprint(Some(1));
    }
    let mut worker = Worker {
        shared: index.shared.clone(),
        max_seen: 0,
        pending: Pending::default(),
        last_commit: Instant::now(),
        last_compact: Instant::now(),
        compaction_requested: None,
        last_trim: Instant::now(),
        rescans: RescanGovernor::with_defaults(),
        relists: RelistBudget::from_config(None, Instant::now()),
        state_dir: None,
    };
    worker.rescan_subtree(&pb(&root));
    assert!(rd(&index.shared).lookup(&pb(&root.join("keep"))).is_some());
    assert!(matches!(
        index.status().rescan_deferred,
        Some(RescanDeferral::FootprintCap { .. })
    ));
    assert!(!worker.full_rescan());
    assert!(rd(&index.shared).lookup(&pb(&root.join("keep"))).is_some());
    assert_eq!(index.status().full_rescans, 0);
}
