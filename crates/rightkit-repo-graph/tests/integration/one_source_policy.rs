//! The build's scan and the watcher's snapshot name the same files, and neither stops at a folder the
//! user may not read (audit viewright-038).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use rightkit_repo_graph::bootstrap::scan_source_files;
use rightkit_repo_graph::watch::{snapshot, EntryKind, SnapshotConfig};
#[cfg(unix)]
use rightkit_repo_graph::watch::{EventKind, NativeWatcher};

fn write(root: &Path, path: &str, text: &str) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(target, text).unwrap();
}

fn scanned(root: &Path) -> BTreeSet<String> {
    scan_source_files(root)
        .into_iter()
        .map(|file| file.path)
        .collect()
}

fn watched(root: &Path) -> BTreeSet<String> {
    snapshot(&SnapshotConfig::new(root))
        .unwrap()
        .entries
        .into_iter()
        .filter(|entry| entry.kind == EntryKind::File)
        .map(|entry| entry.path)
        .collect()
}

#[test]
fn the_scan_and_the_watcher_leave_out_the_same_files() {
    if !crate::alone(concat!(
        module_path!(),
        "::the_scan_and_the_watcher_leave_out_the_same_files"
    )) {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for (path, text) in [
        (".gitignore", "*.log\n!keep.local\n"),
        (".git/info/exclude", "*.local\n"),
        ("pkg/.gitignore", "generated/\n*.tmp.ts\n!kept.log\n"),
        ("pkg/a.ts", "export const a = 1;\n"),
        ("pkg/kept.log", "kept\n"),
        ("keep.local", "kept\n"),
        ("pkg/generated/x.ts", "export const x = 1;\n"),
        ("pkg/deep/b.tmp.ts", "export const b = 1;\n"),
        ("notes.local", "mine\n"),
        ("other.log", "log\n"),
        ("sub/.git", "gitdir: ../.git/modules/sub\n"),
        ("sub/lib.ts", "export const s = 1;\n"),
        (".venv/lib/site.py", "x = 1\n"),
        (".gradle/cache.kts", "val x = 1\n"),
    ] {
        write(&root, path, text);
    }
    let kept: BTreeSet<String> = [
        ".gitignore",
        "keep.local",
        "pkg/.gitignore",
        "pkg/a.ts",
        "pkg/kept.log",
    ]
    .map(str::to_owned)
    .into();
    assert_eq!(scanned(&root), kept);
    assert_eq!(watched(&root), kept);
}

#[cfg(unix)]
#[test]
fn a_folder_or_file_without_read_permission_does_not_stop_the_snapshot() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_folder_or_file_without_read_permission_does_not_stop_the_snapshot"
    )) {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    write(&root, "src/a.ts", "export const a = 1;\n");
    write(&root, "closed/b.ts", "export const b = 1;\n");
    write(&root, "locked.ts", "export const c = 1;\n");
    std::os::unix::fs::symlink("loop", root.join("loop")).unwrap();
    let allow = |path: &str, mode: u32| {
        fs::set_permissions(root.join(path), fs::Permissions::from_mode(mode)).unwrap();
    };
    allow("closed", 0);
    allow("locked.ts", 0);
    // Root reads everything, whatever the mode says.
    let root_user = fs::read_dir(root.join("closed")).is_ok();
    let taken = snapshot(&SnapshotConfig::new(&root));
    allow("closed", 0o755);
    allow("locked.ts", 0o644);
    if root_user {
        return;
    }
    let found: Vec<_> = taken
        .unwrap()
        .entries
        .into_iter()
        .map(|entry| (entry.path, entry.reason))
        .collect();
    let unreadable = Some("unreadable".to_owned());
    assert_eq!(
        found,
        [
            ("closed".to_owned(), unreadable.clone()),
            ("locked.ts".to_owned(), unreadable),
            ("src".to_owned(), None),
            ("src/a.ts".to_owned(), None),
        ]
    );
}

