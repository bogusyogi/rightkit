//! Engine topics are dotted, and Tauri refuses a dot in an event name: the relayed name must be one
//! Tauri accepts, or the page never hears the event.
#![cfg(feature = "resident-attach")]

use rightkit_tauri_shell::resident_attach::webview_event;

fn tauri_accepts(name: &str) -> bool {
    name.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '/' | ':' | '_'))
}

#[test]
fn every_engine_topic_is_a_valid_webview_event() {
    let topics = [
        "device.phone.request",
        "device.pair.changed",
        "assist.turn.delta",
        "inbox.item.added",
        "run_state.changed",
        "job/progress-update",
        "topic with spaces.and+signs",
    ];
    for topic in topics {
        let name = webview_event(topic);
        assert!(tauri_accepts(&name), "{topic} -> {name}");
    }
    assert_eq!(
        webview_event("device.phone.request"),
        "device:phone:request"
    );
}
