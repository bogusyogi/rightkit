//! Streams under `surface_cut_tool_calls` and `forward_malformed_tool_calls`, against a loopback
//! server. Each test runs again as a process of its own: the host options are fixed once per
//! process. Inside the crate, because only here the bundled model catalog can stand in for the one
//! in the user's state folder.

use crate::agent_providers::anthropic_client::AnthropicCompatClient;
use crate::agent_providers::client::{OpenAiCompatClient, ProviderRequestMetadata};
use crate::agent_providers::host::{set_host_options, ProviderHostOptions};
use crate::agent_providers::model_metadata::CatalogSource;
use crate::agent_providers::{ProviderResponseStream, ProviderStreamEvent};
use futures::StreamExt;
use std::io::{BufRead, BufReader, Read, Write};

const ROLE: &str = "RK_CUT_STREAMS_ROLE";

/// In the test run: runs `test` alone in a second process, requires it to pass and returns `false`.
/// In that process: sets the options and returns `true`.
fn alone(test: &str) -> bool {
    if std::env::var_os(ROLE).is_some() {
        // First: loading the catalog reads the options, which fixes them.
        options();
        CatalogSource::use_embedded_for_tests();
        return true;
    }
    let module = module_path!().split_once("::").expect("a module path").1;
    let run = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", &format!("{module}::{test}"), "--nocapture"])
        .env(ROLE, "1")
        .output()
        .expect("the second process starts");
    let output = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success() && output.contains("1 passed"),
        "{output}\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    false
}

fn options() {
    assert!(set_host_options(ProviderHostOptions {
        forward_malformed_tool_calls: true,
        lenient_model_lookup: true,
        surface_cut_tool_calls: true,
        ..ProviderHostOptions::DEFAULT
    }));
}

/// Answers one request with `body` as an event stream, then closes the connection.
fn serve(body: String) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/v1", listener.local_addr().expect("addr"));
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept");
        let mut reader = BufReader::new(stream);
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("header");
            if line.trim().is_empty() {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().expect("length");
            }
        }
        reader.read_exact(&mut vec![0; length]).expect("body");
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        let _ = reader
            .get_mut()
            .write_all(format!("{head}{body}").as_bytes());
    });
    url
}

/// The calls the stream delivered, and whether it ended in an error.
async fn drain(mut stream: ProviderResponseStream) -> (Vec<(String, String)>, bool) {
    let mut calls = Vec::new();
    while let Some(event) = stream.next().await {
        match event {
            Ok(ProviderStreamEvent::ToolCall(call)) => calls.push((call.id, call.arguments_json)),
            Ok(_) => {}
            Err(_) => return (calls, true),
        }
    }
    (calls, false)
}

#[tokio::test]
async fn a_cut_anthropic_stream_names_the_closed_call_once() {
    if !alone("a_cut_anthropic_stream_names_the_closed_call_once") {
        return;
    }
    let body = [
        r#"{"type":"message_start","message":{"usage":{"input_tokens":1}}}"#,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"read_file","input":{}}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a\"}"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
    ]
    .iter()
    .map(|data| format!("data: {data}\n\n"))
    .collect();
    let client = AnthropicCompatClient::new("key", "claude-sonnet-4-5", serve(body));
    let messages = vec![serde_json::json!({"role": "user", "content": "hi"})];
    let stream = client
        .stream_with_tools(messages, Vec::new(), None)
        .await
        .expect("stream");
    let (calls, failed) = drain(stream).await;
    assert!(failed);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "toolu_1");
}

async fn chat_calls(finish: &str, arguments: &str) -> (Vec<(String, String)>, bool) {
    let delta = serde_json::json!({"choices": [{"index": 0, "delta": {"tool_calls": [{
        "index": 0, "id": "call_1", "type": "function",
        "function": {"name": "write_file", "arguments": arguments},
    }]}}]});
    let end = serde_json::json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]});
    let body = format!("data: {delta}\n\ndata: {end}\n\ndata: [DONE]\n\n");
    let client = OpenAiCompatClient::new("key", "openai/gpt-5.1", serve(body));
    let messages = vec![serde_json::json!({"role": "user", "content": "hi"})];
    let stream = client
        .stream_with_tools_metadata(messages, Vec::new(), &ProviderRequestMetadata::default())
        .await
        .expect("stream");
    drain(stream).await
}

#[tokio::test]
async fn a_finished_chat_reply_forwards_bad_arguments() {
    if !alone("a_finished_chat_reply_forwards_bad_arguments") {
        return;
    }
    let (calls, failed) = chat_calls("tool_calls", "{\"path\":").await;
    assert!(!failed);
    assert_eq!(
        calls,
        vec![("call_1".to_string(), "{\"path\":".to_string())]
    );
}

#[tokio::test]
async fn a_safety_stopped_chat_reply_forwards_no_call() {
    if !alone("a_safety_stopped_chat_reply_forwards_no_call") {
        return;
    }
    for arguments in ["", "{}"] {
        let (calls, failed) = chat_calls("content_filter", arguments).await;
        assert!(!failed);
        assert!(calls.is_empty());
    }
}
