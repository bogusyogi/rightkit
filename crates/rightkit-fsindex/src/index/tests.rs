#![cfg(target_os = "macos")]

use super::*;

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
