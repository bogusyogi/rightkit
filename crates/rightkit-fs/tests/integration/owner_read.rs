//! The checked reads of a file this user owns: `verify_owner_only` for one nobody else may reach,
//! `open_read_owned` for one others may read and nobody else may change.
#![cfg(feature = "fs")]

#[cfg(unix)]
mod unix {
    use rightkit_fs::private::{is_owner_only_strict, open_read_owned, verify_owner_only};
    use rightkit_fs::FsError;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_private_file_verifies_and_a_broad_one_is_too_permissive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        std::fs::write(&path, b"x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        verify_owner_only(&path).unwrap();
        assert!(is_owner_only_strict(&path).unwrap());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(matches!(
            verify_owner_only(&path),
            Err(FsError::TooPermissive(_))
        ));
        assert!(!is_owner_only_strict(&path).unwrap());
    }

    #[test]
    fn a_symlink_is_never_followed_by_the_verify() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("t");
        std::fs::write(&target, b"x").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = dir.path().join("l");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(matches!(verify_owner_only(&link), Err(FsError::Symlink(_))));
    }

    #[test]
    fn a_missing_path_is_an_io_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(verify_owner_only(&dir.path().join("absent"))
            .unwrap_err()
            .is_not_found());
    }

    #[test]
    fn a_file_others_can_read_opens_as_owned_and_one_they_can_write_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        std::fs::write(&path, b"x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            verify_owner_only(&path),
            Err(FsError::TooPermissive(_))
        ));
        let mut read = String::new();
        std::io::Read::read_to_string(&mut open_read_owned(&path).unwrap(), &mut read).unwrap();
        assert_eq!(read, "x");
        for mode in [0o664, 0o646] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            assert!(matches!(
                open_read_owned(&path),
                Err(FsError::TooPermissive(_))
            ));
        }
        let link = dir.path().join("l");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(matches!(open_read_owned(&link), Err(FsError::Symlink(_))));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::hard_link(&path, dir.path().join("second-name")).unwrap();
        assert!(matches!(
            open_read_owned(&path),
            Err(FsError::HardLinked(_))
        ));
    }
}

#[cfg(windows)]
mod windows {
    use rightkit_fs::private::{open_read_owned, verify_owner_only};
    use rightkit_fs::FsError;

    fn grant(path: &std::path::Path, rule: &str) {
        let status = std::process::Command::new("icacls")
            .arg(path)
            .args(["/grant", rule])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "icacls could not grant {rule}");
    }

    /// A profile that sandbox accounts may read gives its files an `allow` read-and-run ACE for them.
    /// Such a file is not private, but nobody else can change it: it opens as owned. One more right
    /// for the other principal (write, modify, or a change of the DACL) refuses it.
    #[test]
    fn a_file_others_can_read_opens_as_owned_and_one_they_can_change_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("origin");
        std::fs::write(&file, b"0123").unwrap();
        grant(&file, "*S-1-5-32-545:(RX)");
        assert!(matches!(
            verify_owner_only(&file),
            Err(FsError::TooPermissive(_))
        ));
        let mut read = String::new();
        std::io::Read::read_to_string(&mut open_read_owned(&file).unwrap(), &mut read).unwrap();
        assert_eq!(read, "0123");
        let twice = dir.path().join("twice");
        std::fs::write(&twice, b"x").unwrap();
        std::fs::hard_link(&twice, dir.path().join("second-name")).unwrap();
        assert!(matches!(
            open_read_owned(&twice),
            Err(FsError::HardLinked(_))
        ));
        for rule in ["*S-1-5-32-545:(W)", "*S-1-5-32-545:(M)", "*S-1-1-0:(WDAC)"] {
            let other = dir.path().join("changed");
            std::fs::write(&other, b"x").unwrap();
            grant(&other, rule);
            assert!(
                matches!(open_read_owned(&other), Err(FsError::TooPermissive(_))),
                "{rule}"
            );
            std::fs::remove_file(&other).unwrap();
        }
    }
}
