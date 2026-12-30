//! Listing Muse chats reads the session index only when the index changed: the hub lists every
//! few seconds, and a full read is a table scan.

use std::process::Command;

use rightkit_chat_bridge_core::chat::muse;
use rightkit_db::rusqlite::Connection;

const CHILD: &str = "RK_MUSE_DATA";

/// Runs in a process of its own, where the data folder is set from the start.
#[test]
fn child_listing() {
    let Some(data) = std::env::var_os(CHILD) else {
        return;
    };
    let index = std::path::Path::new(&data).join("muse/session-index.db");
    std::fs::create_dir_all(index.parent().expect("folder")).expect("data folder");
    let db = Connection::open(&index).expect("index");
    db.execute_batch(
        "CREATE TABLE sessions(session_id TEXT, session_name TEXT, title TEXT, workspace_root TEXT,
         updated_at_us INTEGER, msp_kind TEXT);
         INSERT INTO sessions VALUES('s1','before','',  '/w', 1, 'root');",
    )
    .expect("a session");
    drop(db);
    let names = || -> Vec<String> {
        muse::list_from_index(10)
            .expect("listing")
            .into_iter()
            .map(|s| s.title)
            .collect()
    };
    assert_eq!(names(), ["before"]);

    // Change a row without changing the size or time of the file: only a second read sees it.
    let time = std::fs::metadata(&index)
        .expect("index")
        .modified()
        .expect("time");
    let mut bytes = std::fs::read(&index).expect("bytes");
    let at = bytes
        .windows(6)
        .position(|w| w == b"before")
        .expect("the row's text");
    bytes[at..at + 6].copy_from_slice(b"behind");
    std::fs::write(&index, bytes).expect("rewrite");
    std::fs::File::options()
        .write(true)
        .open(&index)
        .expect("open")
        .set_modified(time)
        .expect("keep the time");

    assert_eq!(names(), ["before"], "the unchanged index was read again");
}

#[test]
fn an_unchanged_muse_index_is_not_read_again() {
    let data = std::env::temp_dir().join(format!("rk-muse-reads-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let done = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "muse_reads::child_listing",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, &data)
        .env("HOME", &data)
        .env("XDG_DATA_HOME", &data)
        .output()
        .expect("run child");
    assert!(
        done.status.success(),
        "{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    let _ = std::fs::remove_dir_all(&data);
}
