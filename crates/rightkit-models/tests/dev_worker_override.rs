#![cfg(feature = "dev-worker-override")]
//! The development-only loopback allowance (`ModelHttpOptions::allow_loopback_host`), compiled only
//! with the `dev-worker-override` feature. The release behaviour is in `http_options.rs`.
//! Servers are in-process listeners on 127.0.0.1; nothing leaves the machine.

use rightkit_http::AddressPolicy;
use rightkit_models::download::{download_resumable, DownloadRequest};
use rightkit_models::http::{ModelHttp, ModelHttpOptions, ProxyMode};
use rightkit_models::suite::grant::{acquire_grant_with_client, ModelGrantRequest};
use serde_json::json;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// The parts of a request the dev tests read: the request line and the body.
struct Request {
    line: String,
    body: Vec<u8>,
}

/// One thread per connection; `handler` answers on the stream. Returns the port and a count
/// of requests received.
fn serve(handler: impl Fn(Request, TcpStream) + Send + Sync + 'static) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let handler = Arc::new(handler);
    let count = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (handler, count) = (handler.clone(), count.clone());
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let mut length = 0usize;
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            length = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                let mut body = vec![0u8; length];
                let _ = reader.read_exact(&mut body);
                count.fetch_add(1, Ordering::SeqCst);
                handler(Request { line, body }, stream);
            });
        }
    });
    (port, hits)
}

/// A response with `Content-Length` and `Connection: close`.
fn reply(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    out
}

/// Answers every request with `bytes`.
fn fixed(bytes: Vec<u8>) -> (u16, Arc<AtomicUsize>) {
    serve(move |_, mut stream| {
        let _ = stream.write_all(&bytes);
    })
}

fn fetch(
    client: &ModelHttp,
    url: &str,
    dir: &std::path::Path,
) -> Result<(), rightkit_models::Error> {
    let dest = dir.join("f.bin");
    download_resumable(
        client,
        DownloadRequest {
            url,
            part_path: &rightkit_models::download::part_path_for(&dest),
            dest_path: &dest,
            expected_sha256: None,
            authorization: None,
            cancelled: &|| false,
        },
        |_, _| {},
    )
    .map(|_| ())
}

/// Default address policy (loopback refused) plus the allowance for `127.0.0.1:port`.
fn dev_client(port: u16) -> ModelHttp {
    ModelHttp::new(
        ModelHttpOptions {
            proxy: ProxyMode::None,
            ..Default::default()
        }
        .allow_loopback_host("127.0.0.1", port),
    )
}

