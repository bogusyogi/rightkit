use super::capacity::{measure_image_projection, measure_o200k_base, IMAGE_TOKEN_COST};
use super::wire::{is_incomplete_finish_reason, validate_complete_tool_calls};
use super::*;

struct FederatingAuthority {
    inputs: Mutex<Vec<RequestAuthorityInputV1>>,
    reuse_authorization: bool,
}

impl RequestAuthorityV1 for FederatingAuthority {
    fn authorize(
        &self,
        input: RequestAuthorityInputV1,
    ) -> Result<RequestAuthorityResponseV1, RequestAuthorityErrorV1> {
        let mut final_body = input.draft_body.clone();
        final_body["context"] =
            serde_json::json!({"federated": "héllo", "generation": input.identity.generation});
        let authorization_id = if self.reuse_authorization {
            "fixed".into()
        } else {
            format!("authority-{}", input.identity.generation)
        };
        self.inputs.lock().unwrap().push(input);
        Ok(RequestAuthorityResponseV1 {
            authorization_id,
            final_body,
        })
    }
}

fn binding(reuse_authorization: bool) -> (RequestAuthorityBindingV1, Arc<FederatingAuthority>) {
    let authority = Arc::new(FederatingAuthority {
        inputs: Mutex::new(Vec::new()),
        reuse_authorization,
    });
    let identity = ProviderRequestIdentityV1 {
        session_id: "session".into(),
        task_id: "task".into(),
        request_id: "request".into(),
        generation: 4,
    };
    (
        RequestAuthorityBindingV1::new(identity, authority.clone()),
        authority,
    )
}

fn profile(route: &str) -> CapacityProfileV1 {
    CapacityProfileV1::new(8192, 128, "model", route, Some("catalog-v1".into()))
}

#[test]
fn sealed_reasoning_is_not_counted_as_prose() {
    use super::capacity::{measure_o200k_base, project_sealed_reasoning};
    // Random base64, as sealed content is (xorshift64).
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let blob: String = (0..60_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            char::from(
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
                    [(state % 64) as usize],
            )
        })
        .collect();
    let body = serde_json::json!({"input": [
        {"type": "reasoning", "encrypted_content": blob},
        {"type": "message", "content": blob.get(..300)},
    ]})
    .to_string();
    let (projected, sealed) = project_sealed_reasoning(&body);
    assert_eq!(sealed, 11_250);
    assert!(!projected.contains(&blob) && projected.contains(&blob[..300]));
    assert!(measure_o200k_base(&body) > 3 * (measure_o200k_base(&projected) + sealed));
}

#[test]
fn a_key_in_the_draft_or_in_the_added_context_is_masked() {
    struct AddsContext;
    impl RequestAuthorityV1 for AddsContext {
        fn authorize(
            &self,
            input: RequestAuthorityInputV1,
        ) -> Result<RequestAuthorityResponseV1, RequestAuthorityErrorV1> {
            let mut final_body = input.draft_body;
            final_body["messages"][0]["content"] = format!(
                "{} context sk-{}",
                final_body["messages"][0]["content"].as_str().unwrap(),
                "FAKECTX".repeat(4)
            )
            .into();
            Ok(RequestAuthorityResponseV1 {
                authorization_id: "opaque".into(),
                final_body,
            })
        }
    }
    let binding = RequestAuthorityBindingV1::new(
        ProviderRequestIdentityV1 {
            session_id: "session".into(),
            task_id: "task".into(),
            request_id: "request".into(),
            generation: 1,
        },
        Arc::new(AddsContext),
    );
    let draft = serde_json::json!({"model": "model", "messages": [
            {"role": "user", "content": format!("sk-{}", "FAKE".repeat(8))}]});
    let prepared =
        prepare_authorized_request(draft, profile("route"), 1, None, Some(&binding), false)
            .unwrap();
    let sent = String::from_utf8(prepared.bytes.to_vec()).unwrap();
    assert!(!sent.contains("FAKE"), "{sent}");
    assert_eq!(sent.matches("[[CR_SECRET_APIKEY_REDACTED]]").count(), 2);
}

