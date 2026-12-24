use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

const PROFILE: &str = "https://gmail.googleapis.com/gmail/v1/users/me/profile";

/// A server on this computer that answers every request with `status` and `extra` headers, and keeps
/// what it received.
fn stand_in(status: &'static str, extra: String) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            log.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&head).to_lowercase());
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
            );
        }
    });
    (address, seen)
}

#[test]
fn an_address_that_is_not_loopback_is_refused() {
    for address in [
        "https://gmail.googleapis.com",
        "http://gmail.googleapis.com",
        "http://192.0.2.1:8080",
        "http://10.0.0.2:8080",
        "http://0.0.0.0:8080",
        "http://[2001:db8::1]:8080",
        "http://[::ffff:192.0.2.1]:8080",
        "http://localhost:8080",
        "http://127.0.0.1.example.com:8080",
        "http://127.0.0.1:8080@example.com",
        "http://user@127.0.0.1:8080",
        "http://127.0.0.1:8080/path",
        "http://127.0.0.2:8080",
        "http://127.0.0.1:0",
        "http://127.0.0.1",
        "https://127.0.0.1:8080",
        "127.0.0.1:8080",
        "",
    ] {
        assert!(
            matches!(
                Google::for_loopback(address),
                Err(GoogleError::Http { status: 403, .. })
            ),
            "{address:?} was taken"
        );
    }
    for address in ["http://127.0.0.1:8080", "http://[::1]:8080"] {
        assert!(Google::for_loopback(address).is_ok(), "{address}");
    }
}

#[tokio::test]
async fn a_gmail_call_reaches_the_stand_in_with_its_path_and_token() {
    let (address, seen) = stand_in("200 OK", String::new());
    let g = Google::for_loopback(&address).unwrap();
    let _: serde_json::Value = g
        .get_json(PROFILE, &[("format", "full".to_string())])
        .await
        .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].starts_with("get /gmail/v1/users/me/profile?format=full "));
    assert!(seen[0].contains(&format!("authorization: bearer {STAND_IN_TOKEN}")));
}

#[tokio::test]
async fn a_call_to_another_service_is_refused_and_nothing_is_sent() {
    let (address, seen) = stand_in("200 OK", String::new());
    let g = Google::for_loopback(&address).unwrap();
    for url in [
        "https://www.googleapis.com/drive/v3/files",
        "https://gmail.googleapis.com.example.com/gmail/v1/users/me/profile",
        "http://gmail.googleapis.com/gmail/v1/users/me/profile",
    ] {
        let answer: Result<serde_json::Value, _> = g.get_json(url, &[]).await;
        assert!(
            matches!(answer, Err(GoogleError::Http { status: 403, .. })),
            "{url}"
        );
    }
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let (target, reached) = stand_in("200 OK", String::new());
    let (address, seen) = stand_in("302 Found", format!("Location: {target}/elsewhere\r\n"));
    let g = Google::for_loopback(&address).unwrap();
    let answer: Result<serde_json::Value, _> = g.get_json(PROFILE, &[]).await;
    assert!(answer.is_err());
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert!(reached.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_refused_token_is_an_auth_error_and_is_not_refreshed() {
    let (address, seen) = stand_in("401 Unauthorized", String::new());
    let g = Google::for_loopback(&address).unwrap();
    let answer: Result<serde_json::Value, _> = g.get_json(PROFILE, &[]).await;
    assert!(matches!(answer, Err(GoogleError::Auth(_))));
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failed_post_is_not_sent_again() {
    let (address, seen) = stand_in("503 Service Unavailable", String::new());
    let g = Google::for_loopback(&address).unwrap();
    let send = "https://gmail.googleapis.com/gmail/v1/users/me/drafts/send";
    let answer = g.post_no_content(send, &serde_json::json!({})).await;
    assert!(answer.unwrap_err().delivery_uncertain());
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_attachment_larger_than_a_json_answer_downloads() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0u8; 4096];
        let _ = std::io::Read::read(&mut stream, &mut request).unwrap();
        let body = format!("{{\"data\":\"{}\"}}", "A".repeat(36 * 1024 * 1024));
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        // The client may hang up as soon as it sees a length it will not take.
        let _ = std::io::Write::write_all(&mut stream, head.as_bytes());
        let _ = std::io::Write::write_all(&mut stream, body.as_bytes());
    });
    let g = Google::for_loopback(&address).unwrap();
    let bytes = crate::attachments::download_attachment_with(&g, "m1", "a1")
        .await
        .unwrap();
    assert_eq!(bytes.len(), 27 * 1024 * 1024);
}

/// A mailbox whose cursor is too old and whose one message answers `message`.
fn forgotten_cursor(message: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0u8; 4096];
            let read = std::io::Read::read(&mut stream, &mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..read]).into_owned();
            let (status, body) = if request.contains("/history?") {
                ("404 Not Found", "")
            } else if request.contains("/profile") {
                ("200 OK", r#"{"historyId":"9"}"#)
            } else if request.contains("/messages/a?") {
                (message, "")
            } else {
                ("200 OK", r#"{"messages":[{"id":"a"}]}"#)
            };
            let answer = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = std::io::Write::write_all(&mut stream, answer.as_bytes());
        }
    });
    address
}

#[tokio::test]
async fn a_reconcile_that_could_not_read_a_message_keeps_the_old_cursor() {
    use crate::discovery::{discover, Discovery};
    for (answer, kept) in [("400 Bad Request", "1"), ("404 Not Found", "9")] {
        let g = Google::for_loopback(&forgotten_cursor(answer)).unwrap();
        let found = discover(g, Some("1".into()), "INBOX".into(), 0, 10)
            .await
            .unwrap();
        let Discovery::Reconcile { cursor, .. } = found else {
            panic!("expected a reconcile");
        };
        assert_eq!(cursor, kept, "{answer}");
    }
}
