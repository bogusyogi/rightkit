use super::*;
use crate::chat::store::{ReplyRoute, Store};

/// The receipt the sending chat on this computer has after the receiving chat's notice.
fn after_notice(status: &str, reason: &str) -> (String, String) {
    let root = std::env::temp_dir().join(format!("chat-notice-{}-{status}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a folder");
    let store = Store::at_chat_folder(&root.join("chat"));
    let route: ReplyRoute = serde_json::from_value(serde_json::json!({
        "msgId": "n-1", "fromDevice": computer_of(&store), "fromSession": "sender",
        "toSession": "s1", "createdMs": now_ms(),
    }))
    .expect("a route");
    store.save_reply_route(&route).expect("the route");
    from_chat_status(&store, "n-1", status, reason);
    store
        .receipts_after("sender", 0)
        .pop()
        .map(|update| (update.state, update.detail))
        .unwrap_or_default()
}

#[test]
fn a_hold_told_after_the_send_reaches_the_sender_with_what_to_do() {
    let (state, detail) = after_notice("held", "modes differ");
    assert_eq!(state, HELD);
    assert!(
        detail.contains("modes differ") && detail.contains("Approve"),
        "{detail}"
    );
}

#[test]
fn an_expired_hold_reaches_the_sender_as_refused_with_what_to_do() {
    let (state, detail) = after_notice("expired", "");
    assert_eq!(state, REFUSED);
    assert!(
        detail.contains("expired") && detail.contains("send again"),
        "{detail}"
    );
}