#[test]
fn federated_final_body_is_exact_measured_digest_source() {
    let (binding, authority) = binding(false);
    let draft =
        serde_json::json!({"model": "model", "messages": [{"role": "user", "content": "draft"}]});
    let prepared = prepare_authorized_request(
        draft.clone(),
        profile("route"),
        1,
        Some(9),
        Some(&binding),
        false,
    )
    .unwrap();
    let mut final_body = draft.clone();
    final_body["context"] = serde_json::json!({"federated": "héllo", "generation": 4});
    assert_eq!(prepared.bytes, serde_json::to_vec(&final_body).unwrap());
    assert_ne!(prepared.bytes, serde_json::to_vec(&draft).unwrap());
    assert_eq!(
        prepared.body_digest,
        rightkit_fs::digest::sha256_bytes(&prepared.bytes)
    );
    assert_eq!(
        prepared.measured_tokens,
        Some((prepared.bytes.len() as u64).div_ceil(4))
    );
    assert_eq!(prepared.authorization_id.as_deref(), Some("authority-4"));
    assert_eq!(
        prepared.authority_state,
        RequestAuthorityStateV1::Authorized
    );
    let inputs = authority.inputs.lock().unwrap();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].capacity_profile.window_tokens, 8192);
    assert_eq!(inputs[0].capacity_profile.reserve_tokens, 128);
    assert_eq!(
        inputs[0].capacity_profile.catalog_revision.as_deref(),
        Some("catalog-v1")
    );
    assert_eq!(inputs[0].identity, prepared.request_identity.unwrap());
    assert_eq!(inputs[0].draft_body, draft);
}

#[test]
fn changed_continuation_and_fallback_get_fresh_authority_and_profile() {
    let (binding, authority) = binding(false);
    let draft = serde_json::json!({"model": "model"});
    let first = prepare_authorized_request(
        draft.clone(),
        profile("primary"),
        1,
        None,
        Some(&binding),
        false,
    )
    .unwrap();
    let mut changed = draft.clone();
    changed["messages"] = serde_json::json!([{"role": "user", "content": "continue"}]);
    let continuation =
        prepare_authorized_request(changed, profile("primary"), 1, None, Some(&binding), true)
            .unwrap();
    let fallback =
        prepare_authorized_request(draft, profile("fallback"), 1, None, Some(&binding), false)
            .unwrap();
    assert_ne!(first.authorization_id, continuation.authorization_id);
    assert_ne!(first.body_digest, continuation.body_digest);
    assert_ne!(continuation.authorization_id, fallback.authorization_id);
    let inputs = authority.inputs.lock().unwrap();
    assert_eq!(inputs.len(), 3);
    assert!(inputs[1].continuation);
    assert_eq!(inputs[1].identity.generation, 5);
    assert_eq!(inputs[2].capacity_profile.route_id, "fallback");
}

#[test]
fn changed_continuation_without_authority_is_typed_denial() {
    let draft = serde_json::json!({"model": "model"});
    let ordinary =
        prepare_authorized_request(draft.clone(), profile("route"), 1, None, None, false).unwrap();
    assert_eq!(
        ordinary.authority_state,
        RequestAuthorityStateV1::Unavailable
    );
    assert!(ordinary.authorization_id.is_none());
    assert!(ordinary.request_identity.is_none());
    assert!(matches!(
        prepare_authorized_request(draft, profile("route"), 1, None, None, true),
        Err(ProviderError::Authority(
            RequestAuthorityErrorV1::ContinuationReauthorizationRequired
        ))
    ));
}

#[test]
fn changed_draft_rejects_reused_authorization_identity() {
    let (binding, _) = binding(true);
    let draft = serde_json::json!({"model": "model"});
    prepare_authorized_request(
        draft.clone(),
        profile("route"),
        1,
        None,
        Some(&binding),
        false,
    )
    .unwrap();
    assert!(matches!(
        prepare_authorized_request(draft, profile("route"), 1, None, Some(&binding), true),
        Err(ProviderError::Authority(
            RequestAuthorityErrorV1::InvalidResponse { .. }
        ))
    ));
}

