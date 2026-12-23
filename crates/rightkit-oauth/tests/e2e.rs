mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use crate::common::testing::{loopback_config, MockResponse, MockServer};
use rightkit_http::{Client, ClientConfig, RetryPolicy};
use rightkit_oauth::{OAuthClient, OAuthConfig, OAuthError};

/// The default address policy refuses the `127.0.0.1` mock servers below, so every client in
/// this file starts from the crate's loopback test configuration.
fn client() -> Client {
    Client::new(ClientConfig {
        retry: RetryPolicy::none(),
        ..loopback_config()
    })
}

#[test]
fn google_preset_uses_offline_pkce_consent_defaults() {
    let config = OAuthConfig::google("client", ["openid", "email"]);
    let oauth = OAuthClient::new(config, client()).unwrap();
    let flow = oauth.begin_loopback().unwrap();
    assert!(flow
        .request
        .authorization_url
        .starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    assert!(flow
        .request
        .authorization_url
        .contains("access_type=offline"));
    assert!(flow.request.authorization_url.contains("prompt=consent"));
    assert!(flow
        .request
        .authorization_url
        .contains("code_challenge_method=S256"));
}

#[test]
fn loopback_pkce_state_and_exact_token_exchange() {
    let token_server = MockServer::start(|request, _| {
        assert_eq!(request.method, "POST");
        assert_eq!(request.path(), "/token");
        let form = request.form();
        assert!(form
            .iter()
            .any(|(k, v)| k == "grant_type" && v == "authorization_code"));
        assert!(form.iter().any(|(k, v)| k == "code" && v == "code-123"));
        assert!(form
            .iter()
            .any(|(k, v)| k == "code_verifier" && !v.is_empty()));
        assert!(form
            .iter()
            .any(|(k, v)| k == "redirect_uri" && v.starts_with("http://127.0.0.1:")));
        MockResponse::json(
            200,
            &serde_json::json!({
                "access_token": "access-abc", "token_type": "Bearer", "expires_in": 3600,
                "refresh_token": "refresh-abc", "scope": "mail.read"
            }),
        )
    });
    let config = OAuthConfig::new(
        "desktop-client",
        token_server.url("/authorize"),
        token_server.url("/token"),
    )
    .with_scope("mail.read");
    let oauth = Arc::new(OAuthClient::new(config, client()).unwrap());
    let flow = oauth.begin_loopback().unwrap();
    assert!(flow
        .request
        .authorization_url
        .contains("code_challenge_method=S256"));
    assert!(flow.request.authorization_url.contains("scope=mail.read"));
    let callback_url = flow.request.redirect_uri.clone();
    let state = flow.request.state.clone();
    let callback_port = callback_url
        .rsplit(':')
        .next()
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let join = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(("127.0.0.1", callback_port)).unwrap();
        write!(stream, "GET /oauth/callback?code=code-123&state={} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n", rightkit_http::percent_encode(&state)).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.contains("Authorization complete"));
    });
    let tokens = oauth.finish_loopback(flow, Duration::from_secs(2)).unwrap();
    join.join().unwrap();
    assert_eq!(tokens.access_token(), "access-abc");
    assert_eq!(
        tokens.refresh_token.as_ref().unwrap().expose(),
        "refresh-abc"
    );
    assert_eq!(token_server.request_count(), 1);
}

#[test]
fn state_mismatch_is_rejected_before_token_request() {
    let token_server = MockServer::start(|_, _| {
        MockResponse::json(200, &serde_json::json!({"access_token": "never"}))
    });
    let config = OAuthConfig::new(
        "client",
        token_server.url("/authorize"),
        token_server.url("/token"),
    );
    let oauth = Arc::new(OAuthClient::new(config, client()).unwrap());
    let flow = oauth.begin_loopback().unwrap();
    let callback_port = flow
        .request
        .redirect_uri
        .rsplit(':')
        .next()
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let join = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(("127.0.0.1", callback_port)).unwrap();
        stream
            .write_all(
                b"GET /oauth/callback?code=x&state=wrong HTTP/1.1\r\nHost: localhost\r\n\r\n",
            )
            .unwrap();
    });
    assert!(matches!(
        oauth.finish_loopback(flow, Duration::from_secs(2)),
        Err(OAuthError::StateMismatch)
    ));
    join.join().unwrap();
    assert_eq!(token_server.request_count(), 0);
}

