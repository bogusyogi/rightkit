//! `Roots`: a set of approved folders.

use rightkit_fs::canonicalize_plain;
use rightkit_fs::contain::*;
use std::fs;
use std::path::{Path, PathBuf};

fn two_roots() -> (tempfile::TempDir, PathBuf, PathBuf, Roots) {
    let t = tempfile::tempdir().unwrap();
    let a = t.path().join("a");
    let b = t.path().join("b");
    fs::create_dir_all(a.join("sub")).unwrap();
    fs::create_dir_all(&b).unwrap();
    fs::write(a.join("sub/f.txt"), b"f").unwrap();
    fs::write(t.path().join("outside.txt"), b"o").unwrap();
    let roots = Roots::with_roots([&a, &b]).unwrap();
    (t, a, b, roots)
}

#[test]
fn empty_set_refuses_everything() {
    let t = tempfile::tempdir().unwrap();
    let roots = Roots::new();
    assert!(roots.is_empty());
    assert!(!roots.contains(t.path()));
    assert!(matches!(
        roots.resolve_confined(t.path()),
        Err(ContainError::Escapes)
    ));
}

#[test]
fn add_requires_an_absolute_existing_directory() {
    let t = tempfile::tempdir().unwrap();
    let mut roots = Roots::new();
    assert!(matches!(
        roots.add("relative"),
        Err(ContainError::NotAbsolute)
    ));
    assert!(matches!(
        roots.add(t.path().join("missing")),
        Err(ContainError::Io(_))
    ));
    fs::write(t.path().join("file"), b"x").unwrap();
    assert!(matches!(
        roots.add(t.path().join("file")),
        Err(ContainError::Io(_))
    ));
    roots.add(t.path()).unwrap();
    roots.add(t.path()).unwrap();
    assert_eq!(roots.roots().len(), 1);
}

#[test]
fn paths_under_any_root_resolve_and_others_escape() {
    let (t, a, b, roots) = two_roots();
    assert!(roots.contains(&a.join("sub/f.txt")));
    assert!(roots.contains(&b.join("new/tail.txt")));
    assert!(!roots.contains(&t.path().join("outside.txt")));
    assert!(!roots.contains(t.path()));
    assert_eq!(
        roots.resolve_confined(&a.join("sub/f.txt")).unwrap(),
        canonicalize_plain(a.join("sub/f.txt")).unwrap()
    );
    assert!(matches!(
        roots.resolve_confined(&t.path().join("outside.txt")),
        Err(ContainError::Escapes)
    ));
    // Strict needs the path to exist; lenient does not.
    assert!(matches!(
        roots.resolve_confined(&a.join("nope")),
        Err(ContainError::Io(_))
    ));
    assert!(roots
        .resolve_confined_lenient(&a.join("nope/deeper.txt"))
        .is_ok());
}

#[test]
fn relative_and_dot_dot_paths_are_refused() {
    let (_t, a, _b, roots) = two_roots();
    assert!(matches!(
        roots.resolve_confined(Path::new("sub/f.txt")),
        Err(ContainError::NotAbsolute)
    ));
    let sneaky = a.join("missing").join("..").join("..").join("outside.txt");
    assert!(roots.resolve_confined_lenient(&sneaky).is_err());
    assert!(!roots.contains(&sneaky));
}

#[test]
fn a_name_prefix_sibling_of_a_root_is_outside() {
    let (t, _a, _b, roots) = two_roots();
    fs::create_dir_all(t.path().join("a2")).unwrap();
    assert!(!roots.contains(&t.path().join("a2").join("x")));
}

#[cfg(unix)]
#[test]
fn a_link_out_escapes_and_a_link_within_is_followed() {
    let (t, a, _b, roots) = two_roots();
    std::os::unix::fs::symlink(t.path().join("outside.txt"), a.join("out")).unwrap();
    std::os::unix::fs::symlink(a.join("sub"), a.join("in")).unwrap();
    assert!(matches!(
        roots.resolve_confined(&a.join("out")),
        Err(ContainError::Escapes)
    ));
    assert!(roots.resolve_confined(&a.join("in/f.txt")).is_ok());
    std::os::unix::fs::symlink(t.path().join("gone"), a.join("dangling")).unwrap();
    assert!(roots.resolve_confined_lenient(&a.join("dangling")).is_err());
}
