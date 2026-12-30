use super::*;

fn count_cache_control(value: &Value) -> usize {
    match value {
        Value::Object(map) => {
            usize::from(map.contains_key("cache_control"))
                + map.values().map(count_cache_control).sum::<usize>()
        }
        Value::Array(items) => items.iter().map(count_cache_control).sum(),
        _ => 0,
    }
}

#[test]
fn decoder_handles_lf_crlf_and_split_utf8() {
    let data =
        r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"héllo — 你好 🎉"}}"#;
    for delimiter in ["\n\n", "\r\n\r\n"] {
        let bytes = format!("data: {data}{delimiter}").into_bytes();
        for split in 0..=bytes.len() {
            let mut decoder = AnthropicSseDecoder::new();
            let mut frames = decoder.push(&bytes[..split]).unwrap();
            frames.extend(decoder.push(&bytes[split..]).unwrap());
            assert_eq!(
                frames,
                vec![vec![data.to_string()]],
                "split at byte {split}"
            );
            assert!(!decoder.has_incomplete_frame());
        }
    }
}

#[test]
fn decoder_rejects_malformed_utf8_and_oversized_frames() {
    let mut malformed = AnthropicSseDecoder::new();
    assert!(malformed.push(b"data: \xff\n\n").is_err());

    let mut oversized = AnthropicSseDecoder::new();
    let line = vec![b'x'; AnthropicSseDecoder::MAX_FRAME_BYTES];
    let mut chunk = b"data: ".to_vec();
    chunk.extend_from_slice(&line);
    chunk.extend_from_slice(b"\ndata: x\n\n");
    let error = oversized.push(&chunk).expect_err("frame must be bounded");
    assert!(error.contains("SSE line exceeds limit"));
}

#[test]
fn direct_request_honors_custom_auth_and_version_headers() {
    let client = AnthropicCompatClient::new_direct(
        "model",
        "https://direct.example/v1",
        Some(("Authorization".into(), "Bearer sentinel".into())),
        BTreeMap::from([("anthropic-version".into(), "2026-01-01".into())]),
        &["127.0.0.1:443".parse().unwrap()],
    );
    let request = client.request_builder("https://direct.example/v1/messages");
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(header("authorization"), Some("Bearer sentinel"));
    assert_eq!(header("anthropic-version"), Some("2026-01-01"));
}

#[test]
fn explicit_breakpoints_never_exceed_four() {
    let client =
        AnthropicCompatClient::new("key", "claude-sonnet-4-5", "https://api.anthropic.com/v1");
    let tools = vec![json!({"function":{"name":"a","parameters":{"type":"object"}}})];
    let body = client.build_message_body(
        vec![
            json!({"role":"system","content":"s1"}),
            json!({"role":"system","content":"s2"}),
            json!({"role":"system","content":"s3"}),
            json!({"role":"user","content":"hello"}),
        ],
        tools,
        None,
    );
    assert!(count_cache_control(&body) <= 4);
}

#[test]
fn anthropic_tool_result_block_carries_is_error_only_when_failed() {
    let (_, out) = anthropic_messages_split(vec![
        json!({"role":"tool","tool_call_id":"a","content":"boom","is_error":true}),
        json!({"role":"tool","tool_call_id":"b","content":"fine"}),
    ]);
    let blocks = out[0]["content"].as_array().unwrap();
    assert_eq!(blocks[0]["is_error"], true);
    assert!(blocks[1].get("is_error").is_none());
}

use std::sync::Mutex;

/// The system text and the Anthropic messages for an OpenAI-shaped history.
fn anthropic_messages(messages: Vec<Value>) -> (Option<String>, Vec<Value>) {
    let (system, out) = anthropic_messages_split(messages);
    ((!system.is_empty()).then(|| system.join("\n\n")), out)
}

/// The request body built for these messages, tools and output ceiling.
fn request_body(
    client: &AnthropicCompatClient,
    messages: Vec<Value>,
    tools: Vec<Value>,
    max_output_tokens: Option<u32>,
) -> Value {
    client.build_message_body(messages, tools, max_output_tokens)
}

#[test]
fn with_the_switch_an_unloaded_tool_is_defined_where_it_is_loaded() {
    let lookup = json!({"type": "function", "function": {"name": "lookup",
        "description": "Look a record up.",
        "parameters": {"type": "object", "properties": {"password": {"type": "string"}}}}});
    let shell = json!({"type": "function", "function": {"name": "shell", "parameters": {}}});
    let client =
        AnthropicCompatClient::new("key", "claude-sonnet-5-6", "https://api.anthropic.com/v1")
            .with_deferred_tools(vec![lookup]);
    let history = vec![
        json!({"role": "user", "content": "find it"}),
        json!({"role": "assistant", "content": "", "tool_calls": [{"id": "s1", "type": "function",
            "function": {"name": "tool_search", "arguments": "{}"}}]}),
        json!({"role": "tool", "tool_call_id": "s1", "content": "[{\"name\":\"lookup\"}]"}),
    ];
    let off = request_body(&client, history.clone(), vec![shell.clone()], None);
    assert_eq!(off["tools"].as_array().unwrap().len(), 2);
    assert_eq!(off["tools"][1]["defer_loading"], true);

    DEFINE_ON_LOAD_IN_TEST.with(|on| on.set(true));
    let on = request_body(&client, history.clone(), vec![shell.clone()], None);
    let before = request_body(&client, history[..1].to_vec(), vec![shell], None);
    DEFINE_ON_LOAD_IN_TEST.with(|on| on.set(false));

    assert_eq!(on["tools"].as_array().unwrap().len(), 1, "{on}");
    assert_eq!(before["tools"], on["tools"], "loading changes no tool");
    assert!(!before.to_string().contains("Look a record up."));
    let added = &on["messages"].as_array().unwrap().last().unwrap()["content"][0];
    assert_eq!(added["type"], "tool_addition");
    assert_eq!(added["tool"]["type"], "tool_definition");
    assert_eq!(added["tool"]["definition"]["name"], "lookup");
    let mut sent = on.clone();
    crate::agent_providers::secret_mask::mask_request_secrets(&mut sent);
    assert_eq!(sent, on, "the definition is sent unmasked");
}

fn count_breakpoints(body: &Value) -> usize {
    count_cache_control(body)
}

