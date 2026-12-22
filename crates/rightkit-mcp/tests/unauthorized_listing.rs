//! A server that refuses for want of sign-in stays `needs-auth`, also while the failed start is
//! cached (#1245).
#![cfg(all(feature = "agent_mcp", feature = "advanced-http"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use rightkit_mcp::agent_mcp::{HttpTransport, McpManager};
use rightkit_mcp::EngineConnection;

/// Reads one whole request and answers 401.
fn refuse(mut stream: TcpStream) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).expect("read header") == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().expect("content length");
            }
        }
    }
    reader
        .read_exact(&mut vec![0; length])
        .expect("read request body");
    stream
        .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .expect("write response");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cached_refusal_is_still_needs_auth() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/mcp", listener.local_addr().expect("address"));
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            seen.fetch_add(1, Ordering::SeqCst);
            refuse(stream.expect("accept"));
        }
    });
    let mut manager = McpManager::new();
    manager.register("remote", Arc::new(HttpTransport::new(url)));

    assert!(manager.discover_all().await.is_empty());
    assert_eq!(
        manager.connection_states()[0].connection,
        EngineConnection::NeedsAuth
    );
    let first = requests.load(Ordering::SeqCst);
    assert!(first > 0);

    // Listed again inside the retry cooldown: answered from the cache.
    assert!(manager.discover_all().await.is_empty());
    assert_eq!(requests.load(Ordering::SeqCst), first);
    assert_eq!(
        manager.connection_states()[0].connection,
        EngineConnection::NeedsAuth
    );
}