#[test]
fn authority_denial_and_final_insertion_over_budget_stop_preparation() {
    struct Deny;
    impl RequestAuthorityV1 for Deny {
        fn authorize(
            &self,
            _: RequestAuthorityInputV1,
        ) -> Result<RequestAuthorityResponseV1, RequestAuthorityErrorV1> {
            Err(RequestAuthorityErrorV1::Denied {
                reason: "context changed".into(),
            })
        }
    }
    let (binding, _) = binding(false);
    let denied = RequestAuthorityBindingV1::new(binding.identity.clone(), Arc::new(Deny));
    let draft = serde_json::json!({"model": "model"});
    assert!(matches!(
        prepare_authorized_request(
            draft.clone(),
            profile("route"),
            1,
            None,
            Some(&denied),
            false
        ),
        Err(ProviderError::Authority(
            RequestAuthorityErrorV1::Denied { .. }
        ))
    ));
    let tiny = CapacityProfileV1::new(8, 0, "model", "route", None);
    let draft_only = prepare_authorized_request(draft.clone(), tiny.clone(), 1, None, None, false);
    assert!(
        draft_only.is_ok(),
        "negative control: draft fits before federation"
    );
    assert!(matches!(
        prepare_authorized_request(draft, tiny, 1, None, Some(&binding), false),
        Err(ProviderError::Capacity(
            super::capacity::CapacityError::FinalInsertionOverBudget { .. }
        ))
    ));
}

/// A real loopback answer with the given status and `Retry-After` header, read back through
/// the provider's own send path. The server accepts one connection only.
async fn response_with(
    status: u16,
    retry_after: Option<&str>,
) -> crate::agent_providers::http::ProviderHttpResponse {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let header = retry_after
        .map(|value| format!("Retry-After: {value}\r\n"))
        .unwrap_or_default();
    let answer =
        format!("HTTP/1.1 {status} Test\r\nContent-Length: 0\r\n{header}Connection: close\r\n\r\n");
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = vec![0u8; 8192];
        let _ = socket.read(&mut request).await;
        let _ = socket.write_all(answer.as_bytes()).await;
    });
    let http = crate::agent_providers::http::provider_client(
        &endpoint,
        crate::agent_providers::http::Route::NoProxy,
    );
    let response =
        crate::agent_providers::http::send(&http, rightkit_http::Request::post(endpoint.clone()))
            .await
            .unwrap();
    server.await.unwrap();
    response
}

#[tokio::test]
async fn honors_retry_after_seconds_on_429() {
    let resp = response_with(429, Some("2")).await;
    assert_eq!(retry::retry_after_secs(&resp), Some(2));
}

#[tokio::test]
async fn caps_retry_after_at_60_seconds() {
    let resp = response_with(429, Some("9999")).await;
    assert_eq!(
        retry::retry_after_secs(&resp),
        Some(retry::MAX_RETRY_AFTER_SECS)
    );
}

#[tokio::test]
async fn no_retry_after_header_returns_none() {
    let resp = response_with(429, None).await;
    assert_eq!(retry::retry_after_secs(&resp), None);
}

#[tokio::test]
async fn non_429_status_returns_none_even_with_header() {
    let resp = response_with(503, Some("5")).await;
    assert_eq!(retry::retry_after_secs(&resp), None);
}

#[tokio::test]
async fn unparseable_retry_after_returns_none() {
    let resp = response_with(429, Some("not-a-number")).await;
    assert_eq!(retry::retry_after_secs(&resp), None);
}

#[test]
fn direct_request_uses_only_validated_auth_and_public_headers() {
    let client = OpenAiCompatClient::new_direct(
        "model",
        "https://direct.example/v1",
        Some(("Authorization".into(), "Bearer sentinel".into())),
        BTreeMap::from([("x-tenant".into(), "workspace".into())]),
        &["127.0.0.1:443".parse().unwrap()],
    );
    let request = client.request_builder("https://direct.example/v1/chat/completions");
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(header("authorization"), Some("Bearer sentinel"));
    assert_eq!(header("x-tenant"), Some("workspace"));
    assert!(header("http-referer").is_none());
}

fn user_message() -> serde_json::Value {
    serde_json::json!({"role": "user", "content": "think carefully"})
}

fn system_message() -> serde_json::Value {
    serde_json::json!({"role": "system", "content": "stable instructions"})
}