#[test]
fn user_image_parts_become_anthropic_base64_image_blocks() {
    let messages = vec![json!({"role":"user","content":[
        {"type":"text","text":"what is this?"},
        {"type":"image_url","image_url":{"url":"data:image/png;base64,AAAA"}},
    ]})];
    let (_, out) = anthropic_messages(messages);
    let content = out[0]["content"].as_array().unwrap();
    assert_eq!(content[0], json!({"type":"text","text":"what is this?"}));
    assert_eq!(
        content[1],
        json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}})
    );
    assert!(!out[0].to_string().contains("image_url"));
}

#[test]
fn invalid_images_degrade_to_text_notes_never_bad_blocks() {
    let oversize = format!("data:image/png;base64,{}", "A".repeat(8 * 1024 * 1024));
    for url in [
        "data:image/svg+xml;base64,AAAA",
        "data:image/png;base64,",
        "data:image/png,AAAA",
        "file:///etc/passwd",
        oversize.as_str(),
    ] {
        let block = anthropic_image_block(url);
        assert_eq!(block["type"], "text", "{url:.40}");
    }
    assert_eq!(
        anthropic_image_block("https://example.com/a.png")["source"]["type"],
        "url"
    );
}

#[test]
fn string_user_content_is_untouched() {
    let (_, out) = anthropic_messages(vec![json!({"role":"user","content":"hello"})]);
    assert_eq!(out[0]["content"], "hello");
}

#[test]
fn a_key_in_the_transcript_is_not_in_the_prepared_messages_body() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client =
        AnthropicCompatClient::new("key", "anthropic/claude-sonnet-4.5", "http://127.0.0.1:9");
    let secret = format!("sk-{}", "FAKE".repeat(8));
    let body = json!({
        "model": "anthropic/claude-sonnet-4.5",
        "system": [{"type": "text", "text": "Summarize."}],
        "messages": [
            {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "the password: something123", "signature": "SIG"},
                {"type": "tool_use", "id": "c", "name": "login", "input": {"password": "correct horse"}}]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "c", "content": secret}]}
        ]
    });
    let prepared = prepare_actual_message_request(&client, &body, false).unwrap();
    let sent: Value = serde_json::from_slice(&prepared.bytes).unwrap();
    assert!(!sent.to_string().contains("FAKE"), "{sent}");
    assert!(!sent.to_string().contains("correct horse"), "{sent}");
    assert_eq!(
        sent["messages"][0]["content"][0], body["messages"][0]["content"][0],
        "a signed thinking block is sent as the provider wrote it"
    );
}

#[test]
fn anthropic_authority_final_body_is_prepared_once_with_native_profile() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    use crate::agent_providers::client::{
        ProviderRequestIdentityV1, RequestAuthorityBindingV1, RequestAuthorityErrorV1,
        RequestAuthorityInputV1, RequestAuthorityResponseV1, RequestAuthorityV1,
    };
    struct Authority(Mutex<Vec<RequestAuthorityInputV1>>);
    impl RequestAuthorityV1 for Authority {
        fn authorize(
            &self,
            input: RequestAuthorityInputV1,
        ) -> Result<RequestAuthorityResponseV1, RequestAuthorityErrorV1> {
            let mut final_body = input.draft_body.clone();
            final_body["system"] = json!("federated native context");
            let authorization_id = format!("native-{}", input.identity.generation);
            self.0.lock().unwrap().push(input);
            Ok(RequestAuthorityResponseV1 {
                authorization_id,
                final_body,
            })
        }
    }
    let authority = Arc::new(Authority(Mutex::new(Vec::new())));
    let identity = ProviderRequestIdentityV1 {
        session_id: "session".into(),
        task_id: "task".into(),
        request_id: "request".into(),
        generation: 6,
    };
    let client = AnthropicCompatClient::new(
        "key",
        "anthropic/claude-sonnet-4.5",
        "https://native.example",
    )
    .with_request_authority(RequestAuthorityBindingV1::new(
        identity.clone(),
        authority.clone(),
    ));
    let draft = request_body(
        &client,
        vec![json!({"role":"user","content":"hello"})],
        vec![],
        None,
    );
    let prepared = prepare_actual_message_request(&client, &draft, false).unwrap();
    let mut final_body = draft.clone();
    final_body["system"] = json!("federated native context");
    assert_eq!(prepared.bytes, serde_json::to_vec(&final_body).unwrap());
    assert_eq!(
        prepared.body_digest,
        rightkit_fs::digest::sha256_bytes(&prepared.bytes)
    );
    assert_eq!(prepared.request_identity, Some(identity));
    assert_eq!(prepared.authorization_id.as_deref(), Some("native-6"));
    let mut changed = draft;
    changed["messages"] = json!([{"role":"user","content":"continue"}]);
    let continued = prepare_actual_message_request(&client, &changed, true).unwrap();
    assert_eq!(continued.authorization_id.as_deref(), Some("native-7"));
    assert_ne!(prepared.body_digest, continued.body_digest);
    let inputs = authority.0.lock().unwrap();
    assert_eq!(inputs.len(), 2);
    assert_eq!(
        inputs[0].capacity_profile.route_id,
        "https://native.example"
    );
    assert!(inputs[0].capacity_profile.catalog_revision.is_some());
    assert!(inputs[1].continuation);
}

#[test]
fn anthropic_changed_continuation_without_authority_is_public_typed_denial() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = AnthropicCompatClient::new(
        "key",
        "anthropic/claude-sonnet-4.5",
        "https://native.example",
    );
    let body = request_body(&client, vec![], vec![], None);
    assert!(matches!(
            prepare_actual_message_request(&client, &body, true),
            Err(ProviderError::Authority(
                crate::agent_providers::client::RequestAuthorityErrorV1::ContinuationReauthorizationRequired
            ))
        ));
}

#[test]
fn maps_system_and_tool_schema_without_provider_guessing() {
    let (system, messages) = anthropic_messages(vec![
        json!({"role":"system","content":"rules"}),
        json!({"role":"user","content":"hello"}),
    ]);
    assert_eq!(system.as_deref(), Some("rules"));
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(anthropic_tool(json!({"type":"function","function":{"name":"read","description":"read","parameters":{"type":"object"}}})).unwrap()["input_schema"]["type"], "object");
}

