//! Small parts of the shell that need no window.

mod pending_route {
    use rightkit_tauri_shell::pending_route::PendingRoute;

    #[test]
    fn a_route_waits_until_the_page_is_ready() {
        let route = PendingRoute::default();
        route.created(Some("first".into()));
        route.requested("second".into());
        assert_eq!(route.ready().as_deref(), Some("second"));
        route.requested("late".into());
        assert_eq!(route.ready(), None);
        route.gone();
        route.requested("again".into());
        assert_eq!(route.ready().as_deref(), Some("again"));
    }
}

mod key_slot {
    use rightkit_tauri_shell::key_slot::ensure_blocking;

    #[test]
    fn check_only_never_creates() {
        let created = std::cell::Cell::new(false);
        let answer = ensure_blocking(
            true,
            || Ok(None::<u8>),
            || {
                created.set(true);
                Ok(1)
            },
        );
        assert_eq!(answer, Ok(false));
        assert!(!created.get());
    }

    #[test]
    fn create_answers_true() {
        assert_eq!(
            ensure_blocking(false, || Ok(None::<u8>), || Ok(7)),
            Ok(true)
        );
    }
}

mod shortcut_routing {
    use std::sync::Mutex;

    use rightkit_tauri_shell::shortcut_routing::remove_legacy_files;

    static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
    fn log(event: &str, detail: &str) {
        LOG.lock().unwrap().push(format!("{event}:{detail}"));
    }

    #[test]
    fn legacy_files_removed_and_missing_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("a");
        std::fs::write(&present, b"x").unwrap();
        remove_legacy_files(
            [
                ("a".to_string(), present.clone()),
                ("b".to_string(), dir.path().join("b")),
            ],
            "removed",
            "err",
            log,
        );
        assert!(!present.exists());
        assert_eq!(*LOG.lock().unwrap(), vec!["removed:a".to_string()]);
    }
}
