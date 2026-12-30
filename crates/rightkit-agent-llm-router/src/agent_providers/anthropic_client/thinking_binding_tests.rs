use super::*;

const MODEL: &str = "claude-sonnet-4-5";

fn client() -> AnthropicCompatClient {
    AnthropicCompatClient::new("key", MODEL, "https://api.anthropic.com/v1")
}

fn user_message() -> Vec<Value> {
    vec![json!({"role": "user", "content": "hi"})]
}

fn beta_headers(request: &rightkit_http::Request) -> Vec<String> {
    request
        .headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("anthropic-beta"))
        .map(|(_, value)| value.clone())
        .collect()
}

#[test]
fn wire_values() {
    assert_eq!(ThinkingBlockBinding::Error.wire(), "error");
    assert_eq!(ThinkingBlockBinding::DropBlock.wire(), "drop_block");
}

#[test]
fn body_carries_prefix_mismatch_behavior() {
    for (binding, wire) in [
        (ThinkingBlockBinding::Error, "error"),
        (ThinkingBlockBinding::DropBlock, "drop_block"),
    ] {
        let body = client()
            .with_thinking_block_binding(binding)
            .build_message_body(user_message(), Vec::new(), None);
        assert_eq!(
            body.pointer("/thinking/block_binding/prefix_mismatch_behavior")
                .and_then(Value::as_str),
            Some(wire)
        );
    }
}

#[test]
fn body_has_no_block_binding_without_the_builder() {
    let body = client().build_message_body(user_message(), Vec::new(), None);
    assert!(body.get("thinking").is_some());
    assert!(body.pointer("/thinking/block_binding").is_none());
}

#[test]
fn thinking_from_before_a_summary_may_be_dropped() {
    let mode = |text: &str| {
        let messages = vec![json!({"role": "user", "content": text})];
        client()
            .with_thinking_block_binding(ThinkingBlockBinding::Error)
            .build_message_body(messages, Vec::new(), None)
            .pointer("/thinking/block_binding/prefix_mismatch_behavior")
            .cloned()
    };
    assert_eq!(mode("hello"), Some(json!("error")));
    assert_eq!(
        mode("[Context compacted: ## Goal]"),
        Some(json!("drop_block"))
    );
}

#[test]
fn beta_is_sent_once_and_merged() {
    let bound = client().with_thinking_block_binding(ThinkingBlockBinding::Error);
    let request = bound.request_builder("https://api.anthropic.com/v1/messages");
    assert_eq!(
        beta_headers(&request),
        vec![THINKING_BINDING_BETA.to_string()]
    );

    let mut merged = bound.clone();
    merged
        .public_headers
        .insert("anthropic-beta".into(), "foo".into());
    let request = merged.request_builder("https://api.anthropic.com/v1/messages");
    assert_eq!(
        beta_headers(&request),
        vec!["foo,thinking-binding-controls-2026-08-01".to_string()]
    );

    let mut present = bound.clone();
    present.public_headers.insert(
        "anthropic-beta".into(),
        "foo, thinking-binding-controls-2026-08-01".into(),
    );
    let request = present.request_builder("https://api.anthropic.com/v1/messages");
    assert_eq!(
        beta_headers(&request),
        vec!["foo, thinking-binding-controls-2026-08-01".to_string()]
    );

    let unbound = client().request_builder("https://api.anthropic.com/v1/messages");
    assert!(beta_headers(&unbound).is_empty());
}

#[test]
fn the_current_models_take_tools_without_an_edit_of_the_tool_list() {
    for model in ["claude-sonnet-5-6", "claude-opus-5-6", "claude-haiku-5-5"] {
        assert!(model_supports_inline_tools(model), "{model}");
    }
    assert!(!model_supports_inline_tools("claude-sonnet-5"));
}

#[test]
fn beta_combines_with_inline_tools() {
    let tool = json!({"type": "function", "function": {"name": "lookup", "parameters": {}}});
    let combined =
        AnthropicCompatClient::new("key", "claude-sonnet-5-5", "https://api.anthropic.com/v1")
            .with_deferred_tools(vec![tool])
            .with_thinking_block_binding(ThinkingBlockBinding::DropBlock);
    assert!(combined.inline_tools_enabled());
    let request = combined.request_builder("https://api.anthropic.com/v1/messages");
    assert_eq!(
        beta_headers(&request),
        vec![format!("{INLINE_TOOLS_BETA},{THINKING_BINDING_BETA}")]
    );
}

#[test]
fn foreign_thinking_is_removed_and_same_model_kept() {
    let history = vec![
        json!({"role": "user", "content": "one"}),
        json!({
            "role": "assistant",
            "origin": {"model": "claude-opus-4-5", "provider": "api.anthropic.com"},
            "reasoning_content": "foreign reasoning",
            "content": [
                {"type": "thinking", "thinking": "t", "signature": "SIG_FOREIGN"},
                {"type": "redacted_thinking", "data": "RED_FOREIGN"},
                {"type": "text", "text": "answer one"}
            ]
        }),
        json!({"role": "user", "content": "two"}),
        json!({
            "role": "assistant",
            "origin": {"model": MODEL, "provider": "api.anthropic.com"},
            "content": [
                {"type": "thinking", "thinking": "t", "signature": "SIG_SAME"},
                {"type": "text", "text": "answer two"}
            ]
        }),
        json!({"role": "user", "content": "three"}),
    ];
    let before = history.clone();
    let body = client()
        .with_thinking_block_binding(ThinkingBlockBinding::Error)
        .build_message_body(history.clone(), Vec::new(), None);
    let wire = body["messages"].to_string();
    assert!(!wire.contains("SIG_FOREIGN"));
    assert!(!wire.contains("RED_FOREIGN"));
    assert!(!wire.contains("foreign reasoning"));
    assert!(wire.contains("SIG_SAME"));
    assert!(wire.contains("answer one"));
    assert_eq!(history, before);
    assert!(before[1].to_string().contains("SIG_FOREIGN"));

    // Without the builder nothing is dropped.
    let plain = client().build_message_body(history, Vec::new(), None);
    assert!(plain["messages"].to_string().contains("SIG_FOREIGN"));
}

#[test]
fn thinking_of_the_same_model_from_another_host_is_removed() {
    let history = vec![
        json!({"role": "user", "content": "one"}),
        json!({
            "role": "assistant",
            "origin": {"model": MODEL, "provider": "gateway.example:8443"},
            "content": [
                {"type": "thinking", "thinking": "t", "signature": "SIG_OTHER_HOST"},
                {"type": "text", "text": "answer"}
            ]
        }),
        json!({"role": "user", "content": "two"}),
    ];
    let body = client()
        .with_thinking_block_binding(ThinkingBlockBinding::Error)
        .build_message_body(history, Vec::new(), None);
    assert!(!body["messages"].to_string().contains("SIG_OTHER_HOST"));
}

#[test]
fn mismatch_matcher() {
    let http = |status: u16, body: &str| ProviderError::Http {
        status,
        body: body.to_string(),
    };
    assert!(is_thinking_binding_mismatch(&http(
        400,
        r#"{"error":{"message":"thinking.block_binding: prefix changed"}}"#
    )));
    assert!(is_thinking_binding_mismatch(&http(
        400,
        "Thinking block does not match the Prefix"
    )));
    assert!(!is_thinking_binding_mismatch(&http(
        400,
        "max_tokens too large"
    )));
    assert!(!is_thinking_binding_mismatch(&http(529, "block_binding")));
    assert!(!is_thinking_binding_mismatch(&ProviderError::RateLimited {
        retry_after_secs: 1
    }));
}
