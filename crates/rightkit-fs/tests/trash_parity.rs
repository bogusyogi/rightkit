//! `move_to_trash` against the `trash` crate it replaces, on the real Trash or Recycle Bin.
//!
//! The same made-up item is deleted once by each, and what can be observed must be equal: it left its
//! folder, it is in the trash (not deleted outright), and what is there is what was deleted. Ours is
//! witnessed by the library (Windows, Linux) or by the file system (macOS, where the library cannot
//! list), never only by our own reading of the trash. Every item is taken out of the trash again.

use rightkit_fs::move_to_trash;
use rightkit_fs::trash::{lookup, restore};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug)]
enum Shape {
    File,
    Folder,
    Unicode,
    Link,
}

/// What is at a path, without following a link.
#[derive(Debug, PartialEq, Eq)]
enum Snapshot {
    Missing,
    File(Vec<u8>),
    Folder(Vec<(String, Snapshot)>),
    Link(PathBuf),
}

#[derive(Debug, PartialEq, Eq)]
struct Observed {
    left_its_folder: bool,
    link_target_kept: bool,
    in_trash: usize,
}

fn snapshot(path: &Path) -> Snapshot {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Snapshot::Missing;
    };
    if meta.file_type().is_symlink() {
        let target = fs::read_link(path).unwrap();
        // Only the name: each case has a folder of its own.
        Snapshot::Link(target.file_name().unwrap().into())
    } else if meta.is_dir() {
        let mut children: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap())
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                (name, snapshot(&entry.path()))
            })
            .collect();
        children.sort_by(|a, b| a.0.cmp(&b.0));
        Snapshot::Folder(children)
    } else {
        Snapshot::File(fs::read(path).unwrap())
    }
}

/// A fresh folder on the volume of the user's own trash.
fn folder() -> (tempfile::TempDir, PathBuf) {
    // Linux: `/tmp` may be another volume, whose trash is a different one.
    #[cfg(target_os = "linux")]
    let temp = tempfile::tempdir_in(std::env::var_os("HOME").unwrap()).unwrap();
    #[cfg(not(target_os = "linux"))]
    let temp = tempfile::tempdir().unwrap();
    // Long names (a runner's TEMP may be an 8.3 name) in the plain `C:\` form the bin records.
    let real = rightkit_fs::plain::plain_path(fs::canonicalize(temp.path()).unwrap());
    (temp, real)
}

/// Makes one item in `dir`. No extension: Explorer may hide it in the names the library reads.
fn make(dir: &Path, shape: Shape) -> Option<PathBuf> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let tail = match shape {
        Shape::Unicode => "naïve 名前 (1)",
        _ => "item",
    };
    let path = dir.join(format!("rk-parity-{}-{n}-{tail}", std::process::id()));
    match shape {
        Shape::File | Shape::Unicode => fs::write(&path, b"made up").unwrap(),
        Shape::Folder => {
            fs::create_dir(&path).unwrap();
            fs::create_dir(path.join("inner")).unwrap();
            fs::write(path.join("inner").join("a"), b"one").unwrap();
            fs::write(path.join("b"), b"two").unwrap();
        }
        Shape::Link => {
            let target = dir.join("target");
            fs::write(&target, b"kept").unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &path).unwrap();
            #[cfg(windows)]
            if let Err(e) = std::os::windows::fs::symlink_file(&target, &path) {
                eprintln!("NOT RUN: the link case, this account cannot make links: {e}");
                return None;
            }
        }
    }
    Some(path)
}

fn library_delete(path: &Path) -> Result<(), ::trash::Error> {
    // The default on macOS asks Finder by AppleScript, which needs a desktop and a permission.
    #[cfg(target_os = "macos")]
    {
        use ::trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = ::trash::TrashContext::default();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path)
    }
    #[cfg(not(target_os = "macos"))]
    ::trash::delete(path)
}

