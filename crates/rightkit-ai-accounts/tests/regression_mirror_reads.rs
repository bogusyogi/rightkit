//! The chat mirror runs on every change. A record whose size and modification time are as it last
//! saw them is not read again.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use rightkit_ai_accounts::sync;

fn uuid(n: u64) -> String {
    format!("{n:08x}-0000-4000-8000-{n:012x}")
}

/// Written a minute ago: a file changed this moment is never remembered.
fn put(file: &Path, id: &str, turns: u64, title: &str, at: SystemTime) {
    fs::write(
        file,
        format!(
            "{{\"sessionId\":\"local_{id}\",\"createdAt\":100,\"lastActivityAt\":500,\"completedTurns\":{turns},\"isArchived\":false,\"title\":\"{title}\"}}"
        ),
    )
    .expect("record");
    fs::File::options()
        .write(true)
        .open(file)
        .expect("open")
        .set_modified(at)
        .expect("time");
}

#[test]
fn an_unchanged_record_is_not_read_again() {
    let base = std::env::temp_dir().join(format!("rk-mirror-reads-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("Claude");
    let registry = base.join("host").join("claude-accounts.json");
    let (a, b, org, id) = (uuid(0xa1), uuid(0xb2), uuid(1), uuid(0x21));
    let dir = |account: &str| root.join("claude-code-sessions").join(account).join(&org);
    fs::create_dir_all(dir(&a)).expect("a");
    fs::create_dir_all(dir(&b)).expect("b");
    fs::write(
        root.join("config.json"),
        format!("{{\"lastKnownAccountUuid\":\"{a}\"}}"),
    )
    .expect("config");
    let name = format!("local_{id}.json");
    let source = dir(&a).join(&name);
    let copy = dir(&b).join(&name);
    let before = SystemTime::now() - Duration::from_secs(60);
    put(&source, &id, 1, "first", before);
    sync::discover(&root, &registry, 10).expect("discover");
    sync::mirror(&root, &registry).expect("first mirror");
    let mirrored = fs::read(&copy).expect("copied");

    // Different text, same size and time: only a second read could tell.
    put(&source, &id, 9, "again", before);
    sync::mirror(&root, &registry).expect("second mirror");

    assert_eq!(
        String::from_utf8_lossy(&fs::read(&copy).expect("copy")),
        String::from_utf8_lossy(&mirrored),
        "the unchanged record was read again"
    );
    let _ = fs::remove_dir_all(&base);
}
