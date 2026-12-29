
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// The Codex Responses stream for a response, with a fixed model key.
fn codex_stream(
    response: crate::agent_providers::http::ProviderHttpResponse,
) -> ProviderResponseStream {
    codex_responses_event_stream(response, "test-model".to_string())
}

#[test]
fn codex_responses_events_accumulate_text_tool_usage_without_credentials() {
    let mut accum = CodexStreamAccum::default();
    apply_codex_event(
        serde_json::json!({"type":"response.output_text.delta","delta":"hello"}),
        &mut accum,
    )
    .unwrap();
    apply_codex_event(
            serde_json::json!({"type":"response.output_item.added","item":{"type":"function_call","id":"fc-item-1","call_id":"call-1","name":"read_file"}}),
            &mut accum,
        )
        .unwrap();
    apply_codex_event(
            serde_json::json!({"type":"response.function_call_arguments.delta","item_id":"fc-item-1","delta":"{}"}),
            &mut accum,
        )
        .unwrap();
    apply_codex_event(
            serde_json::json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":4,"output_tokens":2,"input_token_details":{"cached_tokens":1}}}}),
            &mut accum,
        )
        .unwrap();
    assert_eq!(accum.text, "hello");
    assert_eq!(accum.tool_calls["call-1"].0, "read_file");
    assert_eq!(accum.tool_calls["call-1"].1, "{}");
    assert_eq!(
        (
            accum.prompt_tokens,
            accum.completion_tokens,
            accum.cache_read_tokens
        ),
        (3, 2, 1)
    );
    assert!(accum.got_terminal);
}

#[test]
fn responses_usage_normalizes_inclusive_input_and_reads_reasoning() {
    // Realistic Responses API `response.completed` usage block.
    let mut accum = CodexStreamAccum::default();
    apply_codex_event(
        serde_json::json!({"type":"response.completed","response":{"status":"completed","usage":{
                "input_tokens":2006,"input_tokens_details":{"cached_tokens":1920},
                "output_tokens":300,"output_tokens_details":{"reasoning_tokens":192},
                "total_tokens":2306}}}),
        &mut accum,
    )
    .unwrap();
    assert_eq!(accum.prompt_tokens, 86, "uncached input only");
    assert_eq!(accum.cache_read_tokens, 1920);
    assert_eq!(accum.completion_tokens, 300);
    assert_eq!(accum.reasoning_tokens, 192);
}

#[test]
fn chat_completions_usage_fixture_normalizes_cached_and_reasoning() {
    let usage: crate::agent_providers::client::wire::UsageSummary = serde_json::from_str(
        r#"{"prompt_tokens":2006,"completion_tokens":300,"total_tokens":2306,
                "prompt_tokens_details":{"cached_tokens":1920,"audio_tokens":0},
                "completion_tokens_details":{"reasoning_tokens":192,"audio_tokens":0,
                  "accepted_prediction_tokens":0,"rejected_prediction_tokens":0}}"#,
    )
    .unwrap();
    let n = usage.normalize();
    assert_eq!(
        (n.input_tokens, n.cache_read_tokens, n.cache_creation_tokens),
        (86, 1920, 0)
    );
    assert_eq!((n.output_tokens, n.reasoning_tokens), (300, 192));
}

#[test]
fn anthropic_style_gateway_usage_passes_through_unchanged() {
    let usage: crate::agent_providers::client::wire::UsageSummary = serde_json::from_str(
        r#"{"prompt_tokens":12,"completion_tokens":40,
                "cache_read_input_tokens":1000,"cache_creation_input_tokens":200}"#,
    )
    .unwrap();
    let n = usage.normalize();
    assert_eq!(
        (n.input_tokens, n.cache_read_tokens, n.cache_creation_tokens),
        (12, 1000, 200)
    );
}

#[test]
fn openrouter_cache_write_is_split_out_of_input() {
    let usage: crate::agent_providers::client::wire::UsageSummary = serde_json::from_str(
        r#"{"prompt_tokens":1500,"completion_tokens":10,
                "prompt_tokens_details":{"cached_tokens":1000,"cache_write_tokens":300}}"#,
    )
    .unwrap();
    let n = usage.normalize();
    assert_eq!(
        (n.input_tokens, n.cache_read_tokens, n.cache_creation_tokens),
        (200, 1000, 300)
    );
}

#[test]
fn prepared_admission_uses_exact_serializer_bytes_and_never_a_byte_quota() {
    let body = serde_json::json!({"model":"moonshotai/kimi-k2.6","messages":[{"role":"user","content":"héllo"}]});
    let profile = CapacityProfileV1::new(8_192, 1, "moonshotai/kimi-k2.6", "route", None);
    let (prepared, measured) = prepare_and_admit_chat_request(
        &body,
        "application/json",
        "route",
        "moonshotai/kimi-k2.6",
        None,
        PreparedModalityV1::TextOnly,
        profile,
    )
    .expect("catalog-sized body admits");
    assert_eq!(prepared.bytes, serde_json::to_vec(&body).unwrap());
    assert_eq!(prepared.content_type, "application/json");
    assert_eq!(
        prepared.body_digest,
        rightkit_fs::digest::sha256_bytes(&prepared.bytes)
    );
    assert_eq!(
        measured,
        crate::agent_providers::client::capacity::measure_o200k_base(&String::from_utf8_lossy(
            &prepared.bytes
        ))
    );
    assert_ne!(
        measured,
        (prepared.bytes.len() / 4) as u64,
        "negative control: bytes/4 is not admission"
    );
    let retry = prepared.clone();
    assert_eq!(
        retry.body_digest, prepared.body_digest,
        "identical retry retains identity"
    );
    assert_eq!(
        retry.bytes, prepared.bytes,
        "identical retry retains sent bytes"
    );
}

