//! End to end: a `url` hook on `PreCommit` receives exactly one POST for one commit gate run.
//! Nothing publishes `PreCommit` on the bus, so the chain is the only place that can post it.
//! The crate has no HTTP client (the host owns the network policy for URLs), so the sink here
//! is a minimal host: it writes a real HTTP POST to the loopback listener.
#![cfg(feature = "agent_hooks")]

use rightkit_hooks::agent_hooks::{ConfiguredHooks, HookBus};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

#[tokio::test]
async fn a_pre_commit_url_hook_is_posted_exactly_once() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());

    let bus = HookBus::new(8);
    bus.set_configured_hooks(ConfiguredHooks::new(
        Some(serde_json::json!({ "PreCommit": [{ "type": "url", "command": url }] })),
        None,
    ));
    bus.set_url_sink(Arc::new(|url: String, body: serde_json::Value| {
        let (address, path) = url
            .strip_prefix("http://")
            .and_then(|rest| rest.split_once('/'))
            .expect("an http URL with a path");
        let body = body.to_string();
        let mut stream = TcpStream::connect(address).unwrap();
        write!(
            stream,
            "POST /{path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }));

    // Made-up, in the shape of a provider key.
    let secret = format!("sk-ant-{}", "a1B2".repeat(12));
    bus.run_pre_commit("s1", &format!("+key = {secret}")).await;

    // The sink connects and writes before it returns, so every POST is already queued.
    let mut requests = Vec::new();
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                let mut request = String::new();
                stream.read_to_string(&mut request).unwrap();
                requests.push(request);
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => break,
            Err(error) => panic!("accept failed: {error}"),
        }
    }
    assert_eq!(requests.len(), 1, "POSTs received: {requests:?}");
    assert!(requests[0].starts_with("POST /hook "), "{}", requests[0]);
    assert!(!requests[0].contains(&secret), "{}", requests[0]);
    assert!(requests[0].contains("_REDACTED"), "{}", requests[0]);
    assert!(
        requests[0].contains(r#""event":"PreCommit""#),
        "{}",
        requests[0]
    );
}

/// A `url` hook is only told of a commit; the configuration check says so, without failing closed.
#[test]
fn a_pre_commit_without_a_command_hook_is_reported_as_no_gate() {
    let hooks = |event: &str, entry: serde_json::Value| {
        ConfiguredHooks::new(Some(serde_json::json!({ event: [entry] })), None)
    };
    let url = serde_json::json!({ "type": "url", "command": "http://127.0.0.1:1/hook" });
    let mcp = serde_json::json!({ "type": "mcp", "command": "server__tool" });
    let command = serde_json::json!({ "command": "exit 0" });
    let report = hooks("PreCommit", url);
    assert_eq!(report.error(), None);
    assert_eq!(
        report.warnings(),
        ["PreCommit has no command hook in the hook files, so they cannot deny a commit"]
    );
    assert!(hooks("PreCommit", command).warnings().is_empty());
    assert_eq!(
        hooks("PostCompact", mcp.clone()).warnings(),
        ["PostCompact: an mcp hook is configured and is never run"]
    );
    assert!(hooks("Stop", mcp).warnings().is_empty());
}
