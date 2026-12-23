//! A scan root reached through a symlinked folder is never inspected.
#![cfg(unix)]

use rightkit_disk_cleanup::{ScanOptions, scan};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

struct Fixture(PathBuf);
impl Fixture {
    fn new(name: &str) -> Self {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("rightkit-native-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn native_symlink_ancestor_blocks_requested_descendant() {
    let fixture = Fixture::new("ancestor");
    let target = fixture.0.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("secret"), b"never inspected through link").unwrap();
    symlink(&target, fixture.0.join("link")).unwrap();
    let report = scan(&[fixture.0.join("link/secret")], &ScanOptions::default());
    assert!(report.entries.is_empty());
    assert!(report.accounting.incomplete);
    assert!(
        report
            .skipped_links
            .iter()
            .any(|link| link.reason.contains("symlink"))
    );
}
