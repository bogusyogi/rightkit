
use super::*;

fn strict(line: &str) -> Result<Vec<AgentEvent>, ParseError> {
    StreamParser::with_policy(UnknownPolicy::FailClosed).parse_line(line)
}

#[test]
fn withdrawn_approval_is_ignored() {
    let line = r#"{"type":"control_cancel_request","request_id":"req_1"}"#;
    assert_eq!(strict(line), Ok(Vec::new()));
}

#[test]
fn keep_alive_produces_no_event() {
    assert_eq!(strict(r#"{"type":"keep_alive"}"#), Ok(Vec::new()));
}

#[test]
fn telemetry_with_a_tool_id_passes() {
    for subtype in ["task_started", "task_progress", "informational"] {
        let line = format!(
            r#"{{"type":"system","subtype":"{subtype}","tool_use_id":"toolu_1","session_id":"s1","uuid":"u1"}}"#
        );
        assert!(strict(&line).is_ok(), "{subtype}");
    }
    let other = r#"{"type":"system","subtype":"quiet","tool_use_id":"toolu_1","session_id":"s1"}"#;
    assert!(strict(other).is_err());
}

#[test]
fn aborted_terminal_reason_marks_the_turn_interrupted() {
    for reason in ["aborted_streaming", "aborted_tools"] {
        let summary = parse_result_summary(&json!({
            "type": "result", "subtype": "error_during_execution", "is_error": true,
            "terminal_reason": reason
        }));
        assert!(summary.interrupted, "{reason}");
    }
    let completed = parse_result_summary(&json!({
        "type": "result", "subtype": "success", "terminal_reason": "completed"
    }));
    assert!(!completed.interrupted);
}

#[test]
fn effort_and_thinking_budget_reach_argv_and_control_frame() {
    let options = ClaudeOptions::default();
    let mut extras = ClaudeExtras {
        effort: Some("high".into()),
        max_thinking_tokens: Some(8000),
        ..ClaudeExtras::default()
    };
    let args = build_args_with(&options, &extras).unwrap().join(" ");
    assert!(args.contains("--effort high --max-thinking-tokens 8000"));
    let plain = build_args(&options).unwrap().join(" ");
    assert!(!plain.contains("--effort") && !plain.contains("--max-thinking-tokens"));
    extras.effort = Some("huge".into());
    assert!(build_args_with(&options, &extras).is_err());
    extras.effort = None;
    extras.max_thinking_tokens = Some(0);
    assert!(build_args_with(&options, &extras).is_err());
    let frame: Value =
        serde_json::from_str(&set_max_thinking_tokens_frame("r1", Some(8000))).unwrap();
    assert_eq!(
        frame["request"],
        json!({"subtype": "set_max_thinking_tokens", "max_thinking_tokens": 8000})
    );
}

#[test]
fn init_carries_version_and_credential_source() {
    let line = r#"{"type":"system","subtype":"init","session_id":"s1","claude_code_version":"2.1.351","apiKeySource":"oauth"}"#;
    let events = strict(line).unwrap();
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::SessionInit(init)
            if init.claude_code_version.as_deref() == Some("2.1.351")
                && init.api_key_source.as_deref() == Some("oauth")
    )));
}

#[test]
fn setting_sources_continue_and_plugin_dirs_reach_argv() {
    let options = ClaudeOptions::default();
    let mut extras = ClaudeExtras {
        setting_sources: Some(vec!["user".into(), "project".into()]),
        continue_session: true,
        plugin_dirs: vec!["/plugins/a".into(), "/plugins/b".into()],
        ..ClaudeExtras::default()
    };
    let args = build_args_with(&options, &extras).unwrap().join(" ");
    assert!(args.contains("--continue"));
    assert!(args.contains("--setting-sources user,project"));
    assert!(args.contains("--plugin-dir /plugins/a --plugin-dir /plugins/b"));
    let plain = build_args(&options).unwrap().join(" ");
    for flag in ["--continue", "--setting-sources", "--plugin-dir"] {
        assert!(!plain.contains(flag), "{flag}");
    }
    let resumed = ClaudeOptions {
        resume_session_id: Some("s1".into()),
        ..ClaudeOptions::default()
    };
    assert!(build_args_with(&resumed, &extras).is_err());
    extras.plugin_dirs = vec!["-x".into()];
    assert!(build_args_with(&options, &extras).is_err());
    extras.plugin_dirs.clear();
    extras.setting_sources = Some(vec!["managed".into()]);
    assert!(build_args_with(&options, &extras).is_err());
}