/// Looks in the trash for what came from `dir`, then takes it out again to `path`.
#[cfg(not(target_os = "macos"))]
fn witness(dir: &Path, path: &Path) -> (usize, Snapshot) {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
    let items: Vec<_> = ::trash::os_limited::list()
        .unwrap()
        .into_iter()
        .filter(|item| lower(&item.original_parent) == lower(dir))
        .collect();
    let count = items.len();
    ::trash::os_limited::restore_all(items).unwrap();
    (count, snapshot(path))
}

#[cfg(target_os = "macos")]
fn witness(_dir: &Path, path: &Path) -> (usize, Snapshot) {
    let there = PathBuf::from(std::env::var_os("HOME").unwrap())
        .join(".Trash")
        .join(path.file_name().unwrap());
    if fs::symlink_metadata(&there).is_err() {
        return (0, Snapshot::Missing);
    }
    fs::rename(&there, path).unwrap();
    (1, snapshot(path))
}

/// Makes one item, has `delete` trash it, and reports what can be seen.
fn observe(shape: Shape, delete: &dyn Fn(&Path)) -> Option<Observed> {
    let (_temp, dir) = folder();
    let path = make(&dir, shape)?;
    let before = snapshot(&path);
    delete(&path);
    let left_its_folder = snapshot(&path) == Snapshot::Missing;
    let link_target_kept = match shape {
        Shape::Link => fs::read(dir.join("target")).is_ok_and(|bytes| bytes == b"kept"),
        _ => true,
    };
    let (in_trash, content) = witness(&dir, &path);
    assert_eq!(
        content, before,
        "{shape:?}: the trash does not hold what was there"
    );
    Some(Observed {
        left_its_folder,
        link_target_kept,
        in_trash,
    })
}

const DELETED_NOT_DESTROYED: Observed = Observed {
    left_its_folder: true,
    link_target_kept: true,
    in_trash: 1,
};

#[test]
fn both_put_the_same_thing_in_the_trash() {
    for shape in [Shape::File, Shape::Folder, Shape::Unicode, Shape::Link] {
        let theirs = observe(shape, &|p| library_delete(p).unwrap());
        let ours = observe(shape, &|p| {
            move_to_trash(p).unwrap();
        });
        assert_eq!(ours, theirs, "{shape:?}");
        if let Some(ours) = ours {
            assert_eq!(ours, DELETED_NOT_DESTROYED, "{shape:?}");
        }
    }
}

/// The `\\?\C:\` form is what `canonicalize` gives, and a host passes it on as it is.
#[cfg(windows)]
#[test]
fn a_verbatim_path_goes_to_the_bin_as_with_the_library() {
    let verbatim = |p: &Path| {
        let full = fs::canonicalize(p).unwrap();
        assert!(full.to_string_lossy().starts_with(r"\\?\"));
        full
    };
    for shape in [Shape::File, Shape::Folder] {
        let theirs = observe(shape, &|p| library_delete(&verbatim(p)).unwrap());
        let ours = observe(shape, &|p| {
            move_to_trash(&verbatim(p)).unwrap();
        });
        assert_eq!(ours, theirs, "{shape:?}");
        assert_eq!(ours, Some(DELETED_NOT_DESTROYED), "{shape:?}");
    }
}

#[test]
fn what_we_trash_we_find_and_restore() {
    for shape in [Shape::File, Shape::Folder, Shape::Unicode] {
        let (_temp, dir) = folder();
        let path = make(&dir, shape).unwrap();
        let before = snapshot(&path);
        let identity = move_to_trash(&path).unwrap();
        assert!(lookup(&identity).unwrap().is_some(), "{shape:?}");
        assert_eq!(restore(&identity).unwrap(), path, "{shape:?}");
        assert_eq!(snapshot(&path), before, "{shape:?}");
    }
}

#[test]
fn a_missing_item_is_an_error_for_both() {
    let (_temp, dir) = folder();
    let absent = dir.join("absent");
    assert!(library_delete(&absent).is_err());
    assert!(move_to_trash(&absent).is_err());
}