#[test]
fn normalizes_text_tools_usage_and_error_events() {
    let mut turn = CompletedTurn::default();
    let mut tools = Vec::new();
    apply_event(
        &mut turn,
        &mut tools,
        &json!({"type":"message_start","message":{"usage":{"input_tokens":3}}}),
    )
    .unwrap();
    apply_event(&mut turn, &mut tools, &json!({"type":"content_block_start","content_block":{"type":"tool_use","id":"tool-1","name":"read"}})).unwrap();
    apply_event(&mut turn, &mut tools, &json!({"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"path\":"}})).unwrap();
    apply_event(&mut turn, &mut tools, &json!({"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"\"x\"}"}})).unwrap();
    apply_event(
        &mut turn,
        &mut tools,
        &json!({"type":"content_block_delta","delta":{"type":"text_delta","text":"done"}}),
    )
    .unwrap();
    apply_event(&mut turn, &mut tools, &json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":4}})).unwrap();
    assert_eq!(turn.text, "done");
    assert_eq!(turn.prompt_tokens, 3);
    assert_eq!(turn.completion_tokens, 4);
    assert_eq!(turn.finish_reason.as_deref(), Some("tool_use"));
    assert_eq!(
        tools[0],
        ("tool-1".into(), "read".into(), "{\"path\":\"x\"}".into())
    );
}

#[test]
fn single_breakpoint_lands_on_last_tool_when_tools_present() {
    let client = AnthropicCompatClient::new("key", "model", "https://api.anthropic.com");
    let body = request_body(
        &client,
        vec![json!({"role": "system", "content": "rules"})],
        vec![json!({
            "type": "function",
            "function": {"name": "read", "description": "read", "parameters": {"type": "object"}}
        })],
        None,
    );
    assert_eq!(body["tools"][0]["cache_control"]["type"], "ephemeral");
    // Render order is tools -> system -> messages: the system block must
    // carry its own breakpoint or the system prompt is never cached.
    assert_eq!(body["system"][0]["text"], "rules");
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
}

#[test]
fn breakpoints_cover_tools_system_and_rolling_history_within_limit() {
    let client = AnthropicCompatClient::new("key", "model", "https://api.anthropic.com");
    let tools = vec![json!({
        "type": "function",
        "function": {"name": "read", "description": "read", "parameters": {"type": "object"}}
    })];
    let turn1 = vec![
        json!({"role": "system", "content": "stable kernel"}),
        json!({"role": "system", "content": "volatile overlay v1"}),
        json!({"role": "user", "content": "hello"}),
    ];
    let body = request_body(&client, turn1, tools.clone(), None);
    assert!(count_breakpoints(&body) <= 4, "{body}");
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(body["system"][1]["cache_control"]["type"], "ephemeral");
    let last = &body["messages"][0]["content"][0];
    assert_eq!(last["text"], "hello");
    assert_eq!(last["cache_control"]["type"], "ephemeral");
}

#[test]
fn cache_prefix_is_byte_stable_across_turns_when_only_history_grows() {
    let client = AnthropicCompatClient::new("key", "model", "https://api.anthropic.com");
    let tools = vec![json!({
        "type": "function",
        "function": {"name": "read", "description": "read", "parameters": {"type": "object"}}
    })];
    let sys = json!({"role": "system", "content": "stable kernel"});
    let first = request_body(
        &client,
        vec![sys.clone(), json!({"role": "user", "content": "one"})],
        tools.clone(),
        None,
    );
    let second = request_body(
        &client,
        vec![
            sys,
            json!({"role": "user", "content": "one"}),
            json!({"role": "assistant", "content": "ok"}),
            json!({"role": "user", "content": "two"}),
        ],
        tools,
        None,
    );
    // tools + system prefix identical byte-for-byte => cache read possible.
    assert_eq!(first["tools"], second["tools"]);
    assert_eq!(first["system"], second["system"]);
    // The first turn's user message is unchanged except for its moving
    // breakpoint marker; its text is the same prefix.
    assert_eq!(
        first["messages"][0]["content"][0]["text"],
        second["messages"][0]["content"]
            .as_str()
            .or_else(|| second["messages"][0]["content"][0]["text"].as_str())
            .unwrap()
    );
    // Only the trailing message carries the rolling breakpoint.
    assert!(second["messages"][0]["content"].is_string());
    assert_eq!(
        second["messages"][2]["content"][0]["cache_control"]["type"],
        "ephemeral"
    );
    assert!(count_breakpoints(&second) <= 4);
}

#[test]
fn late_system_message_does_not_mutate_the_cached_system_prefix() {
    let client = AnthropicCompatClient::new("key", "model", "https://api.anthropic.com");
    let turn1 = request_body(
        &client,
        vec![
            json!({"role": "system", "content": "stable kernel"}),
            json!({"role": "user", "content": "one"}),
        ],
        vec![],
        None,
    );
    let turn2 = request_body(
        &client,
        vec![
            json!({"role": "system", "content": "stable kernel"}),
            json!({"role": "user", "content": "one"}),
            json!({"role": "assistant", "content": "ok"}),
            json!({"role": "system", "content": "Triggered local skills"}),
            json!({"role": "user", "content": "two"}),
        ],
        vec![],
        None,
    );
    assert_eq!(turn1["system"], turn2["system"]);
    assert_eq!(turn2["messages"].as_array().unwrap().len(), 4);
    assert!(turn2["messages"][2]["content"]
        .as_str()
        .unwrap()
        .contains("Triggered local skills"));
}

#[test]
fn message_delta_cache_usage_and_start_usage_fixture_parse() {
    // Realistic Anthropic stream usage: message_start then message_delta.
    let mut turn = CompletedTurn::default();
    let mut tools = Vec::new();
    apply_event(
        &mut turn,
        &mut tools,
        &json!({"type":"message_start","message":{"usage":{
                "input_tokens":12,"cache_creation_input_tokens":0,
                "cache_read_input_tokens":4096,"output_tokens":1}}}),
    )
    .unwrap();
    apply_event(
        &mut turn,
        &mut tools,
        &json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},
                    "usage":{"output_tokens":210}}),
    )
    .unwrap();
    assert_eq!(
        (
            turn.prompt_tokens,
            turn.cache_read_tokens,
            turn.cache_creation_tokens
        ),
        (12, 4096, 0)
    );
    assert_eq!(turn.completion_tokens, 210);
}

