use super::*;

fn session(id: &str, kind: &str) -> LocalSession {
    LocalSession {
        id: id.to_string(),
        kind: kind.to_string(),
        name: format!("{kind} chat"),
        cwd: String::new(),
        status: String::new(),
        updated_ms: None,
        liveness: "live".to_string(),
        pid: None,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
        raw: serde_json::Value::Null,
    }
}

fn caller(id: &str, detected: bool) -> Caller {
    Caller {
        id: id.to_string(),
        name: "chat".to_string(),
        reply_socket: None,
        detected,
    }
}

/// A store in a folder that does not exist: a read that reached it would find nothing.
fn nowhere() -> Store {
    Store::new(&std::env::temp_dir().join("from-chat-tests-never-created"))
}

#[test]
fn the_harness_comes_from_the_roster_given() {
    let sessions = [session("a-1", "claude"), session("m-2", "muse")];
    assert_eq!(harness_in(&sessions, "m-2"), "muse");
    assert_eq!(harness_in(&sessions, "a-1"), "claude");
    assert_eq!(harness_in(&sessions, "gone"), "");
}

#[test]
fn a_send_reads_the_sender_from_the_roster_it_already_has() {
    let me = Identity {
        alias: "here".to_string(),
    };
    let sessions = [session("m-2", "muse")];
    let chat = caller("m-2", false);
    let read = FromChat::read(&nowhere(), &me, &chat, Some(&sessions[..]));
    assert_eq!(read.harness, "muse");
    assert!(
        read.stamp.is_none(),
        "an unproven chat carries no user words"
    );
}

#[test]
fn a_terminal_has_no_harness_and_no_stamp() {
    let me = Identity {
        alias: "here".to_string(),
    };
    let sessions = [session(CLI_CALLER_ID, "claude")];
    let terminal = caller(CLI_CALLER_ID, false);
    let read = FromChat::read(&nowhere(), &me, &terminal, Some(&sessions[..]));
    assert_eq!(read.harness, "");
    assert!(read.stamp.is_none());
}
