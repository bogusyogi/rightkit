    use super::*;

    #[test]
    fn a_grant_another_process_holds_survives_this_one() {
        let dir = tempfile::tempdir().unwrap();
        let sid_text = "S-1-15-2-1430990006-1-2-3-4-5-6";
        let sid = sid_from_string(sid_text).unwrap();
        let key = lease_key(sid_text, dir.path());
        let lease = || GrantLease::acquire(sid, sid_text, dir.path(), true).unwrap();
        let reads = || path_dacl_grants(dir.path(), sid, FILE_GENERIC_READ);

        // A mark is all another process shows of its lease.
        let writer = GrantMark::hold(&key, true).unwrap();
        drop(lease());
        assert!(path_has_write_grant(dir.path(), sid));
        drop(writer);

        let reader = GrantMark::hold(&key, false).unwrap();
        drop(lease());
        assert!(reads() && !path_has_write_grant(dir.path(), sid));
        drop(reader);

        drop(lease());
        assert!(!reads());
        // SAFETY: sid came from ConvertStringSidToSidW; freed once.
        unsafe { LocalFree(sid.0) };
    }
    #[test]
    fn a_held_change_lock_blocks_only_its_own_folder_and_not_forever() {
        let held = GrantLock::take("c:/rightkit-lock-one").unwrap();
        // A mutex belongs to a thread, so the second taker is another one.
        std::thread::spawn(|| {
            assert!(GrantLock::take_within("c:/rightkit-lock-two", 0).is_ok());
            let refused = GrantLock::take_within("c:/rightkit-lock-one", 50)
                .map(drop)
                .unwrap_err();
            assert_eq!(refused.kind(), std::io::ErrorKind::TimedOut);
        })
        .join()
        .unwrap();
        drop(held);
    }
    use windows::Win32::Foundation::{
        ERROR_INVALID_NAME, ERROR_PATH_NOT_FOUND, E_ACCESSDENIED, E_INVALIDARG, E_UNEXPECTED,
    };

    #[test]
    fn confined_path_keeps_system_dirs_first_then_user_path_deduped() {
        let system32 = Path::new("C:\\Windows\\System32");
        let user = std::env::join_paths([
            "C:\\windows\\system32",
            "C:\\Program Files\\Git\\cmd",
            "D:\\tools",
            "C:\\Program Files\\Git\\cmd",
        ])
        .unwrap();
        let path = confined_path_from(system32, "C:\\Windows", Some(user));
        let parts: Vec<&str> = path.split(';').collect();
        assert_eq!(parts[0], "C:\\Windows\\System32");
        assert_eq!(parts[1], "C:\\Windows");
        assert!(parts.contains(&"C:\\Program Files\\Git\\cmd"));
        assert!(parts.contains(&"D:\\tools"));
        assert_eq!(
            parts
                .iter()
                .filter(|d| d.eq_ignore_ascii_case("C:\\Windows\\System32"))
                .count(),
            1
        );
        assert_eq!(
            parts
                .iter()
                .filter(|d| **d == "C:\\Program Files\\Git\\cmd")
                .count(),
            1
        );
    }

    #[test]
    fn confined_path_without_user_path_still_has_system_dirs() {
        let path = confined_path_from(Path::new("C:\\Windows\\System32"), "C:\\Windows", None);
        assert!(path.starts_with("C:\\Windows\\System32;C:\\Windows;"));
    }

    #[test]
    fn create_error_classification_bounds_adoption() {
        assert_eq!(
            classify_create_error(HRESULT::from_win32(ERROR_ALREADY_EXISTS.0)),
            CreateDisposition::Adopt
        );
        for code in [
            E_INVALIDARG,
            E_ACCESSDENIED,
            E_UNEXPECTED,
            HRESULT::from_win32(ERROR_PATH_NOT_FOUND.0),
            HRESULT::from_win32(ERROR_INVALID_NAME.0),
        ] {
            assert_eq!(
                classify_create_error(code),
                CreateDisposition::RetryOrFail,
                "non-exists creation error must never adopt: {code:?}"
            );
        }
    }