#[test]
fn over_budget_and_changed_continuation_fail_before_transport() {
    let body = serde_json::json!({"messages":[{"role":"user","content":"a deliberately nonempty prompt"}]});
    let profile = CapacityProfileV1::new(1, 0, "model", "route", None);
    let (prepared, _) = prepare_and_admit_chat_request(
        &body,
        "application/json",
        "route",
        "model",
        None,
        PreparedModalityV1::TextOnly,
        CapacityProfileV1::new(8_192, 0, "model", "route", None),
    )
    .unwrap();
    let gate = PreparedRequestGateV1::new(profile);
    assert!(matches!(
        gate.admit(&prepared),
        Err(CapacityError::FinalInsertionOverBudget { .. })
    ));
    assert!(matches!(
        gate.admit_continuation(&prepared, None),
        Err(CapacityError::ContinuationReauthorizationRequired)
    ));
}

async fn serve_sse(body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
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
                body.len(),
                body
            );
        socket.write_all(response.as_bytes()).await.unwrap();
    });
    endpoint
}

/// Serves `body` to every connection that arrives within a window and counts them: a resent
/// request would show up as a second connection.
async fn serve_sse_counting(body: String) -> (String, tokio::task::JoinHandle<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let served = tokio::spawn(async move {
        let mut count = 0usize;
        while let Ok(Ok((mut socket, _))) =
            tokio::time::timeout(std::time::Duration::from_millis(1500), listener.accept()).await
        {
            count += 1;
            let mut request = vec![0u8; 16 * 1024];
            let _ = socket.read(&mut request).await;
            let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
            let _ = socket.write_all(response.as_bytes()).await;
        }
        count
    });
    (endpoint, served)
}

#[tokio::test]
async fn a_stream_that_ends_after_output_is_uncertain_and_never_resent() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    // One text chunk, then the connection closes with no finish_reason and no [DONE].
    let body =
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"}}]}\n\n".to_string();
    let (endpoint, served) = serve_sse_counting(body).await;
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
    let error = client
        .complete_with_tools_metadata(vec![], vec![], &Default::default())
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            ProviderError::DeliveryUncertain {
                delivered_output: true,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        served.await.unwrap(),
        1,
        "the delivered request must not be resent"
    );
}

#[tokio::test]
async fn a_stream_that_ends_with_no_output_is_uncertain_and_never_resent() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let (endpoint, served) = serve_sse_counting(String::new()).await;
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
    let error = client
        .complete_with_tools_metadata(vec![], vec![], &Default::default())
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            ProviderError::DeliveryUncertain {
                delivered_output: false,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(
        served.await.unwrap(),
        1,
        "an empty stream is not a license to resend"
    );
}

async fn serve_sse_capturing_request(
    body: String,
) -> (String, tokio::sync::oneshot::Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (captured_tx, captured_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let read = socket.read(&mut chunk).await.unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&chunk[..read]);
            let Some(headers_end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n")
            else {
                continue;
            };
            let headers = String::from_utf8_lossy(&request[..headers_end + 4]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.split_once(':')
                        .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                })
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if request.len() >= headers_end + 4 + content_length {
                break;
            }
        }
        let _ = captured_tx.send(request);
        let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        socket.write_all(response.as_bytes()).await.unwrap();
    });
    (endpoint, captured_rx)
}

async fn codex_response(endpoint: &str) -> crate::agent_providers::http::ProviderHttpResponse {
    let http = crate::agent_providers::http::provider_client(
        endpoint,
        crate::agent_providers::http::Route::NoProxy,
    );
    crate::agent_providers::http::send(&http, rightkit_http::Request::get(endpoint))
        .await
        .unwrap()
}

#[tokio::test]
async fn codex_native_stream_yields_before_terminal_and_drop_closes_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 1024];
        let _ = socket.read(&mut request).await;
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"first\"}\n\n").await.unwrap();
        let mut byte = [0_u8; 1];
        let _ = socket.read(&mut byte).await;
        let _ = closed_tx.send(());
    });
    let response = codex_response(&endpoint).await;
    let mut stream = codex_stream(response);
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
            .await
            .expect("text delta must arrive before terminal event")
            .unwrap()
            .unwrap(),
        ProviderStreamEvent::Text(text) if text == "first"
    ));
    drop(stream);
    tokio::time::timeout(std::time::Duration::from_secs(2), closed_rx)
        .await
        .expect("drop should promptly release HTTP connection")
        .unwrap();
}