#[test]
fn rate_limit_reads_the_overage_and_credit_fields() {
    let info = parse_rate_limit(&json!({
        "type": "rate_limit_event",
        "rate_limit_info": {
            "status": "rejected", "overageResetsAt": 1_700_000_000u64,
            "overageDisabledReason": "out_of_credits", "isUsingOverage": false,
            "overageInUse": false, "overageEnabled": true, "surpassedThreshold": 0.9,
            "limitScope": "group_pool", "canUserPurchaseCredits": true,
            "hasChargeableSavedPaymentMethod": false
        }
    }));
    assert_eq!(info.overage_resets_at, Some(1_700_000_000));
    assert_eq!(
        info.overage_disabled_reason.as_deref(),
        Some("out_of_credits")
    );
    assert_eq!(info.is_using_overage, Some(false));
    assert_eq!(info.overage_in_use, Some(false));
    assert_eq!(info.overage_enabled, Some(true));
    assert_eq!(info.surpassed_threshold, Some(0.9));
    assert_eq!(info.limit_scope.as_deref(), Some("group_pool"));
    assert_eq!(info.can_user_purchase_credits, Some(true));
    assert_eq!(info.has_chargeable_saved_payment_method, Some(false));
}

#[test]
fn withdrawn_pending_approval_is_reported_once() {
    let mut parser = StreamParser::with_policy(UnknownPolicy::FailClosed);
    let ask = r#"{"type":"control_request","request_id":"req_1","request":{"subtype":"can_use_tool","tool_name":"Edit","input":{}}}"#;
    let cancel = r#"{"type":"control_cancel_request","request_id":"req_1"}"#;
    parser.parse_line(ask).unwrap();
    assert_eq!(
        parser.parse_line(cancel),
        Ok(vec![AgentEvent::ApprovalWithdrawn {
            request_id: "req_1".into()
        }])
    );
    assert_eq!(parser.parse_line(cancel), Ok(Vec::new()));
}

#[test]
fn unhandled_control_requests_are_declined_or_errored() {
    let line =
        r#"{"type":"control_request","request_id":"r9","request":{"subtype":"hook_callback"}}"#;
    assert_eq!(
        strict(line),
        Ok(vec![AgentEvent::UnhandledControlRequest {
            request_id: "r9".into(),
            subtype: "hook_callback".into()
        }])
    );
    let reply: Value =
        serde_json::from_str(&unhandled_control_reply("r9", "hook_callback")).unwrap();
    assert_eq!(reply["response"]["subtype"], "error");
    assert_eq!(reply["response"]["request_id"], "r9");
    let reply: Value = serde_json::from_str(&unhandled_control_reply("r8", "elicitation")).unwrap();
    assert_eq!(reply["response"]["response"], json!({"action": "decline"}));
}

#[test]
fn a_failed_reply_states_its_reason_on_the_result() {
    let mut parser = StreamParser::new();
    parser
        .parse_line(r#"{"type":"assistant","error":"billing_error","message":{"content":[]}}"#)
        .unwrap();
    let events = parser
            .parse_line(r#"{"type":"result","subtype":"success","is_error":true,"stop_reason":"stop_sequence","terminal_reason":"api_error","api_error_status":402}"#)
            .unwrap();
    let AgentEvent::ResultDetail(summary) = &events[0] else {
        panic!("expected the result detail");
    };
    assert_eq!(summary.assistant_error, Some(AssistantError::BillingError));
    assert_eq!(summary.stop_reason.as_deref(), Some("stop_sequence"));
    assert_eq!(summary.terminal_reason.as_deref(), Some("api_error"));
    assert_eq!(summary.api_error_status, Some(402));
}

#[test]
fn thinking_and_tool_argument_deltas_are_events() {
    let thinking = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}}}"#;
    assert_eq!(
        strict(thinking),
        Ok(vec![AgentEvent::ThinkingDelta {
            index: Some(0),
            text: "hm".into()
        }])
    );
    let arguments = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"a\""}}}"#;
    assert_eq!(
        strict(arguments),
        Ok(vec![AgentEvent::ToolArgumentsDelta {
            index: Some(1),
            partial_json: "{\"a\"".into()
        }])
    );
}

#[test]
fn approval_carries_details_without_refused_modes() {
    let value = json!({"type": "control_request", "request_id": "r1", "request": {
        "subtype": "can_use_tool", "tool_name": "Bash", "input": {},
        "title": "Run?", "decision_reason": "rule",
        "permission_suggestions": [
            {"type": "setMode", "mode": "auto", "destination": "session"},
            {"type": "setMode", "mode": "bypassPermissions", "destination": "session"},
            {"type": "addRules", "rules": [], "behavior": "allow", "destination": "session"}
        ]
    }});
    let details = parse_can_use_tool(&value).unwrap().details;
    assert_eq!(details.title.as_deref(), Some("Run?"));
    assert_eq!(details.decision_reason.as_deref(), Some("rule"));
    assert_eq!(details.permission_suggestions.len(), 1);
    assert_eq!(details.permission_suggestions[0]["type"], "addRules");
}