#[test]
fn refresh_preserves_old_refresh_token_and_invalid_grant_requires_reauth() {
    let calls = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let calls2 = calls.clone();
    let token_server = MockServer::start(move |_, _| {
        let mut count = calls2.lock().unwrap();
        *count += 1;
        if *count == 1 {
            MockResponse::json(
                200,
                &serde_json::json!({"access_token": "new-access", "expires_in": 600}),
            )
        } else {
            MockResponse::json(
                400,
                &serde_json::json!({"error": "invalid_grant", "error_description": "revoked"}),
            )
        }
    });
    let config = OAuthConfig::new(
        "client",
        token_server.url("/authorize"),
        token_server.url("/token"),
    );
    let oauth = OAuthClient::new(config, client()).unwrap();
    let current = rightkit_oauth::TokenSet {
        access_token: rightkit_http::Secret::new("old-access"),
        token_type: "Bearer".into(),
        expires_in: Some(Duration::from_secs(1)),
        refresh_token: Some(rightkit_http::Secret::new("keep-me")),
        scope: None,
        id_token: None,
        obtained_at: std::time::SystemTime::now(),
    };
    let refreshed = oauth.refresh(&current).unwrap();
    assert_eq!(refreshed.access_token(), "new-access");
    assert_eq!(
        refreshed.refresh_token.as_ref().unwrap().expose(),
        "keep-me"
    );
    assert!(matches!(
        oauth.refresh(&refreshed),
        Err(OAuthError::NeedsReauth)
    ));
}