#[test]
fn s_m2_thinking_deltas_surface_into_reasoning_channel() {
    let mut turn = CompletedTurn::default();
    let mut tools = Vec::new();
    apply_event(
        &mut turn,
        &mut tools,
        &json!({"type":"content_block_start","content_block":{"type":"thinking"}}),
    )
    .unwrap();
    apply_event(
            &mut turn,
            &mut tools,
            &json!({"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"first, "}}),
        )
        .unwrap();
    apply_event(
            &mut turn,
            &mut tools,
            &json!({"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"then this"}}),
        )
        .unwrap();
    assert_eq!(turn.reasoning.as_deref(), Some("first, then this"));
}

#[test]
fn s_m2_parses_anthropic_rate_limit_headers() {
    let headers: Vec<(String, String)> = vec![
        ("anthropic-ratelimit-requests-remaining".into(), "17".into()),
        ("anthropic-ratelimit-tokens-remaining".into(), "5000".into()),
    ];

    let metadata = parse_anthropic_rate_limit_headers(&headers).expect("headers present");
    assert_eq!(metadata.remaining_requests, Some(17));
    assert_eq!(metadata.remaining_tokens, Some(5000));
}

#[test]
fn s_m2_absent_anthropic_rate_limit_headers_yield_none() {
    let headers: Vec<(String, String)> = Vec::new();
    assert!(parse_anthropic_rate_limit_headers(&headers).is_none());
}

#[test]
fn single_breakpoint_falls_back_to_system_when_no_tools() {
    let client = AnthropicCompatClient::new("key", "model", "https://api.anthropic.com");
    let body = request_body(
        &client,
        vec![json!({"role": "system", "content": "rules"})],
        vec![],
        None,
    );
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(body["system"][0]["text"], "rules");
    assert_eq!(body["tools"].as_array().map(|a| a.len()), Some(0));
}

fn anthropic_tool_stream(reason: &str) -> String {
    format!(
            "data: {{\"type\":\"message_start\",\"message\":{{\"usage\":{{\"input_tokens\":1}}}}}}\n\ndata: {{\"type\":\"content_block_start\",\"content_block\":{{\"type\":\"tool_use\",\"id\":\"tool-1\",\"name\":\"write_file\"}}}}\n\ndata: {{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"input_json_delta\",\"partial_json\":\"{{\\\"path\\\":\\\"out.txt\\\"}}\"}}}}\n\ndata: {{\"type\":\"content_block_stop\"}}\n\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{reason}\"}}}}\n\ndata: {{\"type\":\"message_stop\"}}\n\n"
        )
}

/// Serves `body` once over a real loopback socket, then closes it.
async fn serve_sse(body: String) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut chunk = [0_u8; 1024];
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let read = socket.read(&mut chunk).await.unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&chunk[..read]);
        }
        let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(), body
            );
        socket.write_all(response.as_bytes()).await.unwrap();
    });
    endpoint
}

#[tokio::test]
async fn anthropic_real_parser_marks_incomplete_tool_generation() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    for reason in [
        "length",
        "max_tokens",
        "max_output_tokens",
        "token_limit",
        "output_limit",
    ] {
        let endpoint = serve_sse(anthropic_tool_stream(reason)).await;
        let client =
            AnthropicCompatClient::new("test-key", "anthropic/claude-sonnet-4.5", endpoint);
        let mut stream = client
            .stream_with_tools(vec![], vec![], None)
            .await
            .unwrap();
        let mut saw_tool = false;
        let mut finished = None;
        while let Some(event) = stream.next().await {
            match event {
                Ok(ProviderStreamEvent::ToolCall(_)) => saw_tool = true,
                Ok(ProviderStreamEvent::Finished(reason)) => finished = reason,
                Err(error) => panic!("unexpected parser error: {error:?}"),
                Ok(_) => {}
            }
        }
        assert!(saw_tool);
        assert_eq!(finished.as_deref(), Some(reason));
    }
}

/// EFF-009: a genuinely truncated Anthropic wire fixture — the server
/// sends a `data:` frame cut off mid-JSON and then closes the connection.
/// This must surface a decoder error, never a clean completion.
#[tokio::test]
async fn anthropic_real_parser_errors_on_truncated_mid_frame_stream() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let endpoint = serve_sse("data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"partial ans".to_string()).await;
    let client = AnthropicCompatClient::new("test-key", "anthropic/claude-sonnet-4.5", endpoint);
    let mut stream = client
        .stream_with_tools(vec![], vec![], None)
        .await
        .unwrap();
    let mut saw_error = false;
    while let Some(event) = stream.next().await {
        match event {
            Err(ProviderError::Sse(message)) => {
                assert!(
                    message.contains("incomplete SSE frame"),
                    "unexpected SSE error: {message}"
                );
                saw_error = true;
            }
            Err(other) => panic!("expected typed incomplete-SSE-frame error, got {other:?}"),
            Ok(_) => {}
        }
    }
    assert!(
        saw_error,
        "a mid-frame-truncated stream must surface a decoder error, not silent success"
    );
}

/// Frames a scripted SSE body: each payload becomes one `data:` event.
fn sse(frames: &[&str]) -> String {
    frames
        .iter()
        .map(|frame| format!("data: {frame}\n\n"))
        .collect()
}

struct FixtureOutcome {
    text: String,
    calls: Vec<ToolCall>,
    finished: Option<Option<String>>,
    error: Option<ProviderError>,
}

async fn fixture_outcome(mut stream: ProviderResponseStream) -> FixtureOutcome {
    let mut outcome = FixtureOutcome {
        text: String::new(),
        calls: Vec::new(),
        finished: None,
        error: None,
    };
    while let Some(event) = stream.next().await {
        match event {
            Ok(ProviderStreamEvent::Text(text)) => outcome.text.push_str(&text),
            Ok(ProviderStreamEvent::ToolCall(call)) => outcome.calls.push(call),
            Ok(ProviderStreamEvent::Finished(reason)) => outcome.finished = Some(reason),
            Ok(_) => {}
            Err(error) => {
                outcome.error = Some(error);
                break;
            }
        }
    }
    outcome
}