#[tokio::test]
async fn codex_native_stream_emits_validated_tool_once_and_terminal_events() {
    let body = concat!(
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"id\":\"item-1\",\"call_id\":\"call-1\",\"name\":\"read_file\"}}\n\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"item-1\",\"delta\":\"{}\"}\n\n",
            "data: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"item-1\",\"arguments\":\"{}\"}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"id\":\"item-1\",\"call_id\":\"call-1\",\"name\":\"read_file\",\"arguments\":\"{}\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":4,\"output_tokens\":2,\"input_token_details\":{\"cached_tokens\":1}}}}\n\n"
        );
    let endpoint = serve_sse(body.into()).await;
    let response = codex_response(&endpoint).await;
    let mut stream = codex_stream(response);
    let mut calls = 0;
    let mut usage = None;
    let mut finished = false;
    while let Some(event) = stream.next().await {
        match event.unwrap() {
            ProviderStreamEvent::ToolCall(call) => {
                calls += 1;
                assert_eq!(call.name, "read_file");
            }
            ProviderStreamEvent::Usage {
                prompt_tokens,
                completion_tokens,
                cache_read_tokens,
                ..
            } => usage = Some((prompt_tokens, completion_tokens, cache_read_tokens)),
            ProviderStreamEvent::Finished(Some(reason)) => {
                assert_eq!(reason, "completed");
                finished = true;
            }
            _ => {}
        }
    }
    assert_eq!(calls, 1);
    assert_eq!(usage, Some((3, 2, 1)));
    assert!(finished);
}

#[tokio::test]
async fn codex_native_stream_rejects_truncated_sse_and_malformed_function_arguments() {
    let endpoint =
        serve_sse("data: {\"type\":\"response.output_text.delta\",\"delta\":\"part".into()).await;
    let mut stream = codex_stream(codex_response(&endpoint).await);
    let mut saw_error = false;
    while let Some(event) = stream.next().await {
        if matches!(event, Err(ProviderError::Sse(_))) {
            saw_error = true;
        }
    }
    assert!(saw_error);

    let body = concat!(
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"id\":\"item-1\",\"call_id\":\"call-1\",\"name\":\"read_file\"}}\n\n",
            "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"item-1\",\"delta\":\"{bad\"}\n\n",
            "data: {\"type\":\"response.function_call_arguments.done\",\"item_id\":\"item-1\",\"arguments\":\"{bad\"}\n\n"
        );
    let endpoint = serve_sse(body.into()).await;
    let mut stream = codex_stream(codex_response(&endpoint).await);
    assert!(matches!(stream.next().await, Some(Err(_))));
}

async fn codex_collect(body: &str) -> Vec<Result<ProviderStreamEvent, ProviderError>> {
    let endpoint = serve_sse(body.into()).await;
    let mut stream = codex_stream(codex_response(&endpoint).await);
    let mut out = Vec::new();
    while let Some(event) = stream.next().await {
        out.push(event);
    }
    out
}

#[tokio::test]
async fn codex_native_tool_call_is_held_until_terminal_and_never_leaks_on_failure() {
    let body = concat!(
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"id\":\"i1\",\"call_id\":\"c1\",\"name\":\"read_file\"}}\n\n",
            "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"id\":\"i1\",\"call_id\":\"c1\",\"name\":\"read_file\",\"arguments\":\"{}\"}}\n\n",
            "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"late failure\"}}}\n\n"
        );
    let events = codex_collect(body).await;
    assert!(!events
        .iter()
        .any(|e| matches!(e, Ok(ProviderStreamEvent::ToolCall(_)))));
    assert!(matches!(
        events.last(),
        Some(Err(ProviderError::Provider(_)))
    ));
}

#[tokio::test]
async fn codex_native_response_failed_surfaces_nested_error_message() {
    let events = codex_collect(
            "data: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"code\":\"server_error\",\"message\":\"upstream exploded\"}}}\n\n",
        )
        .await;
    assert!(matches!(
        events.last(),
        Some(Err(ProviderError::Provider(m))) if m == "upstream exploded"
    ));
}

#[tokio::test]
async fn codex_native_error_event_surfaces_top_level_message() {
    let events = codex_collect("data: {\"type\":\"error\",\"message\":\"rate limited\"}\n\n").await;
    assert!(matches!(
        events.last(),
        Some(Err(ProviderError::Provider(m))) if m == "rate limited"
    ));
}

#[tokio::test]
async fn codex_native_keepalive_only_stream_hits_semantic_progress_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 1024];
        let _ = socket.read(&mut request).await;
        let _ = socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await;
        loop {
            if socket.write_all(b": keepalive\n\n").await.is_err() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });
    let response = codex_response(&endpoint).await;
    let mut stream = codex_responses_event_stream_with_deadline(
        response,
        "test-model".to_string(),
        std::time::Duration::from_millis(300),
    );
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
        .await
        .expect("deadline must fire despite keepalives");
    assert!(
        matches!(result, Some(Err(ProviderError::Network(m))) if m.contains("semantic progress"))
    );
}

