use super::*;
use crate::chat::envelope::{body_marker, marked_body};
use crate::chat::store::{ReplyRoute, Store};

/// A store with one message `id` routed to chat `s1`, and that chat's transcript path.
fn routed(name: &str, id: &str) -> (Store, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("chat-pickup-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a folder");
    let store = Store::at_chat_folder(&root.join("chat"));
    let route: ReplyRoute = serde_json::from_value(serde_json::json!({
        "msgId": id, "fromDevice": "Desk", "fromSession": "sender",
        "toSession": "s1", "createdMs": now_ms(),
    }))
    .expect("a route");
    store.save_reply_route(&route).expect("the route");
    (store, root.join("transcript.jsonl"))
}

fn record(text: &str) -> String {
    format!("{}\n", serde_json::json!({"type": "user", "content": text}))
}

fn picked_up(store: &Store, transcript: &std::path::Path, id: &str) -> bool {
    picked_up_in_transcript(store, "s1", &transcript.to_string_lossy());
    store.record_path(PICKUP_DIR, id).is_file()
}

#[test]
fn a_header_or_a_wake_line_alone_is_not_the_message() {
    let (store, transcript) = routed("header", "m-1");
    let header = format!(
        "[chat from Claude chat \"A\"{}chat reply m-1]",
        body_marker("m-1")
    );
    std::fs::write(
        &transcript,
        record(&header) + &record("message from A; id m-1; if its text is missing, run x"),
    )
    .expect("a transcript");
    assert!(!picked_up(&store, &transcript, "m-1"));
}

#[test]
fn a_cut_body_is_not_the_message() {
    let (store, transcript) = routed("cut", "m-2");
    let whole = marked_body("m-2", "the whole body of the message");
    let cut = format!("[header]\n{whole}").replace("the whole body of the message", "the whole bo");
    std::fs::write(&transcript, record(&cut)).expect("a transcript");
    assert!(!picked_up(&store, &transcript, "m-2"));
}

#[test]
fn the_whole_body_under_heavy_tool_output_is_the_message() {
    let (store, transcript) = routed("heavy", "m-3");
    let message = format!("[header]\n{}", marked_body("m-3", "line one\nline \"two\""));
    let output = "x".repeat(TRANSCRIPT_TAIL as usize + 1);
    std::fs::write(&transcript, record(&message) + &record(&output)).expect("a transcript");
    assert!(picked_up(&store, &transcript, "m-3"));
}

/// The second look reads only what was written since the first one.
#[test]
fn a_body_written_after_a_first_look_is_found() {
    let (store, transcript) = routed("later", "m-4");
    let output = "y".repeat(TRANSCRIPT_TAIL as usize + 1);
    std::fs::write(&transcript, record("nothing yet")).expect("a transcript");
    assert!(!picked_up(&store, &transcript, "m-4"));
    let mut text = std::fs::read_to_string(&transcript).expect("read");
    text += &record(&format!("[header]\n{}", marked_body("m-4", "body")));
    text += &record(&output);
    std::fs::write(&transcript, text).expect("append");
    assert!(picked_up(&store, &transcript, "m-4"));
}