#[test]
fn the_named_host_and_port_can_be_downloaded_from() {
    let (port, hits) = fixed(reply("200 OK", &[], b"from the debug worker"));
    let client = dev_client(port);
    assert_eq!(client.dev_loopback_host(), Some(("127.0.0.1", port)));
    let tmp = tempfile::tempdir().unwrap();
    fetch(&client, &format!("http://127.0.0.1:{port}/f"), tmp.path()).unwrap();
    assert_eq!(
        fs::read(tmp.path().join("f.bin")).unwrap(),
        b"from the debug worker"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[test]
fn another_port_on_the_same_host_is_still_refused() {
    let (allowed, _) = fixed(reply("200 OK", &[], b"x"));
    let (other, other_hits) = fixed(reply("200 OK", &[], b"y"));
    let client = dev_client(allowed);
    let tmp = tempfile::tempdir().unwrap();
    let err = fetch(&client, &format!("http://127.0.0.1:{other}/f"), tmp.path()).unwrap_err();
    assert!(err.message.contains("address denied"), "{err}");
    assert_eq!(other_hits.load(Ordering::SeqCst), 0);
}

#[test]
fn another_loopback_host_is_still_refused() {
    // `localhost` is loopback too, but only the named host is allowed.
    let (port, hits) = fixed(reply("200 OK", &[], b"x"));
    let client = dev_client(port);
    let tmp = tempfile::tempdir().unwrap();
    let err = fetch(&client, &format!("http://localhost:{port}/f"), tmp.path()).unwrap_err();
    assert!(err.message.contains("address denied"), "{err}");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[test]
fn client_for_picks_the_loopback_client_for_exactly_that_host_and_port() {
    let client = dev_client(8787);
    let normal = client.client();
    assert!(!std::ptr::eq(
        client.client_for("http://127.0.0.1:8787/v1/x"),
        normal
    ));
    assert!(!std::ptr::eq(
        client.client_for("HTTP://127.0.0.1:8787"),
        normal
    ));
    for other in [
        "http://127.0.0.1:8788/v1/x",
        "http://127.0.0.1/v1/x",
        "http://localhost:8787/v1/x",
        "https://models.example.com/v1/x",
        "http://user@127.0.0.1:8787/v1/x",
        "ftp://127.0.0.1:8787/x",
    ] {
        assert!(std::ptr::eq(client.client_for(other), normal), "{other}");
    }
}

#[test]
fn a_redirect_answered_by_the_allowed_host_is_not_followed() {
    let (target, target_hits) = fixed(reply("200 OK", &[], b"redirect target"));
    let location = format!("http://127.0.0.1:{target}/f");
    let (port, _) = fixed(reply("302 Found", &[("Location", location.as_str())], b""));
    let client = dev_client(port);
    let tmp = tempfile::tempdir().unwrap();
    let err = fetch(&client, &format!("http://127.0.0.1:{port}/f"), tmp.path()).unwrap_err();
    assert!(err.message.contains("302"), "{err}");
    assert_eq!(target_hits.load(Ordering::SeqCst), 0);
    assert!(!tmp.path().join("f.bin").exists());
}

#[test]
fn a_redirect_from_another_server_to_the_allowed_host_is_refused() {
    // `origin.example` is a stand-in public-looking name that this test's resolver points
    // at 127.0.0.1. Its redirect to the allowed 127.0.0.1 host and port must still be
    // refused: the allowance never applies to a redirect hop.
    let (allowed, allowed_hits) = fixed(reply("200 OK", &[], b"must not be reached"));
    let location = format!("http://127.0.0.1:{allowed}/f");
    let (origin, _) = fixed(reply("302 Found", &[("Location", location.as_str())], b""));
    let policy = AddressPolicy::public_web()
        .with_resolver(|host| {
            if host == "origin.example" {
                vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
            } else {
                Vec::new()
            }
        })
        .allow_if(vec!["origin.example".to_string()], |ip: &IpAddr| {
            ip.is_loopback()
        });
    let client = ModelHttp::new(
        ModelHttpOptions {
            proxy: ProxyMode::None,
            address_policy: policy,
            max_redirects: 10,
            ..Default::default()
        }
        .allow_loopback_host("127.0.0.1", allowed),
    );
    let tmp = tempfile::tempdir().unwrap();
    let err = fetch(
        &client,
        &format!("http://origin.example:{origin}/f"),
        tmp.path(),
    )
    .unwrap_err();
    assert!(err.message.contains("address denied"), "{err}");
    assert_eq!(allowed_hits.load(Ordering::SeqCst), 0);
}

#[test]
fn grant_requests_to_the_allowed_worker_use_the_loopback_client() {
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let sha = "ab".repeat(32);
    let body = json!({
        "token": "grant-token",
        "expiresAt": expires,
        "route": "/v1/models/demo.tar.gz",
        "sha256": sha,
    })
    .to_string();
    let (port, hits) = serve(move |request, mut stream| {
        assert!(request.line.starts_with("POST /v1/model-grants "));
        assert!(!request.body.is_empty());
        let _ = stream.write_all(&reply(
            "200 OK",
            &[("Content-Type", "application/json")],
            body.as_bytes(),
        ));
    });
    let client = dev_client(port);
    let base = format!("http://127.0.0.1:{port}");
    let grant = acquire_grant_with_client(
        client.client_for(&base),
        ModelGrantRequest {
            worker_base: &base,
            route: "/v1/models/demo.tar.gz",
            model: "demo",
            platform: "macos",
            sha256: &sha,
            device_id: "0123456789abcdef0123",
        },
    )
    .unwrap();
    assert_eq!(grant.token, "grant-token");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // The normal client cannot reach the same worker.
    let refused = acquire_grant_with_client(
        client.client(),
        ModelGrantRequest {
            worker_base: &base,
            route: "/v1/models/demo.tar.gz",
            model: "demo",
            platform: "macos",
            sha256: &sha,
            device_id: "0123456789abcdef0123",
        },
    )
    .unwrap_err();
    assert!(refused.contains("address denied"), "{refused}");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}
