#![cfg(feature = "dev-worker-override")]

use super::test_requests::{request, SHA256};
use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

/// True in the child process that runs `name` with the loopback host named as the
/// development worker; the parent starts that child and checks it, so this process's
/// environment never changes.
fn in_dev_worker_child(name: &str) -> bool {
    const CHILD: &str = "RIGHTKIT_GRANT_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let module = module_path!().split_once("::").unwrap().1;
    let output = rightkit_child_process::command_std(std::env::current_exe().unwrap())
        .arg(format!("{module}::{name}"))
        .arg("--exact")
        .env(CHILD, "1")
        .env("RIGHTKIT_MODEL_WORKER_BASE", "http://127.0.0.1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}"
    );
    false
}

fn one_response_server(body: String) -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..read]);
            let text = String::from_utf8_lossy(&bytes);
            let header_end = text.find("\r\n\r\n");
            let content_length = text
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .map(str::to_string)
                })
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if let Some(header_end) = header_end {
                if bytes.len() >= header_end + 4 + content_length {
                    break;
                }
            }
        }
        sender.send(String::from_utf8(bytes).unwrap()).unwrap();
        let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body,
            );
        stream.write_all(response.as_bytes()).unwrap();
    });
    (format!("http://{address}"), receiver)
}

#[test]
fn acquire_posts_the_exact_model_scope_and_returns_the_bearer() {
    if !in_dev_worker_child("acquire_posts_the_exact_model_scope_and_returns_the_bearer") {
        return;
    }
    let response = serde_json::json!({
        "token": "scoped-token",
        "expiresAt": 2_000_000_600u64,
        "route": "/parakeet/windows/unified.tar.gz",
        "sha256": SHA256,
    })
    .to_string();
    let (worker_base, captured) = one_response_server(response);

    let token = acquire_model_grant(request(&worker_base), Duration::from_secs(10)).unwrap();
    assert_eq!(token, "scoped-token");
    let request = captured.recv().unwrap();
    assert!(request.starts_with("POST /v1/model-grants HTTP/1.1"));
    assert!(request.contains("\"route\":\"/parakeet/windows/unified.tar.gz\""));
    assert!(request.contains("\"model\":\"parakeet-unified\""));
    assert!(request.contains("\"platform\":\"windows\""));
    assert!(request.contains(&format!("\"sha256\":\"{SHA256}\"")));
    assert!(request.contains("\"deviceId\":\"device-1234567890\""));
}

#[test]
fn acquire_rejects_a_response_scoped_to_a_different_route() {
    if !in_dev_worker_child("acquire_rejects_a_response_scoped_to_a_different_route") {
        return;
    }
    let response = serde_json::json!({
        "token": "wrong-token",
        "expiresAt": 2_000_000_600u64,
        "route": "/parakeet/windows/tdt.tar.gz",
        "sha256": SHA256,
    })
    .to_string();
    let (worker_base, _captured) = one_response_server(response);

    let error = acquire_model_grant(request(&worker_base), Duration::from_secs(10)).unwrap_err();
    assert!(error.contains("scope"), "{error}");
}