#[test]
fn allow_with_updates_refuses_auto_and_bypass_modes() {
    for mode in ["auto", "bypassPermissions"] {
        let update = json!({"type": "setMode", "mode": mode, "destination": "session"});
        assert!(permission_allow_with_updates_frame("r", &json!({}), &[update]).is_err());
    }
    let rule = json!({"type": "addRules", "rules": [{"toolName": "Read"}], "behavior": "allow", "destination": "session"});
    let frame =
        permission_allow_with_updates_frame("r", &json!({}), std::slice::from_ref(&rule)).unwrap();
    let frame: Value = serde_json::from_str(&frame).unwrap();
    assert_eq!(
        frame["response"]["response"]["updatedPermissions"],
        json!([rule])
    );
    assert_eq!(
        permission_allow_with_updates_frame("r", &json!({}), &[]).unwrap(),
        permission_allow_frame("r", &json!({}))
    );
}

#[test]
fn user_content_frame_carries_blocks_and_limits_size() {
    let image = |data: String| UserContent::Image {
        media_type: "image/png".into(),
        data,
    };
    let content = [UserContent::Text("see".into()), image("aGk=".into())];
    let frame: Value =
        serde_json::from_str(&user_content_frame(&content, Some("u-1")).unwrap()).unwrap();
    assert_eq!(frame["uuid"], "u-1");
    assert_eq!(
        frame["message"]["content"][1],
        json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "aGk="}})
    );
    let large = image("A".repeat(MAX_ATTACHMENT_BYTES + 1));
    assert!(user_content_frame(&[large], None).is_err());
    assert!(!format!("{:?}", content).contains("aGk="));
}

#[test]
fn user_frames_carry_a_fresh_uuid() {
    let id = |frame: String| {
        let frame: Value = serde_json::from_str(&frame).unwrap();
        frame["uuid"].as_str().unwrap().to_string()
    };
    let content = [UserContent::Text("hi".into())];
    let minted = id(user_content_frame(&content, None).unwrap());
    assert_eq!(minted.len(), 36);
    assert_ne!(id(user_turn_frame("hi")), id(user_turn_frame("hi")));
}

#[test]
fn control_queries_frame_and_parse() {
    let query = ControlQuery::McpToggle {
        server_name: "gw".into(),
        enabled: false,
    };
    let frame: Value = serde_json::from_str(&control_query_frame("r", &query).unwrap()).unwrap();
    assert_eq!(
        frame["request"],
        json!({"subtype": "mcp_toggle", "serverName": "gw", "enabled": false})
    );
    let usage = ControlQuery::ContextUsage { detail: None };
    let answer = parse_control_answer(
        &usage,
        &json!({"totalTokens": 5, "maxTokens": 10, "percentage": 50, "model": "m",
                    "categories": [{"name": "messages", "tokens": 5}]}),
    )
    .unwrap();
    assert!(matches!(answer, ControlAnswer::ContextUsage(u) if u.total_tokens == 5));
    assert!(parse_control_answer(&usage, &json!({})).is_err());
}

#[test]
fn subagent_deltas_stay_out_of_the_main_stream() {
    let line = r#"{"type":"stream_event","parent_tool_use_id":"toolu_a","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{"}}}"#;
    assert_eq!(
        strict(line),
        Ok(vec![AgentEvent::SubagentStreamEvent {
            parent_tool_use_id: "toolu_a".into(),
            event: Box::new(AgentEvent::ToolArgumentsDelta {
                index: Some(1),
                partial_json: "{".into()
            })
        }])
    );
}

#[test]
fn a_permission_update_is_rebuilt_from_known_fields() {
    let update = json!({"type": "addRules", "behavior": "allow", "destination": "session",
            "mode": "bypassPermissions",
            "rules": [{"toolName": "Bash", "ruleContent": "ls", "extra": 1}]});
    assert_eq!(
        rebuild_permission_update(&update).unwrap(),
        json!({"type": "addRules", "behavior": "allow", "destination": "session",
                "rules": [{"toolName": "Bash", "ruleContent": "ls"}]})
    );
    let bad = json!({"type": "addRules", "behavior": "allow", "destination": "session",
            "rules": [{"toolName": "Bash", "ruleContent": {"any": true}}]});
    assert!(rebuild_permission_update(&bad).is_err());
}

#[test]
fn a_good_reply_clears_an_earlier_error() {
    let mut parser = StreamParser::new();
    for line in [
        r#"{"type":"assistant","error":"overloaded","message":{"content":[]}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"ok"}]}}"#,
    ] {
        parser.parse_line(line).unwrap();
    }
    let events = parser
        .parse_line(r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#)
        .unwrap();
    assert!(matches!(&events[0], AgentEvent::ResultDetail(s) if s.assistant_error.is_none()));
}
