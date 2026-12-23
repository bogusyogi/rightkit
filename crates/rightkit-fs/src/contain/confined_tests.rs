#![cfg(feature = "fs")]

use super::*;
use std::fs;
use std::io::{Read, Write};

fn tree() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("root");
    fs::create_dir_all(root.join("sub/deeper")).unwrap();
    fs::write(root.join("sub/a.txt"), b"alpha").unwrap();
    fs::create_dir_all(t.path().join("outside")).unwrap();
    fs::write(t.path().join("outside/secret.txt"), b"secret").unwrap();
    (t, root)
}

fn read_all(mut f: fs::File) -> String {
    let mut s = String::new();
    f.read_to_string(&mut s).unwrap();
    s
}

#[test]
fn reads_a_file_under_the_root() {
    let (_t, root) = tree();
    let f = open_confined(&root, "sub/a.txt", &ConfinedOptions::read_only()).unwrap();
    assert_eq!(read_all(f), "alpha");
    let f = open_confined(&root, "./sub/./a.txt", &ConfinedOptions::read_only()).unwrap();
    assert_eq!(read_all(f), "alpha");
}

#[test]
fn invalid_relative_paths_are_refused_before_touching_the_disk() {
    let (_t, root) = tree();
    for rel in [
        "",
        ".",
        "../outside/secret.txt",
        "sub/../../outside/secret.txt",
        "/etc/passwd",
        "sub/a.txt\0",
    ] {
        let err = open_confined(&root, rel, &ConfinedOptions::read_only()).unwrap_err();
        assert!(
            matches!(err, ContainError::InvalidRelative),
            "{rel:?}: {err}"
        );
    }
}

#[test]
fn an_option_set_without_access_is_refused() {
    let (_t, root) = tree();
    let none = ConfinedOptions::default();
    assert!(matches!(
        open_confined(&root, "sub/a.txt", &none),
        Err(ContainError::Io(_))
    ));
    let create_read = ConfinedOptions::read_only().create(true);
    assert!(matches!(
        open_confined(&root, "sub/a.txt", &create_read),
        Err(ContainError::Io(_))
    ));
    let truncate_append = ConfinedOptions::default().append(true).truncate(true);
    assert!(matches!(
        open_confined(&root, "sub/a.txt", &truncate_append),
        Err(ContainError::Io(_))
    ));
    let share_write = ConfinedOptions::default().write(true).share_read_only(true);
    assert!(matches!(
        open_confined(&root, "sub/a.txt", &share_write),
        Err(ContainError::Io(_))
    ));
}

#[test]
fn creates_new_files_and_refuses_to_overwrite_with_create_new() {
    let (_t, root) = tree();
    let make = ConfinedOptions::default().write(true).create_new(true);
    let mut f = open_confined(&root, "sub/deeper/new.txt", &make).unwrap();
    f.write_all(b"fresh").unwrap();
    drop(f);
    assert_eq!(fs::read(root.join("sub/deeper/new.txt")).unwrap(), b"fresh");
    let again = open_confined(&root, "sub/deeper/new.txt", &make).unwrap_err();
    assert!(matches!(again, ContainError::Io(ref e) if e.kind() == io::ErrorKind::AlreadyExists));
}

#[test]
fn a_missing_parent_or_file_is_io_not_a_silent_create() {
    let (_t, root) = tree();
    let read = ConfinedOptions::read_only();
    assert!(matches!(
        open_confined(&root, "nope/a.txt", &read),
        Err(ContainError::Io(_))
    ));
    assert!(matches!(
        open_confined(&root, "sub/missing.txt", &read),
        Err(ContainError::Io(_))
    ));
    assert!(!root.join("sub/missing.txt").exists());
}

#[test]
fn a_directory_is_not_a_file() {
    let (_t, root) = tree();
    let err = open_confined(&root, "sub", &ConfinedOptions::read_only()).unwrap_err();
    assert!(
        matches!(err, ContainError::NotAFile | ContainError::Io(_)),
        "{err}"
    );
}

#[test]
fn a_hard_linked_file_is_refused_only_when_a_single_link_is_required() {
    let (t, root) = tree();
    // A hard link inside the root to a file outside it: the path looks inside, the bytes are not.
    fs::hard_link(t.path().join("outside/secret.txt"), root.join("sub/alias")).unwrap();
    let plain = ConfinedOptions::read_only();
    assert_eq!(
        read_all(open_confined(&root, "sub/alias", &plain).unwrap()),
        "secret"
    );
    let strict = ConfinedOptions::read_only().require_single_link(true);
    let err = open_confined(&root, "sub/alias", &strict).unwrap_err();
    assert!(matches!(err, ContainError::HardLinked), "{err}");
    assert_eq!(
        read_all(open_confined(&root, "sub/a.txt", &strict).unwrap()),
        "alpha"
    );
}

