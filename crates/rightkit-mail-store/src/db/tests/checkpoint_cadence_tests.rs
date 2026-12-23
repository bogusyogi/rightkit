use super::*;

// The size-gated checkpoint is a no-op below its threshold and, above it, a
// PASSIVE checkpoint that never waits on an active reader. The gate reads the
// `-wal` sidecar's size on disk, so these use a file-backed database.

fn file_backed_conn(tag: &str) -> (Connection, std::path::PathBuf) {
    semantic::vec_ext::ensure_registered();
    let dir = std::env::temp_dir().join(format!(
        "mailright-checkpoint-cadence-test-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("db.sqlite");
    let conn = Connection::open(&db_path).expect("open file-backed db");
    conn.execute_batch("PRAGMA foreign_keys = ON;")
        .expect("enable fk");
    conn.execute_batch("PRAGMA journal_mode = WAL;")
        .expect("enable wal");
    migrate(&conn).expect("migrate");
    ensure_runtime_schema(&conn).expect("ensure runtime schema");
    (conn, db_path)
}

fn wal_len(db_path: &std::path::Path) -> u64 {
    let wal_path = format!("{}-wal", db_path.to_string_lossy());
    std::fs::metadata(wal_path).map(|m| m.len()).unwrap_or(0)
}

#[test]
fn below_threshold_checkpoint_is_a_no_op() {
    let (conn, db_path) = file_backed_conn("below-threshold");
    upsert_account(&conn, "a@x.com").unwrap();
    apply_messages(&conn, "a@x.com", &[msg("t1", &["INBOX"], true, 1)]).unwrap();

    let wal_before = wal_len(&db_path);
    assert!(wal_before > 0, "WAL should have grown from the write above");

    // A TRUNCATE checkpoint would shrink the WAL to about zero.
    let _ = rightkit_db::checkpoint_if_wal_larger_than(&conn, &db_path, u64::MAX);
    assert_eq!(
        wal_len(&db_path),
        wal_before,
        "checkpoint must not run below the threshold"
    );

    let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
}

#[test]
fn above_threshold_checkpoint_does_not_wait_on_an_active_reader() {
    let (conn, db_path) = file_backed_conn("above-threshold");
    upsert_account(&conn, "a@x.com").unwrap();
    apply_messages(&conn, "a@x.com", &[msg("t1", &["INBOX"], true, 1)]).unwrap();

    assert!(
        wal_len(&db_path) > 0,
        "WAL should have grown from the write above"
    );

    let reader = Connection::open(&db_path).expect("open reader");
    reader
        .execute_batch("PRAGMA busy_timeout=5000; BEGIN; SELECT count(*) FROM messages;")
        .expect("hold reader snapshot");
    apply_messages(&conn, "a@x.com", &[msg("t2", &["INBOX"], true, 2)]).unwrap();

    // A TRUNCATE checkpoint would wait out the 5 s busy timeout; PASSIVE returns.
    let started = std::time::Instant::now();
    let _ = rightkit_db::checkpoint_if_wal_larger_than(&conn, &db_path, 0);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "hot-loop checkpoint must not wait on readers"
    );
    reader.execute_batch("ROLLBACK;").unwrap();

    let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
}

#[test]
fn missing_wal_is_treated_as_below_threshold_and_never_panics() {
    let (conn, db_path) = file_backed_conn("missing-wal");
    let _ = rightkit_db::checkpoint_if_wal_larger_than(&conn, &db_path, 16 * 1024 * 1024);
    let _ = rightkit_db::checkpoint_if_wal_larger_than(&conn, std::path::Path::new(""), 0);

    let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
}