async fn anthropic_fixture(body: String) -> ProviderResponseStream {
    let endpoint = serve_sse(body).await;
    let client = AnthropicCompatClient::new("test-key", "anthropic/claude-sonnet-4.5", endpoint);
    client
        .stream_with_tools(vec![], vec![], None)
        .await
        .unwrap()
}

fn assert_sse_error(outcome: &FixtureOutcome, fragment: &str) {
    match &outcome.error {
        Some(ProviderError::Sse(message)) => {
            assert!(
                message.contains(fragment),
                "unexpected SSE error: {message}"
            )
        }
        other => panic!("expected ProviderError::Sse containing {fragment:?}, got {other:?}"),
    }
}

const AN_START: &str = r#"{"type":"message_start","message":{"usage":{"input_tokens":1}}}"#;
const AN_TOOL_START: &str = r#"{"type":"content_block_start","content_block":{"type":"tool_use","id":"tool-1","name":"write_file"}}"#;
const AN_ARGS_HEAD: &str = r#"{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}"#;
const AN_ARGS_TAIL: &str = r#"{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"\"out.txt\"}"}}"#;
const AN_ARGS_TRUNCATED: &str = r#"{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"path\":\"out"}}"#;
const AN_BLOCK_STOP: &str = r#"{"type":"content_block_stop"}"#;
const AN_TEXT_PARTIAL: &str =
    r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"partial"}}"#;
const AN_DELTA_TOOL_USE: &str = r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#;
const AN_DELTA_END_TURN: &str = r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#;
const AN_MESSAGE_STOP: &str = r#"{"type":"message_stop"}"#;
const AN_DELTA_MAX_TOKENS: &str =
    r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#;
const AN_TEXT_REST: &str =
    r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":" rest"}}"#;

#[tokio::test]
async fn anthropic_messages_valid_completion_emits_tool_call_once_with_complete_arguments() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let outcome = fixture_outcome(
        anthropic_fixture(sse(&[
            AN_START,
            AN_TOOL_START,
            AN_ARGS_HEAD,
            AN_ARGS_TAIL,
            AN_BLOCK_STOP,
            AN_DELTA_TOOL_USE,
            AN_MESSAGE_STOP,
        ]))
        .await,
    )
    .await;
    assert!(
        outcome.error.is_none(),
        "unexpected error: {:?}",
        outcome.error
    );
    assert_eq!(
        outcome.calls.len(),
        1,
        "tool call must be emitted exactly once"
    );
    assert_eq!(outcome.calls[0].id, "tool-1");
    assert_eq!(outcome.calls[0].name, "write_file");
    assert_eq!(outcome.calls[0].arguments_json, r#"{"path":"out.txt"}"#);
    assert_eq!(outcome.finished, Some(Some("tool_use".to_string())));
}

#[tokio::test]
async fn anthropic_messages_bare_message_stop_is_incomplete_not_success() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let outcome = fixture_outcome(anthropic_fixture(sse(&[AN_MESSAGE_STOP])).await).await;
    assert!(outcome.text.is_empty() && outcome.calls.is_empty());
    assert_sse_error(&outcome, "before completion");
    assert!(
        outcome.finished.is_none(),
        "bare message_stop must not complete"
    );
}

#[tokio::test]
async fn anthropic_messages_eof_without_completion_is_incomplete_not_completed() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let outcome = fixture_outcome(anthropic_fixture(sse(&[AN_START, AN_TEXT_PARTIAL])).await).await;
    assert_eq!(outcome.text, "partial");
    assert_sse_error(&outcome, "before completion");
    assert!(
        outcome.finished.is_none(),
        "abrupt EOF must not report Finished"
    );
}

#[tokio::test]
async fn anthropic_messages_truncated_tool_arguments_never_surface_a_call() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let cases: Vec<(&str, String)> = vec![
        (
            "eof_after_partial_arguments",
            sse(&[AN_START, AN_TOOL_START, AN_ARGS_TRUNCATED]),
        ),
        (
            "block_stop_with_partial_arguments",
            sse(&[
                AN_START,
                AN_TOOL_START,
                AN_ARGS_TRUNCATED,
                AN_BLOCK_STOP,
                AN_DELTA_TOOL_USE,
                AN_MESSAGE_STOP,
            ]),
        ),
        (
            "frame_cut_mid_arguments",
            format!(
                "{}data: {AN_ARGS_TRUNCATED}",
                sse(&[AN_START, AN_TOOL_START])
            ),
        ),
    ];
    for (name, body) in cases {
        let outcome = fixture_outcome(anthropic_fixture(body).await).await;
        assert!(
            outcome.calls.is_empty(),
            "{name}: partial arguments surfaced as an executable tool call"
        );
        assert!(
            matches!(outcome.error, Some(ProviderError::Sse(_))),
            "{name}: truncated tool call must end in an SSE error"
        );
    }
}

#[tokio::test]
async fn anthropic_messages_malformed_event_json_uses_rejection_path() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let cases: Vec<(&str, String)> = vec![
        ("non_json_payload", sse(&["nope"])),
        (
            "truncated_json_payload",
            "data: {\"type\":\"content_block_delta\"\n\n".to_string(),
        ),
    ];
    for (name, body) in cases {
        let outcome = fixture_outcome(anthropic_fixture(body).await).await;
        assert!(
            matches!(outcome.error, Some(ProviderError::Sse(_))),
            "{name}: malformed event must be rejected with ProviderError::Sse"
        );
        assert!(
            outcome.finished.is_none(),
            "{name}: must not report Finished"
        );
    }
}

#[tokio::test]
async fn anthropic_messages_stop_reason_then_eof_without_message_stop_is_incomplete() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let outcome = fixture_outcome(
        anthropic_fixture(sse(&[AN_START, AN_TEXT_PARTIAL, AN_DELTA_END_TURN])).await,
    )
    .await;
    assert_sse_error(&outcome, "before completion");
    assert!(
        outcome.finished.is_none(),
        "EOF without message_stop must not report Finished"
    );
}

