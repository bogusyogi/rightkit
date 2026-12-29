use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use rightkit_reddit_reader::protocol::RedditThread;
use rightkit_reddit_reader::{Fail, Reader, ReaderConfig, ReaderPort};
use rightkit_social_publish::protocol::Scope;
use rightkit_social_publish::util::ChannelLookup;
use serde_json::json;

struct MemoryPort {
    known_scope: Scope,
    base_url: String,
    rows: Mutex<BTreeMap<(String, String, String, String), RedditThread>>,
}

impl MemoryPort {
    fn new(known_scope: Scope, base_url: impl Into<String>) -> Self {
        Self {
            known_scope,
            base_url: base_url.into(),
            rows: Mutex::new(BTreeMap::new()),
        }
    }

    fn key(scope: &Scope, thread_id: &str) -> (String, String, String, String) {
        (
            scope.venture.clone(),
            scope.channel.clone(),
            scope.account.clone(),
            thread_id.to_string(),
        )
    }
}

impl ChannelLookup for MemoryPort {
    fn channel_known(
        &self,
        venture: &str,
        channel: &str,
        account: Option<&str>,
    ) -> Result<bool, Fail> {
        Ok(self.known_scope.venture == venture
            && self.known_scope.channel == channel
            && account.is_none_or(|a| self.known_scope.account == a))
    }
}

impl ReaderPort for MemoryPort {
    fn base_url(&self, _platform: &str, given: Option<&str>) -> Result<String, Fail> {
        Ok(given.unwrap_or(&self.base_url).to_string())
    }

    fn store_threads(&self, scope: &Scope, threads: &[RedditThread]) -> Result<i64, Fail> {
        let mut guard = self.rows.lock().expect("lock rows");
        let mut inserted = 0i64;
        for thread in threads {
            let key = Self::key(scope, &thread.thread_id);
            if let std::collections::btree_map::Entry::Vacant(slot) = guard.entry(key) {
                slot.insert(thread.clone());
                inserted += 1;
            }
        }
        Ok(inserted)
    }

    fn list_threads(&self, scope: &Scope) -> Result<Vec<RedditThread>, Fail> {
        let guard = self.rows.lock().expect("lock rows");
        let mut out: Vec<RedditThread> = guard
            .values()
            .filter(|t| t.scope == *scope)
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.thread_id.cmp(&a.thread_id))
        });
        Ok(out)
    }
}

fn spawn_one_shot_http(
    status_line: &'static str,
    extra_headers: &'static str,
    body: String,
) -> (String, Arc<Mutex<String>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let captured = Arc::new(Mutex::new(String::new()));
    let captured_ref = Arc::clone(&captured);

    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        req_buf.extend_from_slice(&chunk[..n]);
                        if req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            *captured_ref.lock().expect("capture lock") =
                String::from_utf8_lossy(&req_buf).into_owned();
            let response = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra_headers}\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });

    (format!("http://{}", addr), captured, handle)
}

fn test_scope() -> Scope {
    Scope {
        venture: "v1".into(),
        channel: "ch1".into(),
        account: "acct1".into(),
    }
}

fn config() -> ReaderConfig<'static> {
    ReaderConfig {
        platform: "reddit",
        user_agent: "RightKitTestReader/0.1",
    }
}

#[test]
fn input_validation_rejects_missing_now_bad_subreddit_and_unknown_scope_without_network() {
    let scope = test_scope();
    let port = MemoryPort::new(scope.clone(), "http://127.0.0.1:1");
    let reader = Reader::new(&port, config());

    let missing_now = reader
        .fetch(json!({
            "scope": scope,
            "subreddit": "rust"
        }))
        .expect_err("missing now must fail");
    assert_eq!(missing_now.0, "bad_input");

    for bad_sub in [
        "",
        "r/rust",
        "rust/new",
        "rust.lang",
        "rust lang",
        "a_very_long_subreddit_name",
    ] {
        let err = reader
            .fetch(json!({
                "scope": scope,
                "subreddit": bad_sub,
                "now": "2026-12-01T12:00:00Z"
            }))
            .expect_err("invalid subreddit must fail");
        assert_eq!(err.0, "bad_input", "subreddit {bad_sub:?}");
    }

    let foreign = reader
        .fetch(json!({
            "scope": {"venture": "other", "channel": "ch1", "account": "acct1"},
            "subreddit": "rust",
            "now": "2026-12-01T12:00:00Z"
        }))
        .expect_err("unknown scope must fail");
    assert_eq!(foreign.0, "foreign_scope");

    let foreign_list = reader
        .list(json!({
            "scope": {"venture": "other", "channel": "ch1", "account": "acct1"}
        }))
        .expect_err("unknown scope on list must fail");
    assert_eq!(foreign_list.0, "foreign_scope");
}

