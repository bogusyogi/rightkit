use super::*;
use crate::identity::DeviceKeys;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

fn spawn_sequence_server(statuses: Vec<u16>) -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>) {
    let answers = statuses.into_iter().map(|status| {
        let body = if status == 200 {
            r#"{"ok":true}"#
        } else {
            r#"{"error":"refused"}"#
        };
        (status, body.to_string())
    });
    spawn_answering_server(answers.collect())
}

fn spawn_answering_server(
    answers: Vec<(u16, String)>,
) -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let count = Arc::new(AtomicUsize::new(0));
    let count_bg = Arc::clone(&count);
    let handle = thread::spawn(move || {
        for (status, body) in answers {
            let Ok((stream, _)) = listener.accept() else {
                break;
            };
            count_bg.fetch_add(1, Ordering::SeqCst);
            let mut reader = BufReader::new(stream);
            let mut content_len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(rest) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    content_len = rest.trim().parse::<usize>().unwrap_or(0);
                }
            }
            if content_len > 0 {
                let mut sink = vec![0u8; content_len];
                let _ = reader.read_exact(&mut sink);
            }
            let raw = format!(
                "HTTP/1.1 {status} TEST\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let mut stream = reader.into_inner();
            let _ = stream.write_all(raw.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://127.0.0.1:{}", addr.port()), count, handle)
}

fn loopback_client() -> Client {
    let mut config = ClientConfig::default()
        .https_only(false)
        .address_policy(rightkit_http::AddressPolicy::default().allow_loopback());
    config.retry = sync_retry_policy();
    Client::new(config)
}

#[test]
fn get_503_twice_sends_exactly_two_requests() {
    let (base, count, handle) = spawn_sequence_server(vec![503, 503]);
    let client = loopback_client();
    let req = request(&base, false, "/v2/sync/log", None);
    let resp = client.send_any(&req).expect("response");
    assert_eq!(resp.status, 503);
    let _ = handle.join();
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

#[test]
fn post_503_then_200_sends_two_requests_and_succeeds() {
    let (base, count, handle) = spawn_sequence_server(vec![503, 200]);
    let client = loopback_client();
    let req = request(&base, true, "/v2/sync/log/push", Some(b"{}".to_vec()));
    let resp = client.send_any(&req).expect("response");
    assert_eq!(resp.status, 200);
    let _ = handle.join();
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

/// Applied, then 503: a repeat would spend nothing and be refused, so there is none.
#[test]
fn a_one_use_proof_post_is_not_repeated_after_503() {
    for path in [
        "/v2/auth/rotate",
        "/v2/auth/recover",
        "/v2/auth/prove",
        "/v2/auth/enroll",
        "/v2/auth/challenge",
    ] {
        let (base, count, handle) = spawn_sequence_server(vec![503]);
        let client = loopback_client();
        let req = request(&base, true, path, Some(b"{}".to_vec()));
        let resp = client.send_any(&req).expect("response");
        assert_eq!(resp.status, 503);
        let _ = handle.join();
        assert_eq!(count.load(Ordering::SeqCst), 1, "{path}");
    }
}

/// With no token the call reads as refused; `trouble` still says the server was the reason.
#[test]
fn a_sign_in_the_server_could_not_take_is_told_apart_from_no_answer() {
    use crate::transport::SyncServer;
    let ask = |base: &str| {
        let keys = DeviceKeys::from_seeds(&[1; 32], &[2; 32]).expect("keys");
        let server = HttpSyncServer::with_device_session(
            loopback_client(),
            base,
            "https://sync.example.com",
            "acct_1",
            keys,
            Box::new(|| None),
        )
        .expect("server");
        assert!(server.checkpoints().is_err());
        server.trouble()
    };
    let (base, _, handle) = spawn_sequence_server(vec![503, 503]);
    assert_eq!(ask(&base), Some(ServerTrouble::Unavailable));
    let _ = handle.join();
    // An answer that is no challenge, and a plain refusal of this device.
    for (status, trouble) in [
        (200, Some(ServerTrouble::Unavailable)),
        (401, None),
        (403, None),
    ] {
        let (base, _, handle) = spawn_sequence_server(vec![status]);
        assert_eq!(ask(&base), trouble, "{status}");
        let _ = handle.join();
    }
    let gone = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = gone.local_addr().expect("local addr").port();
    drop(gone);
    assert_eq!(
        ask(&format!("http://127.0.0.1:{port}")),
        Some(ServerTrouble::Unanswered)
    );
}

#[test]
fn post_409_sends_only_one_request() {
    let (base, count, handle) = spawn_sequence_server(vec![409]);
    let client = loopback_client();
    let req = request(&base, true, "/v2/owner/claim", Some(b"{}".to_vec()));
    let resp = client.send_any(&req).expect("response");
    assert_eq!(resp.status, 409);
    let _ = handle.join();
    assert_eq!(count.load(Ordering::SeqCst), 1);
}

/// A server that knows this device by its stored token: its sign-in is refused once.
fn with_token(base: &str) -> HttpSyncServer {
    HttpSyncServer::with_device_session(
        loopback_client(),
        base,
        "https://sync.example.com",
        "acct_1",
        DeviceKeys::from_seeds(&[1; 32], &[2; 32]).expect("keys"),
        Box::new(|| Some("made-up-token".to_string())),
    )
    .expect("server")
}

const REFUSED_SIGN_IN: (u16, &str) = (403, r#"{"error":{"code":"no","message":"no"}}"#);

fn served(answers: &[(u16, &str)]) -> (String, Arc<AtomicUsize>, thread::JoinHandle<()>) {
    spawn_answering_server(
        answers
            .iter()
            .map(|(status, body)| (*status, (*body).to_string()))
            .collect(),
    )
}

#[test]
fn a_pass_reads_everything_with_one_request_and_each_answer_once() {
    use crate::transport::SyncServer;
    let zeros = "0".repeat(64);
    let batch = format!(
        r#"{{"answers":[{{"status":200,"body":{{"entries":[]}}}},
            {{"status":404,"body":{{"error":{{"code":"zone_missing","message":""}}}}}},
            {{"status":200,"body":{{"ops":[],"head_seq":0,"head_link":"{zeros}","prev_link":"{zeros}","more":false}}}},
            {{"status":200,"body":{{"checkpoints":[]}}}},null]}}"#
    );
    let (base, count, handle) = served(&[
        REFUSED_SIGN_IN,
        (200, &batch),
        (200, r#"{"checkpoints":[]}"#),
    ]);
    let server = with_token(&base);
    let me = DeviceKeys::from_seeds(&[1; 32], &[2; 32]).expect("keys");
    server.read_ahead(0, 0, 50, me.id()).expect("batch");
    assert!(server.roster_since(0).expect("roster").is_empty());
    assert!(server.wraps_for(me.id()).expect("wraps").is_empty());
    assert_eq!(server.ops_since(0, 50, me.id()).expect("log").head_seq, 0);
    assert!(server.checkpoints().expect("checkpoints").is_empty());
    assert_eq!(count.load(Ordering::SeqCst), 2, "the sign-in and the batch");
    // Asked again, it is asked of the server.
    assert!(server.checkpoints().expect("checkpoints").is_empty());
    assert_eq!(count.load(Ordering::SeqCst), 3);
    let _ = handle.join();
}

#[test]
fn what_was_read_ahead_is_gone_after_a_write_and_when_the_host_says_so() {
    use crate::transport::SyncServer;
    let read = r#"{"answers":[null,null,null,{"status":200,"body":{"checkpoints":[]}},null]}"#;
    let none = r#"{"checkpoints":[]}"#;
    let (base, count, handle) = served(&[
        REFUSED_SIGN_IN,
        (200, read),
        (200, none),
        (200, read),
        (400, "{}"),
        (200, none),
    ]);
    let server = with_token(&base);
    let me = DeviceKeys::from_seeds(&[1; 32], &[2; 32]).expect("keys");
    server.read_ahead(0, 0, 50, me.id()).expect("batch");
    server.forget_ahead();
    assert!(server.checkpoints().expect("checkpoints").is_empty());
    assert_eq!(count.load(Ordering::SeqCst), 3, "asked of the server");

    server.read_ahead(0, 0, 50, me.id()).expect("batch");
    let _refused = server.auth_header_put(&serde_json::json!({}));
    let before = count.load(Ordering::SeqCst);
    assert!(server.checkpoints().expect("checkpoints").is_empty());
    assert_eq!(count.load(Ordering::SeqCst), before + 1);
    drop(server);
    drop(handle);
}

#[test]
fn a_server_without_batches_and_a_batch_that_asks_for_a_sign_in_get_each_call_alone() {
    use crate::transport::SyncServer;
    let needed = r#"{"error":{"code":"device_token_needed","message":"sign in"}}"#;
    let void = format!(r#"{{"answers":[null,null,null,{{"status":401,"body":{needed}}},null]}}"#);
    for answer in [
        (404, r#"{"error":{"code":"not_found"}}"#),
        (200, void.as_str()),
    ] {
        let (base, count, handle) =
            served(&[REFUSED_SIGN_IN, answer, (200, r#"{"checkpoints":[]}"#)]);
        let server = with_token(&base);
        let me = DeviceKeys::from_seeds(&[1; 32], &[2; 32]).expect("keys");
        server.read_ahead(0, 0, 50, me.id()).expect("falls back");
        assert!(server.checkpoints().expect("checkpoints").is_empty());
        assert_eq!(count.load(Ordering::SeqCst), 3, "{answer:?}");
        let _ = handle.join();
    }
}