fn tool_def() -> serde_json::Value {
    serde_json::json!({
        "type": "function",
        "function": {
            "name": "read_file",
            "description": "read",
            "parameters": {"type": "object"}
        }
    })
}

/// The chat-completions request body for these messages and tools.
fn chat_body(
    client: &OpenAiCompatClient,
    wire_messages: Vec<serde_json::Value>,
    tools: Vec<serde_json::Value>,
) -> serde_json::Value {
    chat_body_with(
        client,
        wire_messages,
        tools,
        &ProviderRequestMetadata::default(),
    )
}

fn chat_body_with(
    client: &OpenAiCompatClient,
    wire_messages: Vec<serde_json::Value>,
    tools: Vec<serde_json::Value>,
    metadata: &ProviderRequestMetadata,
) -> serde_json::Value {
    serde_json::to_value(client.build_chat_request(wire_messages, tools, metadata)).unwrap()
}

/// The Codex Responses request body for these messages and tools.
fn codex_body(
    client: &OpenAiCompatClient,
    wire_messages: Vec<serde_json::Value>,
    tools: Vec<serde_json::Value>,
) -> serde_json::Value {
    client.build_codex_request_body(wire_messages, tools, &ProviderRequestMetadata::default())
}

fn codex_body_with(
    client: &OpenAiCompatClient,
    wire_messages: Vec<serde_json::Value>,
    tools: Vec<serde_json::Value>,
    metadata: &ProviderRequestMetadata,
) -> serde_json::Value {
    client.build_codex_request_body(wire_messages, tools, metadata)
}

#[test]
fn effort_serializes_as_reasoning_object_not_legacy_top_level_effort() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "http://127.0.0.1").with_effort("HIGH");

    let body = chat_body(&client, vec![user_message()], Vec::new());

    assert_eq!(body["reasoning"]["effort"], "high");
    assert!(body.get("effort").is_none(), "{body}");
}

#[test]
fn a_request_without_a_chosen_effort_asks_for_medium() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "http://127.0.0.1");

    let body = chat_body(&client, vec![user_message()], Vec::new());

    assert_eq!(body["reasoning"]["effort"], "medium");
}

#[test]
fn explicit_reasoning_budget_overrides_effort() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "http://127.0.0.1")
        .with_effort("high")
        .with_reasoning_budget_tokens(2048);

    let body = chat_body(&client, vec![user_message()], Vec::new());

    assert_eq!(body["reasoning"]["max_tokens"], 2048);
    assert!(body["reasoning"].get("effort").is_none(), "{body}");
}

#[test]
fn disable_thinking_serializes_reasoning_none() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "http://127.0.0.1")
        .with_effort("high")
        .with_reasoning_disabled();

    let body = chat_body(&client, vec![user_message()], Vec::new());

    assert_eq!(body["reasoning"]["effort"], "none");
    assert!(body["reasoning"].get("max_tokens").is_none(), "{body}");
}

#[test]
fn completion_tokens_are_uncapped_by_default() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "https://openrouter.ai/api/v1");

    let body = chat_body(&client, vec![user_message()], Vec::new());

    assert!(body.get("max_completion_tokens").is_none(), "{body}");
}

#[test]
fn output_limit_finish_reasons_are_never_treated_as_complete() {
    for reason in ["length", "max_tokens", "max_output_tokens", "token_limit"] {
        assert!(is_incomplete_finish_reason(reason), "{reason}");
    }
    for reason in ["stop", "tool_calls", "end_turn"] {
        assert!(!is_incomplete_finish_reason(reason), "{reason}");
    }
}

