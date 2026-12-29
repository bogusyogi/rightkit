
use super::*;

fn session(id: &str, name: &str, liveness: &str) -> chat::LocalSession {
    chat::LocalSession {
        id: id.to_string(),
        kind: "claude".to_string(),
        name: name.to_string(),
        cwd: String::new(),
        status: String::new(),
        updated_ms: None,
        liveness: liveness.to_string(),
        pid: None,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
        raw: Value::Null,
    }
}

fn terminal() -> Caller {
    Caller {
        id: chat::CLI_CALLER_ID.to_string(),
        name: "Pulse CLI".to_string(),
        reply_socket: None,
        detected: false,
    }
}

#[test]
fn as_chat_option_is_taken_before_the_literal_only() {
    let args: Vec<String> = [
        "rightpass",
        "hi",
        "--as-chat",
        "abc",
        "--",
        "--as-chat",
        "x",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let (rest, chat) = take_as_chat(args).expect("parses");
    assert_eq!(chat.as_deref(), Some("abc"));
    assert_eq!(rest, ["rightpass", "hi", "--", "--as-chat", "x"]);
}

#[test]
fn terminal_speaks_for_a_live_chat_but_unproven() {
    let sessions = [session("abc-123", "rightpass", "live")];
    let sender = as_chat_sender(&sessions, &terminal(), "rightpass").expect("allowed");
    assert_eq!(sender.id, "abc-123");
    assert!(!sender.detected);
}

#[test]
fn terminal_cannot_speak_for_a_chat_that_is_not_live() {
    let sessions = [session("abc-123", "rightpass", "stale")];
    let why = as_chat_sender(&sessions, &terminal(), "rightpass").expect_err("refused");
    assert!(why.contains("not live"));
}

#[test]
fn terminal_cannot_speak_for_an_unknown_chat() {
    let sessions = [session("abc-123", "rightpass", "live")];
    assert!(as_chat_sender(&sessions, &terminal(), "nobody").is_err());
}

#[test]
fn a_chat_cannot_speak_for_another_chat() {
    let sessions = [
        session("abc-123", "rightpass", "live"),
        session("def-456", "other", "live"),
    ];
    let inside = Caller {
        id: "def-456".to_string(),
        name: "other".to_string(),
        reply_socket: None,
        detected: true,
    };
    let why = as_chat_sender(&sessions, &inside, "rightpass").expect_err("refused");
    assert!(why.contains("cannot speak for"));
    assert!(
        as_chat_sender(&sessions, &inside, "other")
            .expect("own chat")
            .detected
    );
}
