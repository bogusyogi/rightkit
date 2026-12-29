
use super::*;

#[test]
fn a_second_wake_claim_is_refused_while_the_first_is_fresh() {
    let dir = std::env::temp_dir().join(format!("wake-claim-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let marker = dir.join("thread-1.started");
    let _ = std::fs::remove_file(&marker);
    let now = now_secs();
    assert_eq!(claim_wake_marker(&marker, now), Some(true));
    assert_eq!(claim_wake_marker(&marker, now), Some(false));
    std::fs::write(&marker, b"").unwrap();
    assert_eq!(claim_wake_marker(&marker, now), Some(false));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_codex_home_is_read_with_no_lock_held_and_the_answer_kept() {
    let home = std::env::temp_dir().join(format!("chat-highest-db-{}", std::process::id()));
    std::fs::create_dir_all(&home).expect("a test folder");
    let db = home.join("state_7.sqlite");
    std::fs::write(&db, b"").expect("a test database file");
    let mut free_during_scan = false;
    let found = highest_db_in(&home, "state", |_, _| {
        // Retried: another test's lookup may hold it for a moment; held by this caller, it
        // would never be free.
        free_during_scan = (0..200).any(|_| {
            let free = KNOWN_DBS.try_lock().is_ok();
            if !free {
                std::thread::sleep(Duration::from_millis(5));
            }
            free
        });
        Some(db.clone())
    });
    assert!(
        free_during_scan,
        "the kept databases were locked across the read"
    );
    assert_eq!(found.as_deref(), Some(db.as_path()));
    // Kept: the home is not read again while the file exists.
    let kept = highest_db_in(&home, "state", |_, _| None);
    assert_eq!(kept.as_deref(), Some(db.as_path()));
    let _ = std::fs::remove_dir_all(&home);
}