#[tokio::test]
async fn codex_native_stream_preserves_incomplete_terminal_status() {
    let endpoint = serve_sse(
            "data: {\"type\":\"response.incomplete\",\"response\":{\"status\":\"incomplete\",\"usage\":{}}}\n\n".into(),
        )
        .await;
    let mut stream = codex_stream(codex_response(&endpoint).await);
    let mut finished = None;
    while let Some(event) = stream.next().await {
        if let ProviderStreamEvent::Finished(reason) = event.unwrap() {
            finished = reason;
        }
    }
    assert_eq!(finished.as_deref(), Some("incomplete"));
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

async fn codex_fixture(body: String) -> ProviderResponseStream {
    let endpoint = serve_sse(body).await;
    codex_stream(codex_response(&endpoint).await)
}

const CX_TEXT_PARTIAL: &str = r#"{"type":"response.output_text.delta","delta":"partial"}"#;
const CX_ITEM_ADDED: &str = r#"{"type":"response.output_item.added","item":{"type":"function_call","id":"item-1","call_id":"call-1","name":"write_file"}}"#;
const CX_ARGS_HEAD: &str =
    r#"{"type":"response.function_call_arguments.delta","item_id":"item-1","delta":"{\"path\":"}"#;
const CX_ARGS_TAIL: &str = r#"{"type":"response.function_call_arguments.delta","item_id":"item-1","delta":"\"out.txt\"}"}"#;
const CX_ARGS_TRUNCATED: &str = r#"{"type":"response.function_call_arguments.delta","item_id":"item-1","delta":"{\"path\":\"out"}"#;
const CX_ARGS_DONE: &str = r#"{"type":"response.function_call_arguments.done","item_id":"item-1","arguments":"{\"path\":\"out.txt\"}"}"#;
const CX_ITEM_DONE: &str = r#"{"type":"response.output_item.done","item":{"type":"function_call","id":"item-1","call_id":"call-1","name":"write_file","arguments":"{\"path\":\"out.txt\"}"}}"#;
const CX_COMPLETED: &str = r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":4,"output_tokens":2,"input_token_details":{"cached_tokens":1}}}}"#;

#[tokio::test]
async fn codex_incomplete_max_output_tokens_maps_to_output_limit_reason() {
    let body = sse(&[
        CX_TEXT_PARTIAL,
        r#"{"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"usage":{}}}"#,
    ]);
    let outcome = fixture_outcome(codex_fixture(body).await).await;
    assert!(
        outcome.error.is_none(),
        "unexpected error: {:?}",
        outcome.error
    );
    assert_eq!(outcome.text, "partial");
    let reason = outcome.finished.clone().flatten().expect("finished reason");
    assert_eq!(reason, "max_output_tokens");
    assert!(is_incomplete_finish_reason(&reason));
    // A non-limit incomplete cause (content filter) is not a limit stop.
    let filtered = sse(&[
        r#"{"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"content_filter"},"usage":{}}}"#,
    ]);
    let outcome = fixture_outcome(codex_fixture(filtered).await).await;
    let reason = outcome.finished.flatten().expect("finished reason");
    assert!(!is_incomplete_finish_reason(&reason));
}

#[tokio::test]
async fn codex_output_limit_with_cut_tool_arguments_never_surfaces_a_call() {
    let outcome = fixture_outcome(
            codex_fixture(sse(&[
                CX_ITEM_ADDED,
                CX_ARGS_TRUNCATED,
                r#"{"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"usage":{}}}"#,
            ]))
            .await,
        )
        .await;
    assert!(
        outcome.calls.is_empty(),
        "cut-off tool call must not surface"
    );
    assert!(
        outcome.error.is_some(),
        "cut-off tool call must fail, not finish"
    );
}

/// Serves one canned SSE body per accepted connection, in order, and
/// records each request body.
async fn serve_sse_sequence(
    bodies: Vec<String>,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = seen.clone();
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
            let end = request
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .unwrap_or(0)
                + 4;
            captured
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&request[end..]).into_owned());
            let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (endpoint, seen)
}

#[tokio::test]
async fn openai_stream_text_output_limit_continues_once_keeping_partial() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let first = sse(&[
        r#"{"choices":[{"delta":{"content":"part"},"finish_reason":null}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"length"}]}"#,
        "[DONE]",
    ]);
    let second = sse(&[
        r#"{"choices":[{"delta":{"content":"ial done"},"finish_reason":null}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        "[DONE]",
    ]);
    let (endpoint, seen) = serve_sse_sequence(vec![first, second]).await;
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint)
        .with_direct_dispatch();
    let outcome = fixture_outcome(
        client
            .stream_with_tools_metadata(vec![], vec![], &Default::default())
            .await
            .unwrap(),
    )
    .await;
    assert!(
        outcome.error.is_none(),
        "unexpected error: {:?}",
        outcome.error
    );
    assert_eq!(outcome.text, "partial done");
    assert_eq!(outcome.finished, Some(Some("stop".to_string())));
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2, "exactly one continuation request");
    assert!(
        requests[1].contains("part"),
        "continuation carries the partial"
    );
}

#[tokio::test]
async fn openai_stream_repeated_output_limit_is_bounded_to_one_continuation() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let limited = |text: &str| {
        sse(&[
            &format!(r#"{{"choices":[{{"delta":{{"content":"{text}"}},"finish_reason":null}}]}}"#),
            r#"{"choices":[{"delta":{},"finish_reason":"length"}]}"#,
            "[DONE]",
        ])
    };
    let (endpoint, seen) = serve_sse_sequence(vec![limited("a"), limited("b")]).await;
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint)
        .with_direct_dispatch();
    let outcome = fixture_outcome(
        client
            .stream_with_tools_metadata(vec![], vec![], &Default::default())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(outcome.text, "ab");
    assert_eq!(outcome.finished, Some(Some("length".to_string())));
    assert_eq!(seen.lock().unwrap().len(), 2, "no third request");
}

fn openai_tool_stream(reason: &str) -> String {
    let call = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"write_file","arguments":"{\"path\":\"out.txt\"}"}}]},"finish_reason":null}]}

"#;
    format!(
            "{call}data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"{reason}\"}}]}}\n\ndata: [DONE]\n\n"
        )
}

#[tokio::test]
async fn openai_stream_output_limit_with_tool_call_does_not_continue() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let (endpoint, seen) = serve_sse_sequence(vec![openai_tool_stream("length")]).await;
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
    let outcome = fixture_outcome(
        client
            .stream_with_tools_metadata(vec![], vec![], &Default::default())
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(outcome.finished, Some(Some("length".to_string())));
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "tool-bearing turn is never continued"
    );
}

