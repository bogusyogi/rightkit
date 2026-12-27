use rightkit_send::hub_client::{Hub, SendEnd};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn folder(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("send-follow-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&path).expect("a folder");
    path
}

fn publish(dir: &Path, mut state: Value) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock")
        .as_millis() as u64;
    state["running"] = json!(true);
    state["updatedAt"] = json!(now);
    let next = dir.join("next.json");
    std::fs::write(&next, state.to_string()).expect("a state");
    std::fs::rename(next, dir.join("share-state.json")).expect("published");
}

fn row(id: &str, state: &str) -> Value {
    json!({"id": id, "direction": "send", "peerFingerprint": "peer", "state": state})
}

fn follow_b(name: &str, first: Value, then: Value) -> Result<(), SendEnd> {
    let dir = folder(name);
    publish(&dir, first);
    let hub = Hub {
        state_dir: dir.clone(),
    };
    let end = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_secs(1));
            publish(&dir, then);
        });
        hub.follow(&json!({}), "request-b", "peer", "", |_| {})
    });
    std::fs::remove_dir_all(&dir).expect("removed");
    end
}

#[test]
fn another_send_to_the_same_device_does_not_answer_for_this_one() {
    let end = follow_b(
        "same-device",
        json!({"transfers": [row("a", "done")], "sendRequests": {"request-a": "a"}}),
        json!({"transfers": [row("a", "done"), row("b", "declined")],
               "sendRequests": {"request-a": "a", "request-b": "b"}}),
    );
    assert_eq!(end, Err(SendEnd::Declined));
}

#[test]
fn a_send_retried_on_another_route_is_followed_to_its_end() {
    let end = follow_b(
        "retried",
        json!({"transfers": [row("b", "failed")], "sendRequests": {"request-b": "b"}}),
        json!({"transfers": [row("b", "failed"), row("b2", "done")],
               "sendRequests": {"request-b": "b2"}}),
    );
    assert_eq!(end, Ok(()));
}

#[test]
fn a_hub_that_names_no_request_is_followed_by_device() {
    let end = follow_b(
        "unnamed",
        json!({"transfers": [row("b", "active")]}),
        json!({"transfers": [row("b", "done")]}),
    );
    assert_eq!(end, Ok(()));
}