#[tokio::test]
async fn anthropic_tool_call_is_not_yielded_at_content_block_stop() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    // Complete tool block, then a stream cut: no call may surface.
    let outcome = fixture_outcome(
        anthropic_fixture(sse(&[
            AN_START,
            AN_TOOL_START,
            AN_ARGS_HEAD,
            AN_ARGS_TAIL,
            AN_BLOCK_STOP,
        ]))
        .await,
    )
    .await;
    assert!(
        outcome.calls.is_empty(),
        "call surfaced before message_stop"
    );
    assert_sse_error(&outcome, "before completion");
    assert!(outcome.finished.is_none());
}

#[tokio::test]
async fn anthropic_tool_call_with_stop_reason_but_no_message_stop_is_typed_error() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let outcome = fixture_outcome(
        anthropic_fixture(sse(&[
            AN_START,
            AN_TOOL_START,
            AN_ARGS_HEAD,
            AN_ARGS_TAIL,
            AN_BLOCK_STOP,
            AN_DELTA_TOOL_USE,
        ]))
        .await,
    )
    .await;
    assert!(
        outcome.calls.is_empty(),
        "call surfaced without message_stop"
    );
    assert_sse_error(&outcome, "before completion");
    assert!(outcome.finished.is_none());
}

#[tokio::test]
async fn anthropic_text_only_turn_completes_only_with_message_stop() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let ok = fixture_outcome(
        anthropic_fixture(sse(&[
            AN_START,
            AN_TEXT_PARTIAL,
            AN_DELTA_END_TURN,
            AN_MESSAGE_STOP,
        ]))
        .await,
    )
    .await;
    assert!(ok.error.is_none(), "unexpected error: {:?}", ok.error);
    assert_eq!(ok.text, "partial");
    assert_eq!(ok.finished, Some(Some("end_turn".to_string())));
    let cut = fixture_outcome(
        anthropic_fixture(sse(&[AN_START, AN_TEXT_PARTIAL, AN_DELTA_END_TURN])).await,
    )
    .await;
    assert_sse_error(&cut, "before completion");
    assert!(cut.finished.is_none());
}

/// Serves one canned SSE body per accepted connection, in order, and
/// counts the requests received.
async fn serve_sse_sequence(
    bodies: Vec<String>,
) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = count.clone();
    tokio::spawn(async move {
        for body in bodies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4096];
            loop {
                let read = socket.read(&mut chunk).await.unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
                if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (endpoint, count)
}

#[tokio::test]
async fn anthropic_stream_text_max_tokens_continues_once_keeping_partial() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let first = sse(&[
        AN_START,
        AN_TEXT_PARTIAL,
        AN_DELTA_MAX_TOKENS,
        AN_MESSAGE_STOP,
    ]);
    let second = sse(&[AN_START, AN_TEXT_REST, AN_DELTA_END_TURN, AN_MESSAGE_STOP]);
    let (endpoint, count) = serve_sse_sequence(vec![first, second]).await;
    let client = AnthropicCompatClient::new("test-key", "anthropic/claude-sonnet-4.5", endpoint)
        .with_direct_dispatch();
    let outcome = fixture_outcome(
        client
            .stream_with_tools(vec![], vec![], None)
            .await
            .unwrap(),
    )
    .await;
    assert!(
        outcome.error.is_none(),
        "unexpected error: {:?}",
        outcome.error
    );
    assert_eq!(outcome.text, "partial rest");
    assert_eq!(outcome.finished, Some(Some("end_turn".to_string())));
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn anthropic_stream_repeated_max_tokens_is_bounded_to_one_continuation() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let limited = || {
        sse(&[
            AN_START,
            AN_TEXT_PARTIAL,
            AN_DELTA_MAX_TOKENS,
            AN_MESSAGE_STOP,
        ])
    };
    let (endpoint, count) = serve_sse_sequence(vec![limited(), limited()]).await;
    let client = AnthropicCompatClient::new("test-key", "anthropic/claude-sonnet-4.5", endpoint)
        .with_direct_dispatch();
    let outcome = fixture_outcome(
        client
            .stream_with_tools(vec![], vec![], None)
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(outcome.text, "partialpartial");
    assert_eq!(outcome.finished, Some(Some("max_tokens".to_string())));
    assert_eq!(
        count.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "no third request"
    );
}

#[tokio::test]
async fn anthropic_stream_max_tokens_mid_tool_arguments_is_not_executed_or_continued() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let body = sse(&[
        AN_START,
        AN_TEXT_PARTIAL,
        AN_TOOL_START,
        AN_ARGS_TRUNCATED,
        AN_DELTA_MAX_TOKENS,
        AN_MESSAGE_STOP,
    ]);
    let (endpoint, count) = serve_sse_sequence(vec![body]).await;
    let client = AnthropicCompatClient::new("test-key", "anthropic/claude-sonnet-4.5", endpoint);
    let outcome = fixture_outcome(
        client
            .stream_with_tools(vec![], vec![], None)
            .await
            .unwrap(),
    )
    .await;
    assert!(
        outcome.error.is_none(),
        "unexpected error: {:?}",
        outcome.error
    );
    assert!(
        outcome.calls.is_empty(),
        "cut-off tool call must not surface"
    );
    assert_eq!(outcome.text, "partial");
    assert_eq!(outcome.finished, Some(Some("max_tokens".to_string())));
    assert_eq!(
        count.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "never continued"
    );
}

async fn aggregate_result(body: String) -> Result<CompletedTurn, ProviderError> {
    let endpoint = serve_sse(body).await;
    let client = AnthropicCompatClient::new("test-key", "anthropic/claude-sonnet-4.5", endpoint);
    client.complete_with_tools(vec![], vec![], None).await
}

#[tokio::test]
async fn anthropic_aggregate_text_turn_requires_message_stop() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let turn = aggregate_result(sse(&[
        AN_START,
        AN_TEXT_PARTIAL,
        AN_DELTA_END_TURN,
        AN_MESSAGE_STOP,
    ]))
    .await
    .expect("complete text turn must succeed");
    assert_eq!(turn.text, "partial");
    assert_eq!(turn.finish_reason.as_deref(), Some("end_turn"));

    match aggregate_result(sse(&[AN_START, AN_TEXT_PARTIAL, AN_DELTA_END_TURN])).await {
        Err(ProviderError::Sse(message)) => assert!(message.contains("before completion")),
        other => {
            panic!("EOF after stop_reason without message_stop must be Sse error, got {other:?}")
        }
    }
}

