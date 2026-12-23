// Test bodies for StallGuardrail. Included from stall_guardrail.rs — imports
// are provided by the parent `mod stall_guardrail_tests { use super::*; .. }`.

fn tc(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: format!("call-{name}"),
        name: name.into(),
        arguments_json: args.to_string(),
    }
}

#[test]
fn identical_call_once_returns_allow() {
    let mut g = StallGuardrail::new();
    let call = tc("read_file", serde_json::json!({"path": "a.txt"}));
    assert_eq!(g.record_call(&call), StallSeverity::Allow);
}

#[test]
fn for_each_iteration_returns_expected_severity_signature_tier() {
    let mut g = StallGuardrail::new();
    let call = tc("shell", serde_json::json!({"command": "ls"}));
    let expectations = [
        StallSeverity::Allow,
        StallSeverity::Allow,
        StallSeverity::Allow,
        StallSeverity::Ask { count: 4 },
        StallSeverity::Ask { count: 5 },
        StallSeverity::Ask { count: 6 },
    ];
    for (i, expected) in expectations.iter().enumerate() {
        assert_eq!(
            g.record_call(&call),
            *expected,
            "iteration {i} should have produced the expected severity"
        );
    }
}

#[test]
fn varied_args_do_not_trigger_the_repeated_call_ask() {
    let mut g = StallGuardrail::new();

    for index in 0..6 {
        let call = tc(
            "shell",
            serde_json::json!({"command": format!("check-{index}")}),
        );
        assert_eq!(g.record_call(&call), StallSeverity::Allow);
    }
}

/// Only calls in a row count: another call in between restarts the run.
#[test]
fn interleaving_a_and_b_never_counts_as_a_repeat() {
    let mut g = StallGuardrail::new();
    let a = tc("tool_a", serde_json::json!({"path": "a.txt"}));
    let b = tc("tool_b", serde_json::json!({"path": "b.txt"}));

    for _ in 0..6 {
        assert_eq!(g.record_call(&a), StallSeverity::Allow);
        assert_eq!(g.record_call(&b), StallSeverity::Allow);
    }
    assert_eq!(g.run_length(), 1);
}

#[test]
fn reset_clears_the_run() {
    let mut g = StallGuardrail::new();
    let call = tc("read_file", serde_json::json!({"path": "a.txt"}));
    for _ in 0..5 {
        let _ = g.record_call(&call);
    }
    g.reset();
    assert_eq!(g.record_call(&call), StallSeverity::Allow);
}

#[test]
fn normalize_args_hash_ignores_object_key_order() {
    let a = r#"{"path":"a.txt","limit":10}"#;
    let b = r#"{"limit":10,"path":"a.txt"}"#;
    assert_eq!(
        normalize_args_hash(a),
        normalize_args_hash(b),
        "two argument JSONs differing only by key order must share a hash"
    );
}

#[test]
fn normalize_args_hash_distinguishes_arg_values() {
    let a = r#"{"path":"a.txt"}"#;
    let b = r#"{"path":"b.txt"}"#;
    assert_ne!(
        normalize_args_hash(a),
        normalize_args_hash(b),
        "different argument values must produce different hashes"
    );
}

#[test]
fn normalize_args_hash_falls_back_to_raw_string_for_invalid_json() {
    let s = "not valid json";
    assert_eq!(normalize_args_hash(s), normalize_args_hash(s));
    assert_ne!(normalize_args_hash(s), normalize_args_hash("also not json"));
}

#[test]
fn repeated_call_with_changing_results_is_progress() {
    let mut g = StallGuardrail::new();
    let read = tc("browser_read", serde_json::json!({"session": "bs-0"}));
    for page in 0..6 {
        let severity = g.record_call(&read);
        assert!(
            !severity.is_ask(),
            "read {page} after a page change must run: {severity:?}"
        );
        g.observe_result(&read, &format!("page state {page}"));
    }
    // Unchanged results are still a stall.
    for _ in 0..3 {
        let _ = g.record_call(&read);
        g.observe_result(&read, "page state 5");
    }
    assert!(g.record_call(&read).is_ask());
}