#[test]
fn a_refused_hard_link_is_never_truncated() {
    let (t, root) = tree();
    let outside = t.path().join("outside/secret.txt");
    fs::hard_link(&outside, root.join("sub/alias")).unwrap();
    let strict = ConfinedOptions::default()
        .write(true)
        .truncate(true)
        .require_single_link(true);
    let err = open_confined(&root, "sub/alias", &strict).unwrap_err();
    assert!(matches!(err, ContainError::HardLinked), "{err}");
    assert_eq!(fs::read(&outside).unwrap(), b"secret");
}

#[test]
fn a_refused_directory_or_non_file_is_never_truncated() {
    let (_t, root) = tree();
    let trunc = ConfinedOptions::default().write(true).truncate(true);
    assert!(open_confined(&root, "sub", &trunc).is_err());
    assert_eq!(fs::read(root.join("sub/a.txt")).unwrap(), b"alpha");
}

#[test]
fn truncation_applies_after_validation_when_the_open_is_accepted() {
    let (_t, root) = tree();
    let trunc = ConfinedOptions::default().write(true).truncate(true);
    let f = open_confined(&root, "sub/a.txt", &trunc).unwrap();
    drop(f);
    assert_eq!(fs::read(root.join("sub/a.txt")).unwrap(), b"");
}

#[test]
fn roots_open_picks_the_matching_root_and_refuses_the_rest() {
    let (t, root) = tree();
    let other = t.path().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("o.txt"), b"other").unwrap();
    let roots = Roots::with_roots([&root, &other]).unwrap();
    let read = ConfinedOptions::read_only();
    assert_eq!(
        read_all(roots.open_confined(&root.join("sub/a.txt"), &read).unwrap()),
        "alpha"
    );
    assert_eq!(
        read_all(roots.open_confined(&other.join("o.txt"), &read).unwrap()),
        "other"
    );
    let err = roots
        .open_confined(&t.path().join("outside/secret.txt"), &read)
        .unwrap_err();
    assert!(matches!(err, ContainError::Escapes), "{err}");
    let err = roots
        .open_confined(Path::new("sub/a.txt"), &read)
        .unwrap_err();
    assert!(matches!(err, ContainError::NotAbsolute), "{err}");
    let err = roots
        .open_confined(&root.join("sub").join(".."), &read)
        .unwrap_err();
    assert!(matches!(err, ContainError::InvalidRelative), "{err}");
    let err = roots
        .open_confined(&root.join("sub").join("a\0b"), &read)
        .unwrap_err();
    assert!(matches!(err, ContainError::InvalidRelative), "{err}");
}