#[test]
fn malformed_or_duplicate_tool_calls_are_rejected_before_dispatch() {
    // Adapted-to-Rust from Gemini CLI local-executor.test.ts
    // `processFunctionCalls`: each dispatchable invocation needs one,
    // unique call ID; the host app checks this at provider boundary.
    let duplicate = vec![
        rightkit_agent_engine_protocol::ToolCall {
            extra_content: None,
            id: "call-1".into(),
            name: "read_file".into(),
            arguments_json: "{}".into(),
        },
        rightkit_agent_engine_protocol::ToolCall {
            extra_content: None,
            id: "call-1".into(),
            name: "write_file".into(),
            arguments_json: "{}".into(),
        },
    ];
    assert!(validate_complete_tool_calls(&duplicate).is_err());
    let malformed = vec![rightkit_agent_engine_protocol::ToolCall {
        extra_content: None,
        id: "call-2".into(),
        name: "read_file".into(),
        arguments_json: "{\"path\":".into(),
    }];
    assert!(validate_complete_tool_calls(&malformed).is_err());

    let complete = vec![
        rightkit_agent_engine_protocol::ToolCall {
            extra_content: None,
            id: "call-3".into(),
            name: "read_file".into(),
            arguments_json: r#"{"path":"Cargo.toml"}"#.into(),
        },
        rightkit_agent_engine_protocol::ToolCall {
            extra_content: None,
            id: "call-4".into(),
            name: "write_file".into(),
            arguments_json: r#"{"path":"notes.txt","content":"ok"}"#.into(),
        },
    ];
    assert!(validate_complete_tool_calls(&complete).is_ok());
}

#[test]
fn request_byte_accounting_matches_exact_wire_serializer() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "https://openrouter.ai/api/v1");
    let messages = vec![user_message()];
    let metadata = ProviderRequestMetadata::default();
    let expected =
        serde_json::to_vec(&client.build_chat_request(messages.clone(), Vec::new(), &metadata))
            .unwrap()
            .len();

    assert_eq!(
        client
            .request_body_bytes(messages, Vec::new(), &metadata)
            .unwrap(),
        expected
    );
}

#[test]
fn codex_route_uses_responses_shape_not_chat_completions_shape() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("token", "gpt-5.6", "https://chatgpt.com/backend-api");
    assert!(client.is_codex_responses_route());
    let body = codex_body(
        &client,
        vec![
            serde_json::json!({"role":"system","content":"Be concise."}),
            serde_json::json!({"role":"user","content":"hello"}),
        ],
        vec![
            serde_json::json!({"type":"function","function":{"name":"read_file","description":"Read","parameters":{"type":"object"}}}),
        ],
    );
    assert_eq!(body["store"], false);
    assert_eq!(body["stream"], true);
    assert_eq!(body["instructions"], "Be concise.");
    assert!(
        body.get("messages").is_none(),
        "Codex must not receive chat-completions messages"
    );
    let input = body["input"].as_array().expect("input must be an array");
    assert_eq!(
        input.len(),
        1,
        "input holds only the user turn — system moved to instructions"
    );
    assert_eq!(input[0]["role"], "user");
    assert_eq!(input[0]["content"][0]["type"], "input_text");
    assert_eq!(body["tools"][0]["name"], "read_file");
    assert_eq!(body["parallel_tool_calls"], true);
}

/// CR-10: `parallel_tool_calls: true` must actually reach the wire when
/// tools are present on a capability-compatible route.
#[test]
fn parallel_tool_calls_true_is_sent_when_tools_are_present() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "https://openrouter.ai/api/v1");
    let body = chat_body(&client, vec![user_message()], vec![tool_def()]);
    assert_eq!(
        body["parallel_tool_calls"], true,
        "actual wire body: {body}"
    );
}

/// CR-10: the field must be omitted (not `false`) on a turn with no tools.
#[test]
fn parallel_tool_calls_is_omitted_when_no_tools_are_offered() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "https://openrouter.ai/api/v1");
    let body = chat_body(&client, vec![user_message()], Vec::new());
    assert!(
        body.get("parallel_tool_calls").is_none(),
        "actual wire body: {body}"
    );
}

#[test]
fn prompt_cache_control_is_added_by_default() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "https://openrouter.ai/api/v1");
    let body = chat_body(
        &client,
        vec![system_message(), user_message()],
        vec![tool_def()],
    );

    assert_eq!(
        body["messages"][0]["content"][0]["cache_control"]["type"],
        "ephemeral"
    );
    assert_eq!(body["tools"][0]["cache_control"]["type"], "ephemeral");
}

