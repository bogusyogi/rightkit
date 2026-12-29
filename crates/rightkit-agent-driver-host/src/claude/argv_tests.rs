
use super::*;

#[test]
fn argv_refuses_bypass_and_hostile_ids_before_interpolation() {
    let bypass = ClaudeOptions {
        permission_mode: Some("bypassPermissions".into()),
        ..ClaudeOptions::default()
    };
    assert!(build_args(&bypass).is_err());
    let hostile = ClaudeOptions {
        model: Some("--dangerously".into()),
        ..ClaudeOptions::default()
    };
    assert!(build_args(&hostile).is_err());
    let fork = ClaudeExtras {
        fork_session: true,
        ..ClaudeExtras::default()
    };
    assert!(build_args_with(&ClaudeOptions::default(), &fork).is_err());
}

#[test]
fn argv_emits_tool_lockdown_and_fallback_flags() {
    let options = ClaudeOptions {
        model: Some("opus".into()),
        ..ClaudeOptions::default()
    };
    let extras = ClaudeExtras {
        tools: Some(Vec::new()),
        no_chrome: true,
        fallback_model: Some("sonnet".into()),
        max_turns: Some(4),
        ..ClaudeExtras::default()
    };
    let args = build_args_with(&options, &extras).unwrap();
    let at = |flag: &str| args.iter().position(|arg| arg == flag).unwrap();
    assert_eq!(args[at("--tools") + 1], "");
    assert!(args.contains(&"--no-chrome".to_string()));
    assert_eq!(args[at("--fallback-model") + 1], "sonnet");
    assert_eq!(args[at("--max-turns") + 1], "4");
    let same = ClaudeOptions {
        model: Some("opus".into()),
        ..ClaudeOptions::default()
    };
    let same_extras = ClaudeExtras {
        fallback_model: Some("opus".into()),
        ..ClaudeExtras::default()
    };
    assert!(build_args_with(&same, &same_extras).is_err());
    // The original entry point never emits the extension flags.
    let plain = build_args(&options).unwrap();
    assert!(!plain.contains(&"--no-chrome".to_string()));
    assert!(!plain.contains(&"--fallback-model".to_string()));
}

#[test]
fn enable_permission_prompt_is_idempotent() {
    let mut args = vec!["--print".to_string()];
    enable_permission_prompt(&mut args);
    enable_permission_prompt(&mut args);
    assert_eq!(
        args.iter().filter(|arg| *arg == HOST_PROMPT_ARG.0).count(),
        1
    );
    assert_eq!(args.last().map(String::as_str), Some(HOST_PROMPT_ARG.1));
}

#[test]
fn fail_closed_refuses_required_kinds_and_keeps_telemetry() {
    let mut strict = StreamParser::with_policy(UnknownPolicy::FailClosed);
    let refused = strict.parse_line(r#"{"type":"future_kind"}"#).unwrap_err();
    assert_eq!(refused.unknown_required_method(), Some("future_kind"));
    assert!(strict
        .parse_line(r#"{"type":"system","subtype":"task_progress"}"#)
        .is_ok());
    assert!(strict
        .parse_line(r#"{"type":"system","subtype":"permission_request"}"#)
        .is_err());
    assert!(strict
        .parse_line(r#"{"type":"system","subtype":"quiet","tool_use_id":"t1"}"#)
        .is_err());
    let mut lenient = StreamParser::new();
    assert!(lenient.parse_line(r#"{"type":"future_kind"}"#).is_ok());
}

#[test]
fn stream_parser_emits_lossless_tool_result_and_result_detail() {
    let mut parser = StreamParser::new();
    let events = parser
            .parse_line(r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]}]}}"#)
            .unwrap();
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::ToolResultContent { content, .. } if content == "a\nb"
    )));
    let events = parser
            .parse_line(r#"{"type":"result","subtype":"error_max_turns","is_error":true,"errors":["too many"],"modelUsage":{"m":{"inputTokens":3}}}"#)
            .unwrap();
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::ResultDetail(summary) if summary.failure_message.as_deref() == Some("too many")
            && summary.model_usage["m"].input == 3
    )));
}