#[tokio::test]
async fn openai_chat_keepalive_only_stream_hits_semantic_progress_deadline() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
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
            if socket.write_all(b": keepalive\n\n").await.is_err() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    });
    let mut client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
    client.semantic_progress_limit = Some(std::time::Duration::from_millis(300));
    let mut stream = client
        .stream_with_tools_metadata(
            vec![serde_json::json!({"role":"user","content":"hi"})],
            vec![],
            &ProviderRequestMetadata::default(),
        )
        .await
        .unwrap();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
        .await
        .expect("deadline must fire despite keepalives");
    assert!(
        matches!(result, Some(Err(ProviderError::Network(m))) if m.contains("semantic progress"))
    );
}

#[tokio::test]
async fn stream_sends_the_admitted_serialized_bytes_and_content_type() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let sse = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
        .to_string();
    let (endpoint, captured) = serve_sse_capturing_request(sse).await;
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
    let messages = vec![serde_json::json!({"role":"user","content":"exact bytes"})];
    let expected = serde_json::to_vec(&client.build_chat_request(
        messages.clone(),
        vec![],
        &ProviderRequestMetadata::default(),
    ))
    .unwrap();
    let mut stream = client
        .stream_with_tools_metadata(messages, vec![], &ProviderRequestMetadata::default())
        .await
        .unwrap();
    while stream.next().await.is_some() {}
    let request = captured.await.unwrap();
    let headers_end = request
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .unwrap();
    let headers = String::from_utf8_lossy(&request[..headers_end]);
    assert!(headers
        .lines()
        .any(|line| line.eq_ignore_ascii_case("content-type: application/json")));
    assert_eq!(&request[headers_end + 4..], expected.as_slice());
}

#[tokio::test]
async fn a_key_in_an_emulated_call_does_not_reach_the_provider() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
            .to_string();
    let (endpoint, captured) = serve_sse_capturing_request(sse).await;
    let mut client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
    client.compat.emulate_tool_calls = true;
    let arguments = serde_json::json!({
        "password": "correct horse battery",
        "command": "export TOKEN=\"fakevalue1\"\nls",
        "content": "API_KEY=\nDATABASE_URL=postgres",
    });
    let messages = vec![
        serde_json::json!({"role":"user","content":"go"}),
        serde_json::json!({"role":"assistant","content":"","tool_calls":[{"id":"c","type":"function",
                "function":{"name":"bash","arguments":arguments.to_string()}}]}),
        serde_json::json!({"role":"tool","tool_call_id":"c","content":"done"}),
    ];
    let tools = vec![
        serde_json::json!({"type":"function","function":{"name":"bash",
            "description":"Run a command.","parameters":{"type":"object"}}}),
    ];
    client
        .complete_with_tools_metadata(messages, tools, &Default::default())
        .await
        .unwrap();
    let request = String::from_utf8(captured.await.unwrap()).unwrap();
    assert!(!request.contains("fakevalue1"), "{request}");
    assert!(!request.contains("correct horse"), "{request}");
    assert!(
        request.contains("DATABASE_URL=postgres"),
        "an empty value does not take the next line with it: {request}"
    );
}

#[test]
fn a_key_in_a_codex_request_is_not_in_the_prepared_body() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", "http://127.0.0.1:9");
    let key = format!("sk-{}", "FAKE".repeat(8));
    let body = client.build_codex_request_body(
        vec![
            serde_json::json!({"role":"system","content":format!("system {key}")}),
            serde_json::json!({"role":"user","content":format!("user {key}")}),
        ],
        vec![],
        &Default::default(),
    );
    let prepared = prepare_actual_chat_request(&client, &body, &Default::default(), false).unwrap();
    let sent = String::from_utf8(prepared.bytes.to_vec()).unwrap();
    assert!(!sent.contains("FAKE"), "{sent}");
    assert!(
        sent.contains("user [[CR_SECRET_APIKEY_REDACTED]]"),
        "{sent}"
    );
}

#[tokio::test]
async fn no_key_in_the_transcript_reaches_the_provider() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let key = format!("sk-{}", "FAKE".repeat(8));
    let messages = vec![
        serde_json::json!({"role":"system","content":"Summarize."}),
        serde_json::json!({"role":"user","content":format!("my key is {key}, thanks")}),
    ];
    for stream in [false, true] {
        let sse =
                "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
                    .to_string();
        let (endpoint, captured) = serve_sse_capturing_request(sse).await;
        let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
        if stream {
            let mut events = client
                .stream_with_tools_metadata(messages.clone(), vec![], &Default::default())
                .await
                .unwrap();
            while let Some(event) = events.next().await {
                event.unwrap();
            }
        } else {
            client.complete(messages.clone()).await.unwrap();
        }
        let request = String::from_utf8(captured.await.unwrap()).unwrap();
        assert!(!request.contains("FAKE"), "{request}");
        assert!(request.contains("my key is [[CR_SECRET_APIKEY_REDACTED]], thanks"));
    }
}