#[test]
fn official_openai_request_receives_stable_prompt_cache_key() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "gpt-5", "https://api.openai.com/v1");
    let metadata = ProviderRequestMetadata {
        stable_prefix_key: Some("session-prefix-v1".to_string()),
        max_output_tokens: None,
        ..ProviderRequestMetadata::default()
    };

    let body = chat_body_with(
        &client,
        vec![system_message(), user_message()],
        vec![tool_def()],
        &metadata,
    );

    assert_eq!(body["prompt_cache_key"], "session-prefix-v1");
    // Automatic prefix caching: no Anthropic-style markers on first-party OpenAI.
    assert!(body["messages"][0]["content"].is_string(), "{body}");
    assert!(body["tools"][0].get("cache_control").is_none(), "{body}");
}

#[test]
fn codex_late_system_message_stays_in_place_and_keeps_instructions_stable() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "gpt-6.1-sol", "https://chatgpt.com/backend-api");
    let metadata = ProviderRequestMetadata::default();
    let turn1 = codex_body_with(
        &client,
        vec![system_message(), user_message()],
        vec![tool_def()],
        &metadata,
    );
    // Turn 2: a skill hint was appended mid-conversation.
    let turn2 = codex_body_with(
        &client,
        vec![
            system_message(),
            user_message(),
            serde_json::json!({"role": "assistant", "content": "hi"}),
            serde_json::json!({"role": "system", "content": "Triggered local skills"}),
            serde_json::json!({"role": "user", "content": "again"}),
        ],
        vec![tool_def()],
        &metadata,
    );
    assert_eq!(turn1["instructions"], turn2["instructions"]);
    assert_eq!(turn1["input"][0], turn2["input"][0]);
    assert_eq!(turn2["input"][2]["role"], "developer");
    assert_eq!(
        turn2["input"][2]["content"][0]["text"],
        "Triggered local skills"
    );
}

#[test]
fn chat_request_prefix_is_identical_across_turns() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    // Cacheability: the leading system+tools bytes must not change when
    // only the conversation grows.
    let client = OpenAiCompatClient::new("key", "gpt-5", "https://api.openai.com/v1");
    let first = chat_body(
        &client,
        vec![system_message(), user_message()],
        vec![tool_def()],
    );
    let second = chat_body(
        &client,
        vec![
            system_message(),
            user_message(),
            serde_json::json!({"role": "assistant", "content": "hi"}),
            serde_json::json!({"role": "user", "content": "again"}),
        ],
        vec![tool_def()],
    );
    assert_eq!(first["tools"], second["tools"]);
    assert_eq!(first["messages"][0], second["messages"][0]);
    assert_eq!(first["messages"][1], second["messages"][1]);
}

#[test]
fn compatible_provider_does_not_receive_openai_only_cache_key() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "https://openrouter.ai/api/v1");
    let metadata = ProviderRequestMetadata {
        stable_prefix_key: Some("session-prefix-v1".to_string()),
        max_output_tokens: None,
        ..ProviderRequestMetadata::default()
    };

    let body = chat_body_with(
        &client,
        vec![system_message(), user_message()],
        vec![tool_def()],
        &metadata,
    );

    assert!(body.get("prompt_cache_key").is_none(), "{body}");
}

#[test]
fn request_metadata_enforces_per_call_output_ceiling() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("key", "model", "https://openrouter.ai/api/v1");
    let metadata = ProviderRequestMetadata {
        stable_prefix_key: None,
        max_output_tokens: Some(32_768),
        ..ProviderRequestMetadata::default()
    };
    let body = chat_body_with(
        &client,
        vec![system_message(), user_message()],
        vec![],
        &metadata,
    );
    assert_eq!(body["max_completion_tokens"], 32_768);
}

/// CQ-06: the shared OnceLock BPE must return byte-identical counts to a
/// freshly constructed encoder — reuse changes cost, not semantics.
#[test]
fn measure_o200k_base_cached_matches_fresh_construction() {
    let text = "fn main() { println!(\"hello\"); }".repeat(200);
    let fresh = tiktoken_rs::o200k_base()
        .unwrap()
        .encode_ordinary(&text)
        .len() as u64;
    assert_eq!(measure_o200k_base(&text), fresh);
    assert_eq!(
        measure_o200k_base(&text),
        fresh,
        "second call reuses the shared BPE"
    );
}

