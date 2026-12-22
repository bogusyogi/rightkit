//! Runtime controls (rightkit#2412): each has a typed request and a parsed answer.
#![cfg(feature = "claude")]

use rightkit_agents::claude::{
    interrupt_cancel_queued_frame, parse_session_reply, session_control_frame, RewindOutcome,
    SessionControl, SessionReply,
};
use serde_json::{json, Value};

fn request(control: &SessionControl) -> Value {
    let frame = session_control_frame("r-1", control).unwrap();
    serde_json::from_str::<Value>(&frame).unwrap()["request"].clone()
}

#[test]
fn a_rewind_is_asked_and_answered() {
    let rewind = SessionControl::RewindFiles {
        user_message_id: "u1".into(),
        dry_run: true,
    };
    assert_eq!(
        request(&rewind),
        json!({"subtype": "rewind_files", "user_message_id": "u1", "dry_run": true})
    );
    let reply = parse_session_reply(
        &rewind,
        &json!({"canRewind": true, "filesChanged": ["a.rs"], "insertions": 2}),
    )
    .unwrap();
    assert_eq!(
        reply,
        SessionReply::Rewind(RewindOutcome {
            can_rewind: true,
            error: None,
            files_changed: vec!["a.rs".into()],
            insertions: Some(2),
            deletions: None,
        })
    );
    assert!(parse_session_reply(&rewind, &json!({})).is_err());
}

#[test]
fn tasks_and_the_queue_are_controlled() {
    let stop = SessionControl::StopTask {
        task_id: "t1".into(),
    };
    assert_eq!(
        request(&stop),
        json!({"subtype": "stop_task", "task_id": "t1"})
    );
    let cancel = SessionControl::CancelQueuedMessage {
        message_uuid: "m1".into(),
    };
    assert_eq!(
        request(&cancel),
        json!({"subtype": "cancel_async_message", "message_uuid": "m1"})
    );
    assert_eq!(
        parse_session_reply(&cancel, &json!({"cancelled": false})).unwrap(),
        SessionReply::Cancelled(false)
    );
    let interrupt: Value = serde_json::from_str(&interrupt_cancel_queued_frame("r-2")).unwrap();
    assert_eq!(
        interrupt["request"],
        json!({"subtype": "interrupt", "cancel_queued": true})
    );
    let empty = SessionControl::RenameSession { title: " ".into() };
    assert!(session_control_frame("r-3", &empty).is_err());
}