#[tokio::test]
async fn federated_stream_sends_only_authority_body_with_matching_observation() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    use crate::agent_providers::client::{
        ProviderRequestIdentityV1, RequestAuthorityBindingV1, RequestAuthorityErrorV1,
        RequestAuthorityInputV1, RequestAuthorityResponseV1, RequestAuthorityV1,
    };
    struct Authority;
    impl RequestAuthorityV1 for Authority {
        fn authorize(
            &self,
            input: RequestAuthorityInputV1,
        ) -> Result<RequestAuthorityResponseV1, RequestAuthorityErrorV1> {
            assert!(input.capacity_profile.window_tokens > 0);
            assert!(input.capacity_profile.catalog_revision.is_some());
            let mut final_body = input.draft_body;
            final_body["messages"] =
                serde_json::json!([{"role":"user","content":"federated final héllo"}]);
            Ok(RequestAuthorityResponseV1 {
                authorization_id: "opaque-openai".into(),
                final_body,
            })
        }
    }
    let sse = "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
        .to_string();
    let (endpoint, captured) = serve_sse_capturing_request(sse).await;
    let observations = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = observations.clone();
    let identity = ProviderRequestIdentityV1 {
        session_id: "session".into(),
        task_id: "task".into(),
        request_id: "request".into(),
        generation: 8,
    };
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint)
        .with_request_authority(RequestAuthorityBindingV1::new(
            identity.clone(),
            std::sync::Arc::new(Authority),
        ))
        .with_submission_observer(std::sync::Arc::new(move |observation| {
            sink.lock().unwrap().push(observation)
        }));
    let mut stream = client
        .stream_with_tools_metadata(
            vec![serde_json::json!({"role":"user","content":"draft must be replaced"})],
            vec![],
            &ProviderRequestMetadata::default(),
        )
        .await
        .unwrap();
    while let Some(event) = stream.next().await {
        event.unwrap();
    }
    let request = captured.await.unwrap();
    let body_start = request
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .unwrap()
        + 4;
    let observations = observations.lock().unwrap();
    assert_eq!(observations.len(), 1);
    let observation = &observations[0];
    assert_eq!(observation.request_identity.as_ref(), Some(&identity));
    assert_eq!(
        observation.authorization_id.as_deref(),
        Some("opaque-openai")
    );
    assert_eq!(
        observation.prepared.bytes.as_slice(),
        &request[body_start..]
    );
    assert_eq!(
        observation.prepared.body_digest,
        rightkit_fs::digest::sha256_bytes(&request[body_start..])
    );
    let body: serde_json::Value = serde_json::from_slice(&request[body_start..]).unwrap();
    assert_eq!(body["messages"][0]["content"], "federated final héllo");
    assert_eq!(observation.attempt, 1);
    assert_eq!(
        observation.state,
        crate::agent_providers::transport::SubmissionState::Submitted
    );
}

#[tokio::test]
async fn openai_real_parser_marks_incomplete_tool_generation() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    for reason in [
        "length",
        "max_tokens",
        "max_output_tokens",
        "token_limit",
        "output_limit",
    ] {
        let endpoint = serve_sse(openai_tool_stream(reason)).await;
        let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
        let mut stream = client
            .stream_with_tools_metadata(vec![], vec![], &Default::default())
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

/// EFF-009: a genuinely truncated OpenAI-compatible wire fixture — the
/// server sends a `data:` frame cut off mid-JSON (no terminating `\n\n`,
/// no `[DONE]`) and then closes the connection. This must surface a
/// decoder error, never a clean completion.
#[tokio::test]
async fn openai_real_parser_errors_on_truncated_mid_frame_stream() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let endpoint =
        serve_sse(r#"data: {"choices":[{"delta":{"content":"partial ans"#.to_string()).await;
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
    let mut stream = client
        .stream_with_tools_metadata(vec![], vec![], &Default::default())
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

// Protocol fixtures, OpenAI-compatible chat completions. Each runs the real
// `stream_with_tools_metadata` over a scripted socket that then closes, so EOF is genuine.

async fn openai_chat_fixture(body: String) -> ProviderResponseStream {
    let endpoint = serve_sse(body).await;
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
    client
        .stream_with_tools_metadata(vec![], vec![], &Default::default())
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

const OA_TOOL_START: &str = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"write_file","arguments":"{\"path\":"}}]},"finish_reason":null}]}"#;
const OA_TOOL_TAIL: &str = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"out.txt\"}"}}]},"finish_reason":null}]}"#;
const OA_TOOL_TRUNCATED: &str = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"write_file","arguments":"{\"path\":\"out"}}]},"finish_reason":null}]}"#;
const OA_FINISH_TOOL_CALLS: &str = r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#;
const OA_TEXT_PARTIAL: &str =
    r#"{"choices":[{"delta":{"content":"partial"},"finish_reason":null}]}"#;

#[tokio::test]
async fn openai_chat_stream_that_ends_in_an_error_keeps_the_text_and_fails() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    for failed in [
        r#"{"error":{"message":"upstream exploded"},"choices":[{"delta":{},"finish_reason":"error"}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"error"}]}"#,
    ] {
        let outcome =
            fixture_outcome(openai_chat_fixture(sse(&[OA_TEXT_PARTIAL, failed, "[DONE]"])).await)
                .await;
        assert_eq!(outcome.text, "partial");
        assert!(
            matches!(outcome.error, Some(ProviderError::Provider(_))),
            "unexpected outcome: {:?}",
            outcome.error
        );
    }
}