#[test]
fn admit_counts_each_inline_image_once_not_its_base64_bytes() {
    let b64 = "QUJD".repeat(50_000);
    let body = serde_json::json!({"messages":[{"content":[
        {"type":"image_url","image_url":{"url":format!("data:image/png;base64,{b64}")}},
        {"type":"image","source":{"type":"base64","media_type":"image/png","data":b64}}
    ]}]})
    .to_string();
    let (projected, count) = super::capacity::project_inline_images(&body);
    assert_eq!(count, 2);
    assert!(!projected.contains("QUJDQUJD"));
    let measured = measure_image_projection(&projected, count);
    assert!(measured < 2 * IMAGE_TOKEN_COST + 200, "measured {measured}");
}

#[test]
fn tool_description_is_bounded_at_serialization_on_a_char_boundary() {
    let long = "é".repeat(MAX_TOOL_DESCRIPTION_BYTES);
    let function = serde_json::json!({"description": long});
    let bounded = bounded_tool_description(&function);
    let text = bounded.as_str().unwrap();
    assert!(text.len() < MAX_TOOL_DESCRIPTION_BYTES + 80);
    assert!(text.contains("description truncated"));
    let short = bounded_tool_description(&serde_json::json!({"description": "read"}));
    assert_eq!(short, "read");
}

#[test]
fn failed_tool_message_is_marked_and_flag_key_is_stripped_for_chat() {
    let mut messages = vec![
        serde_json::json!({"role":"tool","tool_call_id":"a","content":"boom","is_error":true}),
        serde_json::json!({"role":"tool","tool_call_id":"b","content":"fine"}),
    ];
    mark_failed_tool_messages(&mut messages);
    assert_eq!(messages[0]["content"], "[tool error] boom");
    assert!(messages[0].get("is_error").is_none());
    assert_eq!(messages[1]["content"], "fine");
}

fn token_with(payload: &serde_json::Value) -> String {
    let body = rightkit_crypto::base64url_encode(payload.to_string().as_bytes());
    format!("e30.{body}.sig")
}

#[test]
fn reads_the_account_id_claim_through_the_owner_decoder() {
    let payload = serde_json::json!({
        (OPENAI_JWT_CLAIM_PATH): { "chatgpt_account_id": "acct_123" }
    });
    assert_eq!(
        openai_account_id_from_token(&token_with(&payload)).as_deref(),
        Some("acct_123")
    );
}

/// Inputs the retired hand-rolled decoder accepted: padded base64url, the standard alphabet and
/// a final character with non-zero unused bits must still decode.
#[test]
fn keeps_accepting_padded_standard_alphabet_and_noncanonical_segments() {
    // Pick a payload whose base64url text contains `-` or `_` (so the standard alphabet differs)
    // and whose length is not a multiple of 4 (so padding and unused bits exist).
    let url = (1..64)
        .map(|n| {
            serde_json::json!({
                (OPENAI_JWT_CLAIM_PATH): {
                    "chatgpt_account_id": "acct_123",
                    "pad": "?>".repeat(n)
                }
            })
        })
        .map(|payload| rightkit_crypto::base64url_encode(payload.to_string().as_bytes()))
        .find(|text| (text.contains('-') || text.contains('_')) && text.len() % 4 != 0)
        .expect("a fixture with both properties exists");
    // Padded.
    let mut padded = url.clone();
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    assert_eq!(
        openai_account_id_from_token(&format!("h.{padded}.s")).as_deref(),
        Some("acct_123")
    );
    // Standard alphabet (the "?>?>" run produces `/` and `+` positions).
    let std_alpha = url.replace('-', "+").replace('_', "/");
    assert_ne!(std_alpha, url, "fixture must exercise the +/ alphabet");
    assert_eq!(
        openai_account_id_from_token(&format!("h.{std_alpha}.s")).as_deref(),
        Some("acct_123")
    );
    // Non-canonical last character: set the unused low bits.
    const URL: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut noncanonical = url.clone();
    let tail_bits = match noncanonical.len() % 4 {
        2 => Some(0b00_1111u8),
        3 => Some(0b00_0011u8),
        _ => None,
    };
    if let Some(bits) = tail_bits {
        let last = noncanonical.pop().unwrap();
        let value = URL.find(last).unwrap() as u8 | bits;
        noncanonical.push(URL.as_bytes()[value as usize] as char);
        assert_ne!(noncanonical, url);
        assert!(
            rightkit_crypto::base64url_decode(&noncanonical).is_err(),
            "the owner alone is strict"
        );
    }
    assert_eq!(
        openai_account_id_from_token(&format!("h.{noncanonical}.s")).as_deref(),
        Some("acct_123")
    );
}

