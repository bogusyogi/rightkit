//! Hooks as host callbacks (rightkit#2415): registered in `initialize`, received as
//! `hook_callback` and answered by the host.
#![cfg(feature = "claude")]

use rightkit_agents::claude::{
    hook_reply_frame, hooks_value, initialize_frame, parse_hook_callback, HookMatcher,
};
use serde_json::{json, Value};

fn hook(event: &str, matcher: Option<&str>, callback_id: &str) -> HookMatcher {
    HookMatcher {
        event: event.into(),
        matcher: matcher.map(str::to_string),
        callback_id: callback_id.into(),
        timeout_secs: None,
    }
}

#[test]
fn a_hook_is_registered_received_and_answered() {
    let hooks = hooks_value(&[
        hook("PreToolUse", Some("Bash"), "guard"),
        hook("PreToolUse", None, "audit"),
        hook("Stop", None, "stop"),
    ])
    .unwrap();
    let frame: Value = serde_json::from_str(&initialize_frame("r-1", Some(&hooks))).unwrap();
    assert_eq!(
        frame["request"]["hooks"],
        json!({
            "PreToolUse": [
                {"matcher": "Bash", "hookCallbackIds": ["guard"]},
                {"hookCallbackIds": ["audit"]}
            ],
            "Stop": [{"hookCallbackIds": ["stop"]}]
        })
    );

    let callback = parse_hook_callback(&json!({
        "type": "control_request",
        "request_id": "cli-7",
        "request": {
            "subtype": "hook_callback",
            "callback_id": "guard",
            "tool_use_id": "toolu_1",
            "input": {"hook_event_name": "PreToolUse"}
        }
    }))
    .unwrap();
    assert_eq!(callback.callback_id, "guard");
    assert_eq!(callback.tool_use_id.as_deref(), Some("toolu_1"));
    assert_eq!(callback.input["hook_event_name"], "PreToolUse");

    let reply = hook_reply_frame(&callback.request_id, &json!({"continue": true})).unwrap();
    let reply: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["type"], "control_response");
    assert_eq!(reply["response"]["request_id"], "cli-7");
    assert_eq!(reply["response"]["response"], json!({"continue": true}));
}

#[test]
fn a_hook_answer_cannot_open_a_refused_permission_mode() {
    let output = json!({"hookSpecificOutput": {
        "hookEventName": "PermissionRequest",
        "decision": {"behavior": "allow", "updatedPermissions": [
            {"type": "setMode", "mode": "bypassPermissions", "destination": "session"}
        ]}
    }});
    assert!(hook_reply_frame("cli-8", &output).is_err());
    assert!(hook_reply_frame("cli-8", &json!("allow")).is_err());
}
