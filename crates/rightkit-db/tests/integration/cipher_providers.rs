//! SQLCipher built on LibTomCrypt and on the system crypto must read each other's files: an app can move from one to the other.
//! One program links only one of them, so each provider's file is checked in and every build opens both.
#![cfg(any(feature = "sqlcipher-libtomcrypt", feature = "sqlcipher-system"))]

use rightkit_db::rusqlite::Connection;
use rightkit_db::DbOptions;
use std::path::Path;

const KEY: &str = "bWFkZS11cC1maXh0dXJl";

fn provider(conn: &Connection) -> String {
    conn.query_row("PRAGMA cipher_provider", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn this_build_uses_the_provider_its_feature_names() {
    let dir = tempfile::tempdir().unwrap();
    let conn = DbOptions::new(dir.path().join("a.db"))
        .with_passphrase(KEY)
        .open_writer()
        .unwrap();
    assert_eq!(
        provider(&conn) == "libtomcrypt",
        cfg!(feature = "sqlcipher-libtomcrypt"),
        "{}",
        provider(&conn)
    );
}

#[test]
fn a_file_written_with_either_provider_opens() {
    for writer in ["libtomcrypt", "commoncrypto"] {
        let stored = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/{writer}.db"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("copy.db");
        std::fs::copy(&stored, &path).unwrap();
        assert!(!std::fs::read(&path)
            .unwrap()
            .starts_with(b"SQLite format 3"));

        let conn = DbOptions::new(&path)
            .with_passphrase(KEY)
            .open_writer()
            .unwrap_or_else(|error| panic!("{writer}: {error}"));
        let read = |conn: &Connection| -> String {
            conn.query_row("SELECT group_concat(body, ',') FROM note", [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        assert_eq!(read(&conn), writer);
        conn.execute("INSERT INTO note (body) VALUES ('added')", [])
            .unwrap();
        assert_eq!(read(&conn), format!("{writer},added"));
        drop(conn);

        let wrong = DbOptions::new(&path).with_passphrase("YW5vdGhlcg==");
        assert!(wrong.open_writer().is_err(), "{writer}");
    }
}

/// Writes this build's file into the folder `RIGHTKIT_DB_FIXTURE_OUT` names.
#[test]
#[ignore = "makes the checked-in files"]
fn write_the_checked_in_file() {
    let out = std::env::var_os("RIGHTKIT_DB_FIXTURE_OUT").expect("RIGHTKIT_DB_FIXTURE_OUT");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new.db");
    let conn = DbOptions::new(&path)
        .with_passphrase(KEY)
        .open_writer()
        .unwrap();
    let writer = provider(&conn);
    conn.execute_batch("CREATE TABLE note (body TEXT NOT NULL);")
        .unwrap();
    conn.execute("INSERT INTO note (body) VALUES (?1)", [&writer])
        .unwrap();
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    drop(conn);
    std::fs::copy(&path, Path::new(&out).join(format!("{writer}.db"))).unwrap();
}
