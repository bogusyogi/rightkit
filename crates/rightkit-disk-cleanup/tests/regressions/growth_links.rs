//! A link the scan skips by design is not a gap: two scans of a folder holding one still compare.
#![cfg(unix)]

use std::fs;

use rightkit_disk_cleanup::folder_growth::compare_folders;
use rightkit_disk_cleanup::model::ScanOptions;
use rightkit_disk_cleanup::scan::scan;
use rightkit_disk_cleanup::store::Snapshot;

#[test]
fn a_skipped_link_does_not_stop_the_comparison() {
    let dir = std::env::temp_dir().join(format!("rk-growth-links-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("folder")).expect("folder");
    fs::write(dir.join("folder/a"), vec![0_u8; 4096]).expect("file");
    std::os::unix::fs::symlink("folder", dir.join("link")).expect("link");
    let dir = fs::canonicalize(dir).expect("path");
    let take = || {
        Snapshot::new(
            scan(std::slice::from_ref(&dir), &ScanOptions::default()),
            Vec::new(),
        )
    };
    let previous = take();
    fs::write(dir.join("folder/b"), vec![0_u8; 8192]).expect("more");
    let compared = compare_folders(&previous, &take(), 10);
    assert!(compared.comparable, "{:?}", compared.reasons);
    let _ = fs::remove_dir_all(&dir);
}
