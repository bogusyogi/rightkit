//! The build's scan and the watcher's snapshot name the same files, and neither stops at a folder the
//! user may not read (audit viewright-038).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use rightkit_repo_graph::bootstrap::scan_source_files;
use rightkit_repo_graph::watch::{snapshot, EntryKind, SnapshotConfig};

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
