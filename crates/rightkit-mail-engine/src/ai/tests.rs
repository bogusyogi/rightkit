// Offline tests for the AI chat client: request shape, error-string mapping,
// and end-to-end behaviour against a one-shot loopback server. No real network.

use super::*;
use rightkit_llm::AddressPolicy;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;

const KEY: &str = "sk-TEST-sentinel-7f3a";

struct Seen {
    head: String,
    body: String,
}

struct Server {
    base_url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

/// Serve `connections` requests, each answered with `(status, body)` after
/// `delay`. Detached threads; they end with the process.
fn serve(status: u16, body: &'static str, delay: Duration, connections: usize) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for _ in 0..connections {
            let Ok((mut sock, _)) = listener.accept() else {
                return;
            };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let split = loop {
                let n = sock.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break buf.len();
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
            };
            let head = String::from_utf8_lossy(&buf[..split]).to_string();
            let want = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                })
                .unwrap_or(0);
            while buf.len() < split + want {
                let n = sock.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let body_in = String::from_utf8_lossy(&buf[split.min(buf.len())..]).to_string();
            log.lock().unwrap().push(Seen {
                head,
                body: body_in,
            });
            std::thread::sleep(delay);
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(reply.as_bytes());
        }
    });
    Server { base_url, seen }
}

fn test_client() -> Client {
    Client::new(ClientConfig {
        address_policy: AddressPolicy::default()
            .allow_if(vec!["127.0.0.1".into()], |ip| ip.is_loopback()),
        ..client_config_for(ProxyMode::Environment)
    })
}

fn run(server: &Server, timeout: Duration) -> Result<String, String> {
    chat_blocking(
        test_client(),
        timeout,
        &server.base_url,
        KEY,
        "gpt-4o-mini",
        "SYS",
        "USER TEXT",
    )
}

const OK_BODY: &str = r#"{"choices":[{"message":{"role":"assistant","content":"Hello, world!"},"finish_reason":"stop"}]}"#;

#[test]
fn request_carries_model_system_user_temperature_and_no_token_cap() {
    let server = serve(200, OK_BODY, Duration::ZERO, 1);
    assert_eq!(run(&server, CALL_TIMEOUT).unwrap(), "Hello, world!");

    let seen = server.seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "exactly one attempt");
    let head = seen[0].head.to_ascii_lowercase();
    assert!(head.starts_with("post /v1/chat/completions "), "{head}");
    assert!(head.contains(&format!(
        "authorization: bearer {}",
        KEY.to_ascii_lowercase()
    )));

    let raw = &seen[0].body;
    assert!(raw.contains("\"temperature\":0.3"), "raw body: {raw}");
    let v: serde_json::Value = serde_json::from_str(raw).unwrap();
    assert_eq!(v["model"], "gpt-4o-mini");
    assert_eq!(
        v["messages"],
        serde_json::json!([
            {"role": "system", "content": "SYS"},
            {"role": "user", "content": "USER TEXT"}
        ])
    );
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 3, "only model, messages, temperature: {keys:?}");
    assert!(v.get("max_tokens").is_none() && v.get("max_completion_tokens").is_none());
}

#[test]
fn build_request_sets_timeout_no_retry_and_prompts_verbatim() {
    let sys = "Summarize the thread.";
    let req = build_request("m", sys, "u", CALL_TIMEOUT);
    assert_eq!(req.model, "m");
    assert_eq!(req.system.as_deref(), Some(sys));
    assert_eq!(req.timeout, Some(Duration::from_secs(60)));
    assert!(req.omit_max_tokens);
    assert_eq!(req.temperature, Some(0.3));
    assert_eq!(req.retry, rightkit_llm::CallRetry::Disabled);
    // An empty system prompt is still sent as a system message.
    assert_eq!(
        build_request("m", "", "u", CALL_TIMEOUT).system.as_deref(),
        Some("")
    );
}

#[test]
fn http_status_errors_map_to_status_code_only_and_do_not_retry() {
    for (code, hits) in [(401u16, 1usize), (403, 1), (429, 1), (500, 1), (503, 1)] {
        let server = serve(
            code,
            r#"{"error":{"message":"bad key sk-TEST-sentinel-7f3a and details"}}"#,
            Duration::ZERO,
            3,
        );
        let err = run(&server, CALL_TIMEOUT).unwrap_err();
        assert_eq!(err, format!("AI API returned {code}"));
        assert!(!err.contains(KEY));
        assert_eq!(server.seen.lock().unwrap().len(), hits, "status {code}");
    }
}

#[test]
fn timeout_maps_to_request_error() {
    let server = serve(200, OK_BODY, Duration::from_millis(1500), 1);
    let err = run(&server, Duration::from_millis(200)).unwrap_err();
    assert!(err.starts_with("request error: "), "{err}");
    assert!(!err.contains(KEY));
}

#[test]
fn malformed_body_maps_to_parse_error() {
    let server = serve(200, "this is not json", Duration::ZERO, 1);
    let err = run(&server, CALL_TIMEOUT).unwrap_err();
    assert!(err.starts_with("parse error: "), "{err}");
}

#[test]
fn empty_choices_maps_to_no_choices() {
    let server = serve(200, r#"{"choices":[]}"#, Duration::ZERO, 1);
    assert_eq!(
        run(&server, CALL_TIMEOUT).unwrap_err(),
        "AI API returned no choices"
    );
}

#[test]
fn connection_failure_maps_to_request_error() {
    let dead = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", dead.local_addr().unwrap());
    drop(dead);
    let err = chat_blocking(
        test_client(),
        Duration::from_secs(5),
        &base,
        KEY,
        "m",
        "s",
        "u",
    )
    .unwrap_err();
    assert!(err.starts_with("request error: "), "{err}");
    assert!(!err.contains(KEY));
}

#[test]
fn map_error_covers_each_variant() {
    let status = |s| LlmError::Status {
        status: s,
        message: "x".into(),
    };
    assert_eq!(map_error(status(429)), "AI API returned 429");
    assert_eq!(
        map_error(LlmError::Auth {
            status: 401,
            message: String::new()
        }),
        "AI API returned 401"
    );
    assert_eq!(
        map_error(LlmError::Malformed("missing choices field".into())),
        "AI API returned no choices"
    );
    assert_eq!(
        map_error(LlmError::Malformed("empty choices array".into())),
        "AI API returned no choices"
    );
    assert_eq!(
        map_error(LlmError::Refused {
            message: "secret user text".into()
        }),
        "AI API refused or filtered the request"
    );
    assert_eq!(
        map_error(LlmError::Malformed("eof".into())),
        "parse error: eof"
    );
    assert_eq!(
        map_error(LlmError::Http(HttpError::Json("bad".into()))),
        "parse error: bad"
    );
    assert!(map_error(LlmError::MissingCredential("ai".into())).starts_with("request error: "));
}

#[test]
fn action_deserialization() {
    let action: AiAction = serde_json::from_str(r#""more_direct""#).unwrap();
    assert!(matches!(action, AiAction::MoreDirect));

    let action: AiAction = serde_json::from_str(r#""summarize_thread""#).unwrap();
    assert!(matches!(action, AiAction::SummarizeThread));
}
