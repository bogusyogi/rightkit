//! Effort and thinking budget (rightkit#2408): set at launch, changed mid-session, and the
//! levels each model supports read back.
#![cfg(feature = "claude")]

use rightkit_agents::claude::{
    build_args_with, parse_initialize_response, session_control_frame, ClaudeExtras, ClaudeOptions,
    SessionControl, StreamParser,
};
use rightkit_agents::AgentEvent;
use serde_json::{json, Value};

fn request(control: &SessionControl) -> Value {
    let frame = session_control_frame("r-1", control).unwrap();
    serde_json::from_str::<Value>(&frame).unwrap()["request"].clone()
}

#[test]
fn launch_flags_carry_effort_and_thinking() {
    let mut extras = ClaudeExtras {
        effort: Some("high".into()),
        max_thinking_tokens: Some(8000),
        thinking_display: Some("summarized".into()),
        ..ClaudeExtras::default()
    };
    let args = build_args_with(&ClaudeOptions::default(), &extras)
        .unwrap()
        .join(" ");
    assert!(args.contains("--effort high"));
    assert!(args.contains("--max-thinking-tokens 8000"));
    assert!(args.contains("--thinking-display summarized"));

    extras.effort = Some("huge".into());
    assert!(build_args_with(&ClaudeOptions::default(), &extras).is_err());
}

#[test]
fn both_change_while_the_session_runs() {
    let effort = SessionControl::SetEffort {
        level: Some("max".into()),
    };
    assert_eq!(
        request(&effort),
        json!({"subtype": "apply_flag_settings", "settings": {"effortLevel": "max"}})
    );
    let thinking = SessionControl::SetThinking {
        max_tokens: None,
        display: Some("omitted".into()),
    };
    assert_eq!(
        request(&thinking),
        json!({
            "subtype": "set_max_thinking_tokens",
            "max_thinking_tokens": null,
            "thinking_display": "omitted"
        })
    );
    let refused = SessionControl::SetEffort {
        level: Some("huge".into()),
    };
    assert!(session_control_frame("r-2", &refused).is_err());
}

#[test]
fn the_host_learns_the_running_and_supported_levels() {
    let answer = parse_initialize_response(&json!({"models": [
        {"value": "opus", "supportsEffort": true, "supportedEffortLevels": ["low", "high"]},
        {"value": "haiku"}
    ]}));
    assert_eq!(answer.model_efforts.len(), 2);
    assert_eq!(answer.model_efforts[0].model, "opus");
    assert_eq!(answer.model_efforts[0].supports_effort, Some(true));
    assert_eq!(answer.model_efforts[0].supported_levels, ["low", "high"]);
    assert_eq!(answer.model_efforts[1].supports_effort, None);

    let line = json!({"type": "system", "subtype": "init", "session_id": "s-1", "effort": "high"});
    let events = StreamParser::new().parse_line(&line.to_string()).unwrap();
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::SessionInit(init) if init.effort.as_deref() == Some("high")
    )));
}
