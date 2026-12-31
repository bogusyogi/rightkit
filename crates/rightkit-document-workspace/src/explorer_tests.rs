//! Tests for the explorer backend. The scan runs on real temporary folders, so the symlink-escape
//! guard is exercised against real links.

use super::{scan_dir_keeping, LIST_DIR_CAP};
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
    use super::finish_listing;
    use crate::documents::testing::StubDocs;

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

/// Link `link` to the folder `target`, without needing any special right.
pub(super) fn link_dir(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink /J: {made:?}");
    }
}

fn names(dir: &Path) -> Vec<String> {
    let (raws, _) = scan_dir_keeping("test", &dir.to_string_lossy(), LIST_DIR_CAP, None, &|_| {
        true
    })
    .unwrap();
    raws.into_iter().map(|raw| raw.name).collect()
}

#[test]
fn a_folder_link_that_leaves_the_folder_or_points_above_it_is_left_out() {
    let root = TestDir::new("links");
    let listed = root.path().join("listed");
    let outside = root.path().join("outside");
    std::fs::create_dir_all(listed.join("real")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    link_dir(&outside, &listed.join("escape"));
    link_dir(root.path(), &listed.join("above"));
    link_dir(&listed, &listed.join("itself"));
    link_dir(&listed.join("real"), &listed.join("inside"));

    assert_eq!(names(&listed), ["inside", "real"]);
}

#[test]
fn a_plain_entry_carries_the_path_type_and_size_that_resolving_it_gives() {
    let root = TestDir::new("plain");
    std::fs::write(root.path().join("Mixed Case.md"), b"four").unwrap();
    std::fs::create_dir(root.path().join("Sub")).unwrap();
    // Asked for in another case where the disk ignores case: the entries keep the disk's own.
    let asked = if cfg!(windows) {
        root.display().to_uppercase()
    } else {
        root.display()
    };

    let (raws, _) = scan_dir_keeping("test", &asked, LIST_DIR_CAP, None, &|_| true).unwrap();

    assert_eq!(raws.len(), 2);
    for raw in &raws {
        let resolved = std::fs::canonicalize(root.path().join(&raw.name)).unwrap();
        let meta = std::fs::metadata(&resolved).unwrap();
        assert_eq!(raw.canon, resolved);
        assert_eq!(raw.is_dir, meta.is_dir());
        assert_eq!(raw.size, (!meta.is_dir()).then_some(meta.len() as i64));
    }
}

/// The two names are two files where the disk tells case apart, and one where it does not.
#[test]
fn names_that_differ_only_by_case_are_listed_as_the_disk_holds_them() {
    let root = TestDir::new("case");
    std::fs::write(root.path().join("note.md"), b"a").unwrap();
    std::fs::write(root.path().join("NOTE.md"), b"b").unwrap();
    let held = std::fs::read_dir(root.path()).unwrap().count();

    let mut listed = names(root.path());
    listed.dedup();

    assert_eq!(listed.len(), held);
}