#[tokio::test]
async fn openai_chat_valid_completion_emits_tool_call_once_with_complete_arguments() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let outcome = fixture_outcome(
        openai_chat_fixture(sse(&[
            OA_TOOL_START,
            OA_TOOL_TAIL,
            OA_FINISH_TOOL_CALLS,
            "[DONE]",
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
    assert_eq!(outcome.calls[0].id, "call-1");
    assert_eq!(outcome.calls[0].name, "write_file");
    assert_eq!(outcome.calls[0].arguments_json, r#"{"path":"out.txt"}"#);
    assert_eq!(outcome.finished, Some(Some("tool_calls".to_string())));
}

#[tokio::test]
async fn openai_chat_bare_done_terminator_is_incomplete_not_success() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let outcome = fixture_outcome(openai_chat_fixture(sse(&["[DONE]"])).await).await;
    assert!(outcome.text.is_empty() && outcome.calls.is_empty());
    assert_sse_error(&outcome, "before completion");
    assert!(outcome.finished.is_none(), "bare [DONE] must not complete");
}

#[tokio::test]
async fn openai_chat_eof_without_terminator_is_incomplete_not_completed() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let outcome = fixture_outcome(openai_chat_fixture(sse(&[OA_TEXT_PARTIAL])).await).await;
    assert_eq!(outcome.text, "partial");
    assert_sse_error(&outcome, "before completion");
    assert!(
        outcome.finished.is_none(),
        "abrupt EOF must not report Finished"
    );
}

#[tokio::test]
async fn openai_chat_truncated_tool_arguments_never_surface_a_call() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let cases: Vec<(&str, String)> = vec![
        ("eof_after_partial_arguments", sse(&[OA_TOOL_TRUNCATED])),
        (
            "finish_tool_calls_with_partial_arguments",
            sse(&[OA_TOOL_TRUNCATED, OA_FINISH_TOOL_CALLS, "[DONE]"]),
        ),
        (
            "frame_cut_mid_arguments",
            format!("data: {OA_TOOL_TRUNCATED}"),
        ),
    ];
    for (name, body) in cases {
        let outcome = fixture_outcome(openai_chat_fixture(body).await).await;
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
async fn openai_chat_malformed_event_json_uses_rejection_path() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let cases: Vec<(&str, String)> = vec![
        ("non_json_payload", sse(&["not-json"])),
        (
            "truncated_json_payload",
            "data: {\"choices\":[{\"delta\":{\"content\":\"x\"\n\n".to_string(),
        ),
    ];
    for (name, body) in cases {
        let outcome = fixture_outcome(openai_chat_fixture(body).await).await;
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
async fn openai_chat_tool_call_is_held_until_terminal_signal() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    // Complete arguments then EOF: the call must never be surfaced.
    let outcome =
        fixture_outcome(openai_chat_fixture(sse(&[OA_TOOL_START, OA_TOOL_TAIL])).await).await;
    assert!(
        outcome.calls.is_empty(),
        "tool call surfaced before any terminal signal"
    );
    assert_sse_error(&outcome, "before completion");
    assert!(outcome.finished.is_none());
}

#[tokio::test]
async fn openai_chat_tool_call_released_on_bare_done_after_output() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let outcome =
        fixture_outcome(openai_chat_fixture(sse(&[OA_TOOL_START, OA_TOOL_TAIL, "[DONE]"])).await)
            .await;
    assert!(
        outcome.error.is_none(),
        "unexpected error: {:?}",
        outcome.error
    );
    assert_eq!(outcome.calls.len(), 1);
    assert_eq!(outcome.finished, Some(None));
}

#[tokio::test]
async fn openai_chat_done_with_only_usage_is_empty_not_success() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let usage =
        r#"{"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":0,"total_tokens":3}}"#;
    let outcome = fixture_outcome(openai_chat_fixture(sse(&[usage, "[DONE]"])).await).await;
    assert!(outcome.calls.is_empty() && outcome.text.is_empty());
    assert_sse_error(&outcome, "before completion");
    assert!(outcome.finished.is_none());
}

#[tokio::test]
async fn openai_chat_non_stream_bare_done_is_incomplete_not_success() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let endpoint = serve_sse(sse(&["[DONE]"])).await;
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
    let result = client
        .complete_with_tools_metadata(vec![], vec![], &Default::default())
        .await;
    match result {
        Err(ProviderError::Sse(message)) => {
            assert!(
                message.contains("before completion"),
                "unexpected: {message}"
            )
        }
        other => panic!("bare [DONE] must be a typed incomplete error, got {other:?}"),
    }
}

#[tokio::test]
async fn openai_chat_non_stream_unreadable_chunk_fails_the_turn() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let body = sse(&[
        r#"{"choices":[{"delta":{"content":"one "},"finish_reason":null}]}"#,
        r#"{"choices":[{"delta":{"content":"two "#,
        r#"{"choices":[{"delta":{"content":"three"},"finish_reason":"stop"}]}"#,
        "[DONE]",
    ]);
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", serve_sse(body).await);
    let result = client
        .complete_with_tools_metadata(vec![], vec![], &Default::default())
        .await;
    assert!(
        matches!(result, Err(ProviderError::Sse(_))),
        "an unreadable chunk must not be dropped from a successful turn: {result:?}"
    );
}

#[tokio::test]
async fn openai_chat_non_stream_keepalives_are_still_skipped() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let body = format!(
        ": keep-alive\n\ndata:\n\n{}",
        sse(&[
            r#"{"choices":[{"delta":{"content":"whole"},"finish_reason":"stop"}]}"#,
            "[DONE]",
        ])
    );
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", serve_sse(body).await);
    let turn = client
        .complete_with_tools_metadata(vec![], vec![], &Default::default())
        .await
        .unwrap();
    assert_eq!(turn.text, "whole");
}