/// The reconcile after a folder closes reported every file in it deleted, and the graph dropped them.
#[cfg(unix)]
#[test]
fn a_folder_that_closes_while_watched_deletes_nothing_until_it_can_be_read() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_folder_that_closes_while_watched_deletes_nothing_until_it_can_be_read"
    )) {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    write(&root, "lib/b.rs", "pub fn beta() {}\n");
    write(&root, "lib/deep/c.rs", "pub fn gamma() {}\n");
    let allow = |mode: u32| {
        fs::set_permissions(root.join("lib"), fs::Permissions::from_mode(mode)).unwrap();
    };
    let mut watcher = NativeWatcher::start(SnapshotConfig::new(&root)).unwrap();
    // Mode 0 does not list; mode 0o600 lists, but gives no metadata of what it holds.
    for closed in [0, 0o600] {
        allow(closed);
        // Root reads everything, whatever the mode says.
        let root_user = fs::File::open(root.join("lib/b.rs")).is_ok();
        let first = watcher.reconcile_now(|_| Ok(()));
        let second = watcher.reconcile_now(|_| Ok(()));
        allow(0o755);
        if root_user {
            return;
        }
        assert_eq!(first.unwrap(), []);
        assert_eq!(second.unwrap(), []);
    }
    // A delete made while the folder was closed is still seen once it opens.
    allow(0);
    watcher.reconcile_now(|_| Ok(())).unwrap();
    allow(0o755);
    fs::remove_file(root.join("lib/deep/c.rs")).unwrap();
    let opened: Vec<_> = watcher
        .reconcile_now(|_| Ok(()))
        .unwrap()
        .into_iter()
        .map(|event| (event.kind, event.path))
        .collect();
    assert_eq!(
        opened,
        [
            (EventKind::Delete, "lib/deep/c.rs".to_owned()),
            (EventKind::Modify, ".git/HEAD".to_owned()),
        ]
    );
}

/// The baseline never held what such a folder held, so only a discovery finds what went from it.
#[cfg(unix)]
#[test]
fn a_folder_closed_at_the_start_asks_for_a_discovery_when_it_opens_or_vanishes() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_folder_closed_at_the_start_asks_for_a_discovery_when_it_opens_or_vanishes"
    )) {
        return;
    }
    use std::os::unix::fs::PermissionsExt as _;
    for vanishes in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        write(&root, "lib/b.rs", "pub fn beta() {}\n");
        let allow = |path: &str, mode: u32| {
            fs::set_permissions(root.join(path), fs::Permissions::from_mode(mode)).unwrap();
        };
        allow("lib", 0);
        // Root reads everything, whatever the mode says.
        let root_user = fs::read_dir(root.join("lib")).is_ok();
        let mut watcher = NativeWatcher::start(SnapshotConfig::new(&root)).unwrap();
        let closed = watcher.reconcile_now(|_| Ok(()));
        // A rename within the root leaves the folder closed under its new name.
        let now = if vanishes {
            fs::rename(root.join("lib"), root.join("moved")).unwrap();
            "moved"
        } else {
            allow("lib", 0o755);
            "lib"
        };
        let after = watcher.reconcile_now(|_| Ok(()));
        let settled = watcher.reconcile_now(|_| Ok(()));
        allow(now, 0o755);
        if root_user {
            return;
        }
        assert_eq!(closed.unwrap(), []);
        assert!(
            after.unwrap().iter().any(|event| event.path == ".git/HEAD"),
            "vanishes={vanishes}: no discovery asked for"
        );
        assert_eq!(settled.unwrap(), []);
    }
}

#[cfg(windows)]
#[test]
fn a_file_held_without_read_sharing_does_not_stop_the_snapshot() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_file_held_without_read_sharing_does_not_stop_the_snapshot"
    )) {
        return;
    }
    use std::os::windows::fs::OpenOptionsExt as _;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    write(&root, "locked.ts", "export const c = 1;\n");
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(root.join("locked.ts"))
        .unwrap();
    let taken = snapshot(&SnapshotConfig::new(&root));
    drop(held);
    let found: Vec<_> = taken
        .unwrap()
        .entries
        .into_iter()
        .map(|entry| (entry.path, entry.reason))
        .collect();
    assert_eq!(
        found,
        [("locked.ts".to_owned(), Some("unreadable".to_owned()))]
    );
}
