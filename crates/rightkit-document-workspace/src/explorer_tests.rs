//! Tests for the explorer backend. The scan runs on real temporary folders, so the symlink-escape
//! guard is exercised against real links.
#![cfg(unix)]

use super::{finish_listing, scan_dir_keeping, LIST_DIR_CAP};
use crate::documents::testing::StubDocs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Unique temp dir per fixture, removed on drop (including panic paths).
struct TestDir(PathBuf);
static NEXT: AtomicU64 = AtomicU64::new(0);

impl TestDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rightkit-explorer-test-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn display(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
#[test]
fn symlinked_entries_escaping_dir_are_dropped_from_the_listing() {
    let outer = TestDir::new("escape-outer");
    let inner = TestDir::new("escape-inner");
    let secret = outer.path().join("secret.md");
    std::fs::write(&secret, "secret").unwrap();
    std::fs::write(outer.path().join("outside.txt"), "x").unwrap();
    // A file symlink and a dir symlink, both pointing OUTSIDE the listed dir.
    std::os::unix::fs::symlink(&secret, inner.path().join("alias.md")).unwrap();
    std::os::unix::fs::symlink(outer.path(), inner.path().join("outer-link")).unwrap();
    std::fs::write(inner.path().join("legit.md"), "ok").unwrap();

    let (raws, truncated) =
        scan_dir_keeping("Test", &inner.display(), LIST_DIR_CAP, None, &|_| true).unwrap();
    let listing = finish_listing(&inner.display(), raws, truncated, &StubDocs);
    let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["legit.md"]);
}