const CHAT_ONE: &str = r#"{"choices":[{"delta":{"content":"one "},"finish_reason":null}]}"#;
const CHAT_ERROR: &str = r#"{"error":{"message":"upstream exploded","code":502}}"#;
const CHAT_THREE: &str = r#"{"choices":[{"delta":{"content":"three"},"finish_reason":"stop"}]}"#;

#[tokio::test]
async fn openai_chat_non_stream_error_object_fails_the_turn() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let body = sse(&[CHAT_ONE, CHAT_ERROR, CHAT_THREE, "[DONE]"]);
    let (endpoint, served) = serve_sse_counting(body).await;
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", endpoint);
    let result = client
        .complete_with_tools_metadata(vec![], vec![], &Default::default())
        .await;
    assert!(
        matches!(
            &result,
            Err(ProviderError::IncompleteOutput { partial_text, finish_reason, .. })
                if partial_text == "one " && finish_reason == "error: upstream exploded"
        ),
        "a failure the provider reports inside the stream must fail the turn: {result:?}"
    );
    assert_eq!(
        served.await.unwrap(),
        1,
        "a reported failure is not asked for again"
    );
}

#[tokio::test]
async fn openai_chat_stream_error_object_fails_the_turn() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let body = sse(&[CHAT_ONE, CHAT_ERROR, CHAT_THREE, "[DONE]"]);
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", serve_sse(body).await);
    let outcome = fixture_outcome(
        client
            .stream_with_tools_metadata(vec![], vec![], &Default::default())
            .await
            .unwrap(),
    )
    .await;
    assert!(
        matches!(&outcome.error, Some(ProviderError::Provider(m)) if m == "upstream exploded"),
        "a failure the provider reports inside the stream must fail the turn: {:?}",
        outcome.error
    );
}

#[tokio::test]
async fn openai_chat_stream_skips_an_empty_data_line() {
    crate::agent_providers::model_metadata::CatalogSource::use_embedded_for_tests();
    let body = format!(
        "data:\n\n{}",
        sse(&[
            r#"{"choices":[{"delta":{"content":"whole"},"finish_reason":"stop"}]}"#,
            "[DONE]",
        ])
    );
    let client = OpenAiCompatClient::new("test-key", "moonshotai/kimi-k2.6", serve_sse(body).await);
    let outcome = fixture_outcome(
        client
            .stream_with_tools_metadata(vec![], vec![], &Default::default())
            .await
            .unwrap(),
    )
    .await;
    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    assert_eq!(outcome.text, "whole");
}

// Protocol fixtures, OpenAI Responses (Codex route).

#[tokio::test]
async fn codex_responses_valid_completion_emits_tool_call_once_with_complete_arguments() {
    let outcome = fixture_outcome(
        codex_fixture(sse(&[
            CX_ITEM_ADDED,
            CX_ARGS_HEAD,
            CX_ARGS_TAIL,
            CX_ARGS_DONE,
            CX_ITEM_DONE,
            CX_COMPLETED,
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
    assert_eq!(outcome.calls[0].id, "call-1");
    assert_eq!(outcome.calls[0].name, "write_file");
    assert_eq!(outcome.calls[0].arguments_json, r#"{"path":"out.txt"}"#);
    assert_eq!(outcome.finished, Some(Some("completed".to_string())));
}

#[tokio::test]
async fn codex_responses_bare_done_terminator_is_incomplete_not_success() {
    let outcome = fixture_outcome(codex_fixture(sse(&["[DONE]"])).await).await;
    assert!(outcome.text.is_empty() && outcome.calls.is_empty());
    assert_sse_error(&outcome, "before completion");
    assert!(outcome.finished.is_none(), "bare [DONE] must not complete");
}

#[tokio::test]
async fn codex_responses_eof_without_completed_event_is_incomplete_not_completed() {
    let outcome = fixture_outcome(codex_fixture(sse(&[CX_TEXT_PARTIAL])).await).await;
    assert_eq!(outcome.text, "partial");
    assert_sse_error(&outcome, "before completion");
    assert!(
        outcome.finished.is_none(),
        "abrupt EOF must not report Finished"
    );
}

#[tokio::test]
async fn codex_responses_truncated_tool_arguments_never_surface_a_call() {
    let cases: Vec<(&str, String)> = vec![
        (
            "eof_after_partial_arguments",
            sse(&[CX_ITEM_ADDED, CX_ARGS_TRUNCATED]),
        ),
        (
            "completed_with_partial_arguments",
            sse(&[CX_ITEM_ADDED, CX_ARGS_TRUNCATED, CX_COMPLETED]),
        ),
        (
            "frame_cut_mid_arguments",
            format!("{}data: {CX_ARGS_TRUNCATED}", sse(&[CX_ITEM_ADDED])),
        ),
    ];
    for (name, body) in cases {
        let outcome = fixture_outcome(codex_fixture(body).await).await;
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
async fn codex_responses_malformed_event_json_uses_rejection_path() {
    let cases: Vec<(&str, String)> = vec![
        ("non_json_payload", sse(&["nope"])),
        (
            "truncated_json_payload",
            "data: {\"type\":\"response.output_text.delta\"\n\n".to_string(),
        ),
    ];
    for (name, body) in cases {
        let outcome = fixture_outcome(codex_fixture(body).await).await;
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