#[test]
fn roots_open_can_create_in_an_existing_directory_of_a_root() {
    let (_t, root) = tree();
    let roots = Roots::with_roots([&root]).unwrap();
    let make = ConfinedOptions::default().write(true).create_new(true);
    let mut f = roots
        .open_confined(&root.join("sub/made.txt"), &make)
        .unwrap();
    f.write_all(b"made").unwrap();
    drop(f);
    assert_eq!(fs::read(root.join("sub/made.txt")).unwrap(), b"made");
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn a_leaf_symlink_is_refused_even_when_it_points_inside() {
        let (_t, root) = tree();
        symlink(root.join("sub/a.txt"), root.join("inside-link")).unwrap();
        let err = open_confined(&root, "inside-link", &ConfinedOptions::read_only()).unwrap_err();
        assert!(matches!(err, ContainError::Symlink), "{err}");
    }

    #[test]
    fn a_leaf_symlink_out_of_the_root_is_refused_and_never_followed() {
        let (t, root) = tree();
        symlink(t.path().join("outside/secret.txt"), root.join("out-link")).unwrap();
        let err = open_confined(&root, "out-link", &ConfinedOptions::read_only()).unwrap_err();
        assert!(matches!(err, ContainError::Symlink), "{err}");
    }

    #[test]
    fn a_directory_symlink_on_the_way_is_refused() {
        let (t, root) = tree();
        symlink(t.path().join("outside"), root.join("dir-link")).unwrap();
        let err =
            open_confined(&root, "dir-link/secret.txt", &ConfinedOptions::read_only()).unwrap_err();
        assert!(matches!(err, ContainError::Symlink), "{err}");
        symlink(root.join("sub"), root.join("sub-link")).unwrap();
        let err =
            open_confined(&root, "sub-link/a.txt", &ConfinedOptions::read_only()).unwrap_err();
        assert!(matches!(err, ContainError::Symlink), "{err}");
    }

    #[test]
    fn a_dangling_leaf_link_is_never_created_through() {
        let (t, root) = tree();
        let target = t.path().join("outside/new.txt");
        symlink(&target, root.join("dangling")).unwrap();
        let make = ConfinedOptions::default().write(true).create(true);
        let err = open_confined(&root, "dangling", &make).unwrap_err();
        assert!(matches!(err, ContainError::Symlink), "{err}");
        assert!(!target.exists(), "a file was created outside the root");
    }

    #[test]
    fn the_root_itself_may_be_reached_through_a_link() {
        let (t, root) = tree();
        let alias = t.path().join("alias");
        symlink(&root, &alias).unwrap();
        let f = open_confined(&alias, "sub/a.txt", &ConfinedOptions::read_only()).unwrap();
        assert_eq!(read_all(f), "alpha");
    }

    #[test]
    fn a_created_file_is_owner_only() {
        let (_t, root) = tree();
        let make = ConfinedOptions::default().write(true).create_new(true);
        open_confined(&root, "private.txt", &make).unwrap();
        let mode = fs::metadata(root.join("private.txt"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "mode {mode:o}");
    }

    #[test]
    fn a_fifo_is_refused_and_never_waited_on() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let (_t, root) = tree();
        let path = root.join("pipe");
        let c = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let err = open_confined(&root, "pipe", &ConfinedOptions::read_only()).unwrap_err();
        assert!(matches!(err, ContainError::NotAFile), "{err}");
        let write = ConfinedOptions::default().write(true);
        // No reader exists: a blocking open would hang, the non-blocking one fails or is refused.
        assert!(open_confined(&root, "pipe", &write).is_err());
    }

    #[test]
    fn roots_open_follows_links_in_parents_that_stay_inside_but_not_the_leaf() {
        let (t, root) = tree();
        let roots = Roots::with_roots([&root]).unwrap();
        symlink(root.join("sub"), root.join("sub-link")).unwrap();
        // A parent link that resolves inside the root is resolved before the open.
        let f = roots
            .open_confined(&root.join("sub-link/a.txt"), &ConfinedOptions::read_only())
            .unwrap();
        assert_eq!(read_all(f), "alpha");
        // A parent link that leaves the root is an escape.
        symlink(t.path().join("outside"), root.join("out-dir")).unwrap();
        let err = roots
            .open_confined(
                &root.join("out-dir/secret.txt"),
                &ConfinedOptions::read_only(),
            )
            .unwrap_err();
        assert!(matches!(err, ContainError::Escapes), "{err}");
        // A leaf link is never followed.
        symlink(root.join("sub/a.txt"), root.join("leaf")).unwrap();
        let err = roots
            .open_confined(&root.join("leaf"), &ConfinedOptions::read_only())
            .unwrap_err();
        assert!(matches!(err, ContainError::Symlink), "{err}");
    }

    #[test]
    fn a_root_replaced_after_approval_is_refused() {
        let (t, root) = tree();
        let roots = Roots::with_roots([&root]).unwrap();
        let read = ConfinedOptions::read_only();
        assert!(roots.open_confined(&root.join("sub/a.txt"), &read).is_ok());
        // Swap the approved directory for a different one at the same path.
        let moved = t.path().join("moved");
        fs::rename(&root, &moved).unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("sub/a.txt"), b"impostor").unwrap();
        let err = roots
            .open_confined(&root.join("sub/a.txt"), &read)
            .unwrap_err();
        assert!(matches!(err, ContainError::Escapes), "{err}");
    }
}

#[cfg(windows)]
mod windows {
    use super::*;

    #[test]
    fn case_differences_in_the_requested_path_open_the_same_file() {
        let (_t, root) = tree();
        let roots = Roots::with_roots([&root]).unwrap();
        let upper = PathBuf::from(
            root.join("SUB")
                .join("A.TXT")
                .to_string_lossy()
                .to_uppercase(),
        );
        let f = roots
            .open_confined(&upper, &ConfinedOptions::read_only())
            .unwrap();
        assert_eq!(read_all(f), "alpha");
    }

    #[test]
    fn a_reserved_device_name_is_refused_before_any_open() {
        let (_t, root) = tree();
        for rel in ["NUL", "sub/CON", "COM1.txt", "sub/a.txt:stream"] {
            let err = open_confined(&root, rel, &ConfinedOptions::read_only()).unwrap_err();
            assert!(matches!(err, ContainError::InvalidRelative), "{rel}: {err}");
        }
    }
}