#[test]
fn slow_loris_oversized_and_debug_redaction() {
    let oauth = OAuthClient::new(
        OAuthConfig::new(
            "c",
            "http://127.0.0.1:1/authorize",
            "http://127.0.0.1:1/token",
        ),
        client(),
    )
    .unwrap();
    let port_of = |uri: &str| {
        uri.rsplit(':')
            .next()
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .parse::<u16>()
            .unwrap()
    };

    // Debug output never carries the PKCE verifier.
    let flow = oauth.begin_loopback().unwrap();
    let verifier = flow.request.code_verifier().to_string();
    assert!(verifier.len() >= 43);
    let dbg = format!("{:?} {:?}", flow, flow.request);
    assert!(
        !dbg.contains(&verifier),
        "verifier leaked into Debug: {dbg}"
    );
    assert!(dbg.contains("redacted"));
    drop(flow);

    // Slow-loris: bytes trickle in, newline never arrives; the absolute deadline fires.
    let flow = oauth.begin_loopback().unwrap();
    let port = port_of(&flow.request.redirect_uri);
    let drip = std::thread::spawn(move || {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        for _ in 0..40 {
            if s.write_all(b"G").is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let started = std::time::Instant::now();
    let err = oauth
        .finish_loopback(flow, Duration::from_secs(1))
        .unwrap_err();
    let elapsed = started.elapsed();
    drip.join().unwrap();
    assert!(
        matches!(&err, OAuthError::Callback(m) if m.contains("timed out")),
        "{err:?}"
    );
    assert!(
        elapsed < Duration::from_millis(2500),
        "deadline must be absolute, took {elapsed:?}"
    );

    // Oversized request line (no newline within the cap) is rejected.
    let flow = oauth.begin_loopback().unwrap();
    let port = port_of(&flow.request.redirect_uri);
    let big = std::thread::spawn(move || {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let _ = s.write_all(
            format!(
                "GET /oauth/callback?code={} HTTP/1.1\r\n\r\n",
                "a".repeat(64 * 1024)
            )
            .as_bytes(),
        );
        let mut sink = Vec::new();
        let _ = s.read_to_end(&mut sink);
    });
    let err = oauth
        .finish_loopback(flow, Duration::from_secs(3))
        .unwrap_err();
    big.join().unwrap();
    assert!(
        matches!(&err, OAuthError::Callback(m) if m.contains("too long")),
        "{err:?}"
    );
}

fn retrying_client() -> Client {
    Client::new(ClientConfig {
        retry: RetryPolicy {
            max_attempts: 3,
            initial_backoff: Duration::from_millis(5),
            max_backoff: Duration::from_millis(10),
            jitter: 0.0,
            ..RetryPolicy::default()
        },
        ..loopback_config()
    })
}

/// A token POST (refresh rotates a single-use refresh token) is not replayed after a 5xx.
#[test]
fn token_post_is_not_replayed_after_a_5xx() {
    let token_server = MockServer::start(|_, _| MockResponse::text(503, "busy"));
    let config = OAuthConfig::new(
        "client",
        token_server.url("/authorize"),
        token_server.url("/token"),
    );
    let oauth = OAuthClient::new(config, retrying_client()).unwrap();
    let current = rightkit_oauth::TokenSet {
        access_token: rightkit_http::Secret::new("old-access"),
        token_type: "Bearer".into(),
        expires_in: Some(Duration::from_secs(1)),
        refresh_token: Some(rightkit_http::Secret::new("single-use")),
        scope: None,
        id_token: None,
        obtained_at: std::time::SystemTime::now(),
    };
    // The mock must actually be reached (a denied destination would also be an error, with
    // zero requests): the 503 comes back as the provider status, and was sent exactly once.
    let err = oauth.refresh(&current).unwrap_err();
    assert!(
        matches!(&err, OAuthError::Provider { status: 503, .. }),
        "{err:?}"
    );
    assert_eq!(token_server.request_count(), 1);
}

// Third read, finding 4: a provider that echoes a submitted credential must not make
// `OAuthError` repeat it, on the HTTP 400 path or on the HTTP 200 path.
fn refresh_with_echo(status: u16) -> OAuthError {
    let token_server = MockServer::start(move |_, _| {
        MockResponse::json(
            status,
            &serde_json::json!({
                "error": "invalid_request",
                "error_description": "rejected single-use"
            }),
        )
    });
    let config = OAuthConfig::new(
        "client",
        token_server.url("/authorize"),
        token_server.url("/token"),
    );
    let oauth = OAuthClient::new(config, client()).unwrap();
    let current = rightkit_oauth::TokenSet {
        access_token: rightkit_http::Secret::new("old-access"),
        token_type: "Bearer".into(),
        expires_in: None,
        refresh_token: Some(rightkit_http::Secret::new("single-use")),
        scope: None,
        id_token: None,
        obtained_at: std::time::SystemTime::now(),
    };
    oauth.refresh(&current).unwrap_err()
}

#[test]
fn provider_errors_do_not_echo_the_submitted_refresh_token() {
    for status in [400u16, 200] {
        let err = refresh_with_echo(status);
        assert!(matches!(err, OAuthError::Provider { .. }), "{err:?}");
        let text = format!("{err} {err:?}");
        assert!(!text.contains("single-use"), "HTTP {status}: {text}");
        assert!(text.contains("[redacted]"), "HTTP {status}: {text}");
    }
}

/// Orthic-Labs/rightkit#279: a stray request on another path does not end the flow; the exact
/// path with the right state completes it; an embedded-webview opener is refused unopened.
#[test]
fn default_browser_sign_in_ignores_other_paths_and_refuses_webviews() {
    use rightkit_oauth::browser::{BrowserOpener, SignInSurface};

    struct Webview;
    impl BrowserOpener for Webview {
        fn surface(&self) -> SignInSurface {
            SignInSurface::EmbeddedWebview
        }
        fn open(&self, _url: &str) -> Result<(), OAuthError> {
            panic!("a webview opener must never be called");
        }
    }

    let oauth = OAuthClient::new(OAuthConfig::google("client", ["openid"]), client()).unwrap();
    assert!(matches!(
        oauth.sign_in_with_browser(&Webview, Duration::from_millis(200)),
        Err(OAuthError::EmbeddedWebviewRefused)
    ));

    // Non-https, non-loopback authorization URLs never reach the OS handler. The config is
    // refused at construction (so no client, and no opener call, can exist for it), and the
    // opener-side check refuses the same URL independently.
    let Err(err) = OAuthClient::new(
        OAuthConfig::new(
            "c",
            "http://example.com/authorize",
            "http://example.com/token",
        ),
        client(),
    ) else {
        panic!("a plain-http, non-loopback provider must be refused at construction");
    };
    assert!(matches!(err, OAuthError::InvalidConfig(_)), "{err:?}");
    assert!(matches!(
        rightkit_oauth::browser::check_authorization_url("http://example.com/authorize"),
        Err(OAuthError::UnsafeAuthorizationUrl(_))
    ));

    // Wrong path is ignored, then the exact path with a bad state is a state mismatch.
    let err = oauth
        .sign_in_with_browser(
            &|url: &str| {
                let redirect = url
                    .split("redirect_uri=")
                    .nth(1)
                    .and_then(|r| r.split('&').next())
                    .unwrap()
                    .replace("%3A", ":")
                    .replace("%2F", "/");
                let port: u16 = redirect
                    .split(':')
                    .nth(2)
                    .and_then(|p| p.split('/').next())
                    .unwrap()
                    .parse()
                    .unwrap();
                std::thread::spawn(move || {
                    for target in ["/favicon.ico", "/oauth/callback?code=x&state=wrong"] {
                        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
                            let _ = s.write_all(
                                format!("GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes(),
                            );
                            let mut sink = Vec::new();
                            let _ = s.read_to_end(&mut sink);
                        }
                    }
                });
                Ok(())
            },
            Duration::from_secs(3),
        )
        .unwrap_err();
    assert!(matches!(err, OAuthError::StateMismatch), "{err:?}");
}
