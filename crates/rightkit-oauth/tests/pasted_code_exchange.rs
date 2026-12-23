//! A pasted authorization code is exchanged with the caller's own verifier and redirect,
//! with no loopback listener (#1128).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use rightkit_http::netpolicy::AddressPolicy;
use rightkit_http::{Client, ClientConfig};
use rightkit_oauth::{OAuthClient, OAuthConfig};

const VERIFIER: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
const REDIRECT: &str = "http://localhost:1455/auth/callback";

fn client(token_url: String) -> OAuthClient {
    let config = OAuthConfig::new("client-1", "https://auth.example.com/authorize", token_url);
    // The token server of this test runs on this machine; the default policy refuses it.
    let http = ClientConfig {
        address_policy: AddressPolicy::default().allow_loopback(),
        ..ClientConfig::default()
    };
    OAuthClient::new(config, Client::new(http)).unwrap()
}

/// One request in, one token answer out; returns the request text.
fn token_server() -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/token", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut seen = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let read = stream.read(&mut buf).unwrap();
            seen.extend_from_slice(&buf[..read]);
            let text = String::from_utf8_lossy(&seen);
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let length = head
                    .to_ascii_lowercase()
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("content-length:")
                            .map(str::trim)
                            .map(String::from)
                    })
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(0);
                if body.len() >= length {
                    break;
                }
            }
            if read == 0 {
                break;
            }
        }
        let body = r#"{"access_token":"at","token_type":"Bearer"}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        String::from_utf8_lossy(&seen).into_owned()
    });
    (url, server)
}

#[test]
fn a_pasted_code_is_exchanged_with_the_callers_verifier() {
    let (url, server) = token_server();
    let oauth = client(url);
    let request = oauth.authorization_request_for(REDIRECT, VERIFIER).unwrap();
    assert_eq!(request.code_verifier(), VERIFIER);
    assert_eq!(request.redirect_uri, REDIRECT);

    let tokens = oauth.exchange_code(&request, "pasted-code").unwrap();
    assert_eq!(tokens.access_token.expose(), "at");

    let sent = server.join().unwrap();
    assert!(
        sent.contains("application/x-www-form-urlencoded"),
        "form body"
    );
    assert!(sent.contains("code=pasted-code"));
    assert!(sent.contains(&format!("code_verifier={VERIFIER}")));
    assert!(sent.contains("redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback"));
}

#[test]
fn a_redirect_that_only_looks_like_loopback_is_refused() {
    let oauth = client("https://auth.example.com/token".into());
    for redirect in [
        "http://127.0.0.1.example.com/callback",
        "http://localhost.example.com/callback",
        "http://localhost@example.com/callback",
        "http://example.com/callback",
    ] {
        assert!(
            oauth.authorization_request_for(redirect, VERIFIER).is_err(),
            "{redirect}"
        );
    }
}