#[test]
fn fetch_uses_anonymous_get_rewrites_permalinks_and_preserves_first_fetched_at_on_replay() {
    let listing = json!({
        "data": {
            "children": [
                {
                    "data": {
                        "id": "abc123",
                        "subreddit": "rust",
                        "title": "First thread",
                        "author": "alice",
                        "permalink": "/r/rust/comments/abc123/first/",
                        "created_utc": 1_764_590_000.0,
                        "score": 42,
                        "num_comments": 7
                    }
                },
                {
                    "data": {
                        "id": "def456",
                        "title": "Second thread",
                        "author": "bob",
                        "permalink": "/r/rust/comments/def456/second/",
                        "created_utc": 1_764_590_500.0,
                        "score": 10,
                        "num_comments": 0
                    }
                }
            ]
        }
    })
    .to_string();

    let (base_1, captured_1, handle_1) = spawn_one_shot_http("200 OK", "", listing.clone());
    let scope = test_scope();
    let port = MemoryPort::new(scope.clone(), base_1);
    let reader = Reader::new(&port, config());

    let out_1 = reader
        .fetch(json!({
            "scope": scope,
            "subreddit": "rust",
            "now": "2026-12-01T12:00:00Z"
        }))
        .expect("first fetch succeeds");
    handle_1.join().expect("server 1 join");

    let raw_req = captured_1
        .lock()
        .expect("captured lock")
        .to_ascii_lowercase();
    assert!(
        raw_req.starts_with("get /reddit/r/rust/new.json http/1.1"),
        "unexpected request line: {raw_req}"
    );
    assert!(raw_req.contains("user-agent: rightkittestreader/0.1"));
    assert!(
        !raw_req.contains("authorization:"),
        "anonymous GET must never send Authorization"
    );
    assert!(
        !raw_req.contains("cookie:"),
        "anonymous GET must never send Cookie"
    );

    assert_eq!(out_1["seen"], 2);
    assert_eq!(out_1["stored"], 2);
    assert_eq!(out_1["already_stored"], 0);

    // Replay the same listing with a later `now`: zero new rows, original fetched_at preserved.
    let (base_2, _, handle_2) = spawn_one_shot_http("200 OK", "", listing);
    let out_2 = reader
        .fetch(json!({
            "scope": scope,
            "subreddit": "rust",
            "base_url": base_2,
            "now": "2026-12-02T12:00:00Z"
        }))
        .expect("replay fetch succeeds");
    handle_2.join().expect("server 2 join");
    assert_eq!(out_2["seen"], 2);
    assert_eq!(out_2["stored"], 0);
    assert_eq!(out_2["already_stored"], 2);

    let listed = reader
        .list(json!({"scope": scope}))
        .expect("list stored threads");
    let threads = listed["threads"].as_array().expect("threads array");
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0]["thread_id"], "def456");
    assert_eq!(threads[0]["subreddit"], "rust");
    assert_eq!(
        threads[0]["permalink"],
        "https://www.reddit.com/r/rust/comments/def456/second/"
    );
    assert_eq!(threads[0]["fetched_at"], "2026-12-01T12:00:00Z");
    assert_eq!(
        threads[1]["permalink"],
        "https://www.reddit.com/r/rust/comments/abc123/first/"
    );
}

#[test]
fn rate_limit_server_error_and_partial_bad_listing_store_nothing() {
    let scope = test_scope();

    let (base_429, _, handle_429) =
        spawn_one_shot_http("429 Too Many Requests", "Retry-After: 45\r\n", "{}".into());
    let port = MemoryPort::new(scope.clone(), base_429);
    let reader = Reader::new(&port, config());
    let err_429 = reader
        .fetch(json!({
            "scope": scope,
            "subreddit": "rust",
            "now": "2026-12-01T12:00:00Z"
        }))
        .expect_err("429 must fail");
    handle_429.join().expect("429 join");
    assert_eq!(err_429.0, "rate_limited");
    assert!(err_429.1.contains("45s"), "got {}", err_429.1);
    assert!(port.list_threads(&scope).expect("list").is_empty());

    let (base_500, _, handle_500) =
        spawn_one_shot_http("500 Internal Server Error", "", "oops".into());
    let err_500 = reader
        .fetch(json!({
            "scope": scope,
            "subreddit": "rust",
            "base_url": base_500,
            "now": "2026-12-01T12:00:00Z"
        }))
        .expect_err("500 must fail");
    handle_500.join().expect("500 join");
    assert_eq!(err_500.0, "server_error");
    assert!(port.list_threads(&scope).expect("list").is_empty());

    let bad_listing = json!({
        "data": {
            "children": [
                {
                    "data": {
                        "id": "good1",
                        "title": "Valid",
                        "author": "alice",
                        "permalink": "/r/rust/comments/good1/ok/",
                        "created_utc": 1_764_590_000.0,
                        "score": 5,
                        "num_comments": 1
                    }
                },
                {
                    "data": {
                        "id": "bad2",
                        "title": "Spoofed host",
                        "author": "mallory",
                        "permalink": "https://evil.example/r/rust/x",
                        "created_utc": 1_764_590_000.0,
                        "score": 5,
                        "num_comments": 1
                    }
                }
            ]
        }
    })
    .to_string();
    let (base_bad, _, handle_bad) = spawn_one_shot_http("200 OK", "", bad_listing);
    let err_bad = reader
        .fetch(json!({
            "scope": scope,
            "subreddit": "rust",
            "base_url": base_bad,
            "now": "2026-12-01T12:00:00Z"
        }))
        .expect_err("one bad child must reject entire listing");
    handle_bad.join().expect("bad listing join");
    assert_eq!(err_bad.0, "bad_response");
    assert!(
        port.list_threads(&scope).expect("list").is_empty(),
        "no partial listing may be stored"
    );
}