/// The segment decoder itself, over every payload length 1..=40 bytes (so every final-group shape): padded,
/// standard-alphabet and non-canonical-tail spellings decode to the original bytes, and the shapes no base64 text
/// can have, or characters outside both alphabets, are refused.
#[test]
fn jwt_segment_decoder_accepts_the_retired_spellings_and_refuses_the_rest() {
    const URL: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    for n in 1..=40usize {
        let bytes: Vec<u8> = (0..n)
            .map(|i| (i as u8).wrapping_mul(37).wrapping_add(n as u8) ^ 0xA5)
            .collect();
        let canonical = rightkit_crypto::base64url_encode(&bytes);
        assert_eq!(
            decode_jwt_segment(&canonical).unwrap(),
            bytes,
            "canonical, {n} bytes"
        );
        let mut padded = canonical.clone();
        while !padded.len().is_multiple_of(4) {
            padded.push('=');
        }
        assert_eq!(
            decode_jwt_segment(&padded).unwrap(),
            bytes,
            "padded, {n} bytes"
        );
        let standard = canonical.replace('-', "+").replace('_', "/");
        assert_eq!(
            decode_jwt_segment(&standard).unwrap(),
            bytes,
            "standard alphabet, {n} bytes"
        );
        // Set every unused low bit of the last character: the owner alone refuses it, the segment decoder keeps it.
        let unused = match canonical.len() % 4 {
            2 => 0b00_1111u8,
            3 => 0b00_0011u8,
            _ => 0,
        };
        if unused != 0 {
            let mut tail = canonical.clone();
            let last = tail.pop().unwrap();
            tail.push(URL.as_bytes()[(URL.find(last).unwrap() as u8 | unused) as usize] as char);
            assert!(
                rightkit_crypto::base64url_decode(&tail).is_err(),
                "the owner alone is strict, {n} bytes"
            );
            assert_eq!(
                decode_jwt_segment(&tail).unwrap(),
                bytes,
                "non-canonical tail, {n} bytes"
            );
        }
    }
    // Fixed vector over the two characters the alphabets disagree on: 0xfb 0xff is `-_8` (URL-safe) and `+/8=`
    // (standard), 0xfb 0xff 0xbf is `-_-_` and `+/+/`. Every spelling, and a mix of the two alphabets, decodes.
    for text in ["-_8", "+/8", "+/8=", "-/8", "+_8==", "-_8="] {
        assert_eq!(decode_jwt_segment(text), Some(vec![0xfb, 0xff]), "{text}");
    }
    for text in ["-_-_", "+/+/", "+_-/", "-_-_="] {
        assert_eq!(
            decode_jwt_segment(text),
            Some(vec![0xfb, 0xff, 0xbf]),
            "{text}"
        );
    }
    assert_eq!(decode_jwt_segment(""), Some(Vec::new()));
    assert_eq!(
        decode_jwt_segment("A"),
        None,
        "one character is not a base64 length"
    );
    assert_eq!(decode_jwt_segment("AAAAA"), None);
    assert_eq!(
        decode_jwt_segment("aGk!"),
        None,
        "a character outside both alphabets"
    );
    assert_eq!(decode_jwt_segment("aG=k"), None, "padding inside the text");
}

#[test]
fn malformed_or_claimless_tokens_yield_none() {
    assert_eq!(openai_account_id_from_token("not-a-jwt"), None);
    assert_eq!(openai_account_id_from_token("a.!!!.c"), None);
    assert_eq!(
        openai_account_id_from_token(&token_with(&serde_json::json!({"sub": "x"}))),
        None
    );
}