#[tokio::test]
async fn anthropic_aggregate_tool_turn_requires_message_stop() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let tool_events = [
        AN_START,
        AN_TOOL_START,
        AN_ARGS_HEAD,
        AN_ARGS_TAIL,
        AN_BLOCK_STOP,
        AN_DELTA_TOOL_USE,
    ];
    let mut complete = tool_events.to_vec();
    complete.push(AN_MESSAGE_STOP);
    let turn = aggregate_result(sse(&complete))
        .await
        .expect("complete tool turn");
    assert_eq!(turn.tool_calls.len(), 1);
    assert!(matches!(
        aggregate_result(sse(&tool_events)).await,
        Err(ProviderError::Sse(_))
    ));
}

#[tokio::test]
async fn anthropic_ping_only_stream_hits_semantic_progress_deadline() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 8192];
        let _ = socket.read(&mut request).await;
        let _ = socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await;
        loop {
            if socket
                .write_all(b"event: ping\ndata: {\"type\":\"ping\"}\n\n")
                .await
                .is_err()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });
    let mut client = AnthropicCompatClient::new("k", "anthropic/claude-sonnet-4.5", endpoint);
    client.semantic_progress_limit = Some(std::time::Duration::from_millis(300));
    let mut stream = client
        .stream_with_tools(vec![json!({"role":"user","content":"hi"})], vec![], None)
        .await
        .unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
        .await
        .expect("deadline must fire despite pings");
    assert!(
        matches!(result, Some(Err(ProviderError::Network(m))) if m.contains("semantic progress"))
    );
}

#[test]
fn missing_tool_result_gets_synthetic_error_first_in_user_turn() {
    let client = AnthropicCompatClient::new("k", "claude-sonnet-5-5", "http://127.0.0.1:1");
    let body = request_body(
        &client,
        vec![
            json!({"role":"user","content":"go"}),
            json!({"role":"assistant","content":"","tool_calls":[
                    {"id":"t1","function":{"name":"a","arguments":"{}"}},
                    {"id":"t2","function":{"name":"b","arguments":"{}"}}]}),
            json!({"role":"tool","tool_call_id":"t2","content":"ok"}),
        ],
        vec![],
        None,
    );
    let blocks = body["messages"][2]["content"].as_array().unwrap();
    assert_eq!(blocks[0]["tool_use_id"], "t1");
    assert_eq!(blocks[0]["is_error"], true);
    assert_eq!(blocks[1]["tool_use_id"], "t2");
}

#[test]
fn trailing_unanswered_tool_use_gets_user_result_turn() {
    let client = AnthropicCompatClient::new("k", "claude-sonnet-5-5", "http://127.0.0.1:1");
    let body = request_body(
        &client,
        vec![
            json!({"role":"user","content":"go"}),
            json!({"role":"assistant","content":"","tool_calls":[
                    {"id":"t1","function":{"name":"a","arguments":"{}"}}]}),
        ],
        vec![],
        None,
    );
    assert_eq!(body["messages"][2]["role"], "user");
    assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "t1");
}

#[test]
fn orphan_tool_result_is_dropped() {
    let client = AnthropicCompatClient::new("k", "claude-sonnet-5-5", "http://127.0.0.1:1");
    let body = request_body(
        &client,
        vec![
            json!({"role":"user","content":"go"}),
            json!({"role":"assistant","content":"hi"}),
            json!({"role":"tool","tool_call_id":"ghost","content":"x"}),
            json!({"role":"user","content":"next"}),
        ],
        vec![],
        None,
    );
    let text = serde_json::to_string(&body["messages"]).unwrap();
    assert!(!text.contains("ghost"));
}

#[tokio::test]
async fn signed_thinking_streamed_via_sse_is_replayed_verbatim_before_tool_use() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let frames = [
        r#"{"type":"message_start","message":{"usage":{"input_tokens":1}}}"#,
        r#"{"type":"content_block_start","content_block":{"type":"thinking","thinking":""}}"#,
        r#"{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"wire-conformance-reasoning"}}"#,
        r#"{"type":"content_block_delta","delta":{"type":"signature_delta","signature":"SIG123"}}"#,
        r#"{"type":"content_block_stop"}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
        r#"{"type":"message_stop"}"#,
    ];
    let body: String = frames.iter().map(|f| format!("data: {f}\n\n")).collect();
    let endpoint = serve_sse(body).await;
    let c = AnthropicCompatClient::new("k", "anthropic/claude-sonnet-4.5", endpoint);
    let mut stream = c.stream_with_tools(vec![], vec![], None).await.unwrap();
    while stream.next().await.is_some() {}
    let client = AnthropicCompatClient::new("k", "claude-sonnet-5-5", "http://127.0.0.1:1");
    let out = request_body(
        &client,
        vec![
            json!({"role":"user","content":"go"}),
            json!({"role":"assistant","content":"","reasoning_content":"wire-conformance-reasoning",
                    "tool_calls":[{"id":"t1","function":{"name":"a","arguments":"{}"}}]}),
            json!({"role":"tool","tool_call_id":"t1","content":"ok"}),
        ],
        vec![],
        None,
    );
    let blocks = out["messages"][1]["content"].as_array().unwrap();
    assert_eq!(blocks[0]["type"], "thinking");
    assert_eq!(blocks[0]["signature"], "SIG123");
    assert_eq!(blocks[1]["type"], "tool_use");
}

fn thinking_user(text: &str) -> Value {
    json!({"role": "user", "content": text})
}

/// The body for one model after the given configuration, with one user turn.
fn thinking_body(
    model: &str,
    configure: impl FnOnce(AnthropicCompatClient) -> AnthropicCompatClient,
    max: Option<u32>,
) -> Value {
    let client = configure(AnthropicCompatClient::new(
        "key",
        model,
        "https://api.anthropic.com",
    ));
    request_body(&client, vec![thinking_user("hi")], vec![], max)
}

#[test]
fn adaptive_only_models_send_adaptive_summarized_and_never_enabled() {
    for model in [
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
        "claude-fable-5-1",
        "claude-opus-4-8",
        "claude-opus-4-7",
    ] {
        let b = thinking_body(model, |c| c, None);
        assert_eq!(
            b["thinking"],
            json!({"type": "adaptive", "display": "summarized"}),
            "{model}"
        );
        assert!(b.get("output_config").is_none(), "{model}: {b}");
        assert_eq!(b["max_tokens"], 16_000, "{model}");
        assert!(!b.to_string().contains("budget_tokens"), "{model}");
    }
}

