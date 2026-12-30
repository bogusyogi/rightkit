//! Past breakages in handing a message to Claude.

use std::path::Path;

use rightkit_chat_bridge_core::chat::deliver_claude::{
    is_claude_code, wrap_content, MAX_WRAPPED_TEXT_BYTES,
};

/// Claude's bundled binary also runs as its search tools; such a process is not a chat.
#[test]
fn the_claude_binary_running_as_a_search_tool_is_not_a_chat() {
    let exe = Path::new("/opt/claude/bin/claude");
    let run = |argv0: &str| is_claude_code(Some(exe), &[argv0.into(), "-n".into()]);
    assert!(run("claude"), "the chat itself");
    for tool in ["ugrep", "rg", "bfs"] {
        assert!(!run(tool), "{tool} was counted as a chat");
    }
}

/// The sender of an oversized message must learn that nothing arrived.
#[test]
fn an_oversized_message_is_refused_as_not_delivered() {
    let text = "x".repeat(MAX_WRAPPED_TEXT_BYTES + 1);
    let refused = wrap_content("from", "session", "name", "", &text)
        .expect_err("an oversized message is refused")
        .to_string();
    assert!(refused.contains("not delivered"), "{refused}");
}