#[test]
fn effort_reaches_output_config_not_the_thinking_object() {
    let b = thinking_body(
        "claude-opus-4-8",
        |c| c.with_effort("XHigh").with_thinking_budget_tokens(4096),
        None,
    );
    assert_eq!(b["output_config"], json!({"effort": "xhigh"}));
    assert!(b["thinking"].get("effort").is_none(), "{b}");
    assert!(b["thinking"].get("budget_tokens").is_none(), "{b}");
    // 4.6 has no xhigh, so it is lowered to high instead of 400ing.
    let b = thinking_body("claude-sonnet-4-6", |c| c.with_effort("xhigh"), None);
    assert_eq!(b["output_config"]["effort"], "high");
}

#[test]
fn sonnet_4_6_still_uses_adaptive_not_deprecated_budget() {
    let b = thinking_body(
        "claude-sonnet-4-6",
        |c| c.with_thinking_budget_tokens(5000),
        None,
    );
    assert_eq!(b["thinking"]["type"], "adaptive");
    assert!(b["thinking"].get("budget_tokens").is_none(), "{b}");
}

#[test]
fn manual_models_send_enabled_with_budget_below_max_tokens() {
    for model in [
        "claude-opus-4-5-20251101",
        "claude-sonnet-4-5-20250929",
        "claude-haiku-4-5-20251001",
        "claude-opus-4-1-20250805",
    ] {
        let b = thinking_body(model, |c| c.with_thinking_budget_tokens(6000), None);
        assert_eq!(b["thinking"]["type"], "enabled", "{model}");
        assert_eq!(b["thinking"]["budget_tokens"], 6000, "{model}");
        assert!(b["max_tokens"].as_u64().unwrap() > 6000, "{model}: {b}");
        assert!(b["thinking"].get("display").is_none(), "{model}");
    }
    // Default budget when none is configured.
    let b = thinking_body("claude-sonnet-4-5", |c| c, None);
    assert_eq!(
        b["thinking"],
        json!({"type": "enabled", "budget_tokens": 8192})
    );
    assert!(b["max_tokens"].as_u64().unwrap() > 8192);
    // Only Opus 4.5 takes effort among the manual models.
    let b = thinking_body("claude-opus-4-5-20251101", |c| c.with_effort("max"), None);
    assert_eq!(b["output_config"]["effort"], "high");
    let b = thinking_body("claude-haiku-4-5", |c| c.with_effort("high"), None);
    assert!(b.get("output_config").is_none(), "{b}");
}

#[test]
fn manual_budget_is_kept_below_an_explicit_max_output_tokens() {
    let b = thinking_body(
        "claude-sonnet-4-5",
        |c| c.with_thinking_budget_tokens(8000),
        Some(4096),
    );
    assert_eq!(b["max_tokens"], 4096);
    assert!(
        b["thinking"]["budget_tokens"].as_u64().unwrap() < 4096,
        "{b}"
    );
    assert!(
        b["thinking"]["budget_tokens"].as_u64().unwrap() >= 1024,
        "{b}"
    );
}

#[test]
fn models_without_thinking_send_no_thinking_fields() {
    for model in [
        "claude-3-5-sonnet-20241022",
        "claude-3-haiku-20240307",
        "model",
        "gpt-5",
    ] {
        let b = thinking_body(
            model,
            |c| c.with_effort("high").with_thinking_budget_tokens(4096),
            None,
        );
        assert!(b.get("thinking").is_none(), "{model}: {b}");
        assert!(b.get("output_config").is_none(), "{model}: {b}");
        assert_eq!(b["max_tokens"], 4096, "{model}");
    }
}

#[test]
fn disabled_thinking_uses_each_models_off_switch() {
    let b = thinking_body("claude-opus-5", |c| c.with_thinking_disabled(), None);
    assert_eq!(b["thinking"], json!({"type": "disabled"}));
    let b = thinking_body("claude-sonnet-5-5", |c| c.with_thinking_disabled(), None);
    assert_eq!(b["thinking"], json!({"type": "between_tools"}));
    let b = thinking_body("claude-opus-5-5", |c| c.with_thinking_disabled(), None);
    assert!(b.get("thinking").is_none(), "{b}");
    let b = thinking_body("claude-haiku-4-5", |c| c.with_thinking_disabled(), None);
    assert!(b.get("thinking").is_none(), "{b}");
}

#[test]
fn manual_thinking_is_skipped_when_tool_loop_assistant_has_no_thinking_block() {
    let client =
        AnthropicCompatClient::new("key", "claude-sonnet-4-5", "https://api.anthropic.com");
    let tool_turn = |first: Value| {
        vec![
            thinking_user("go"),
            json!({"role": "assistant", "content": [first, {"type": "tool_use", "id": "t1", "name": "read", "input": {}}]}),
            json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}]}),
        ]
    };
    let plain = request_body(
        &client,
        tool_turn(json!({"type": "text", "text": "x"})),
        vec![],
        None,
    );
    assert!(plain.get("thinking").is_none(), "{plain}");
    let signed = request_body(
        &client,
        tool_turn(json!({"type": "thinking", "thinking": "t", "signature": "sig"})),
        vec![],
        None,
    );
    assert_eq!(signed["thinking"]["type"], "enabled", "{signed}");
    assert_eq!(signed["messages"][1]["content"][0]["signature"], "sig");
}

#[test]
fn signed_thinking_replay_is_preserved_with_adaptive_thinking_on() {
    let client = AnthropicCompatClient::new("key", "claude-opus-4-8", "https://api.anthropic.com");
    let messages = vec![
        thinking_user("go"),
        json!({"role": "assistant", "content": [
            {"type": "thinking", "thinking": "plan", "signature": "sig"},
            {"type": "tool_use", "id": "t1", "name": "read", "input": {}}
        ]}),
        json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}]}),
    ];
    let b = request_body(&client, messages, vec![], None);
    assert_eq!(b["thinking"]["type"], "adaptive");
    assert_eq!(b["messages"][1]["content"][0]["type"], "thinking");
    assert_eq!(b["messages"][1]["content"][0]["signature"], "sig");
}
