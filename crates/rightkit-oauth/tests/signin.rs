//! Device sign-in, presets, and credential resolution against a local mock authorization
//! server. No network, no OS credential store, no real waiting.

mod common;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::common::testing::{loopback_config, MockResponse, MockServer};
use rightkit_http::{Client, ClientConfig, RetryPolicy};
use rightkit_oauth::{Clock, DeviceWait, OAuthClient, OAuthConfig, OAuthError};
use serde_json::json;

/// The default address policy refuses the `127.0.0.1` mock server, so the client starts from the
/// crate's loopback test configuration.
fn http() -> Client {
    Client::new(ClientConfig {
        retry: RetryPolicy::none(),
        ..loopback_config()
    })
}

/// Sleeping advances time instead of waiting.
#[derive(Default)]
struct VirtualClock(AtomicU64);

impl Clock for VirtualClock {
    fn now(&self) -> Duration {
        Duration::from_millis(self.0.load(Ordering::SeqCst))
    }
    fn sleep(&self, d: Duration) {
        self.0.fetch_add(d.as_millis() as u64, Ordering::SeqCst);
    }
}

fn virtual_wait() -> (DeviceWait, Arc<VirtualClock>) {
    let clock = Arc::new(VirtualClock::default());
    (
        DeviceWait {
            cancel: Arc::new(AtomicBool::new(false)),
            clock: clock.clone(),
        },
        clock,
    )
}

/// Device endpoint at `/device`, token endpoint at `/token` answering with `polls` in order
/// (GitHub style: pending states as HTTP 200 with an `error`).
fn device_server(polls: Vec<MockResponse>) -> MockServer {
    let polls = Mutex::new(polls.into_iter());
    MockServer::start(move |request, _| match request.path() {
        "/device" => {
            assert_eq!(request.header("accept"), Some("application/json"));
            MockResponse::json(
                200,
                &json!({
                    "device_code": "dev-code-1", "user_code": "WDJB-MJHT",
                    "verification_uri": "https://example.test/device",
                    "expires_in": 900, "interval": 5
                }),
            )
        }
        "/token" => {
            let form = request.form();
            assert!(form
                .iter()
                .any(|(k, v)| k == "grant_type"
                    && v == "urn:ietf:params:oauth:grant-type:device_code"));
            assert!(form
                .iter()
                .any(|(k, v)| k == "device_code" && v == "dev-code-1"));
            polls
                .lock()
                .unwrap()
                .next()
                .expect("polled more than scripted")
        }
        other => panic!("unexpected path {other}"),
    })
}

fn device_client(server: &MockServer) -> OAuthClient {
    let config = OAuthConfig::new("app-client", server.url("/authorize"), server.url("/token"))
        .with_device_authorization_url(server.url("/device"));
    OAuthClient::new(config, http()).unwrap()
}

#[test]
fn device_flow_waits_out_pending_and_slow_down_then_returns_tokens() {
    let server = device_server(vec![
        MockResponse::json(200, &json!({"error": "authorization_pending"})),
        MockResponse::json(400, &json!({"error": "slow_down", "interval": 10})),
        MockResponse::json(
            200,
            &json!({
                "access_token": "gho_device", "token_type": "bearer", "expires_in": 28800,
                "refresh_token": "ghr_device"
            }),
        ),
    ]);
    let client = device_client(&server);
    let authorization = client.begin_device().unwrap();
    assert_eq!(authorization.user_code, "WDJB-MJHT");
    assert_eq!(
        authorization.verification_uri,
        "https://example.test/device"
    );
    assert!(
        !format!("{authorization:?}").contains("dev-code-1"),
        "device code is redacted"
    );

    let (wait, clock) = virtual_wait();
    let tokens = client.finish_device(&authorization, &wait).unwrap();
    assert_eq!(tokens.access_token(), "gho_device");
    // 5 s before the first poll, 5 s after pending, then the server's 10 s after slow_down.
    assert_eq!(clock.now(), Duration::from_secs(20));
}

#[test]
fn device_flow_reports_denial_expiry_and_cancellation() {
    let denied = device_server(vec![MockResponse::json(
        400,
        &json!({"error": "access_denied"}),
    )]);
    let client = device_client(&denied);
    let authorization = client.begin_device().unwrap();
    assert!(matches!(
        client.finish_device(&authorization, &virtual_wait().0),
        Err(OAuthError::AccessDenied)
    ));

    let expired = device_server(vec![MockResponse::json(
        400,
        &json!({"error": "expired_token"}),
    )]);
    let client = device_client(&expired);
    let authorization = client.begin_device().unwrap();
    assert!(matches!(
        client.finish_device(&authorization, &virtual_wait().0),
        Err(OAuthError::DeviceCodeExpired)
    ));

    let never = device_server(vec![]);
    let client = device_client(&never);
    let authorization = client.begin_device().unwrap();
    let (wait, _) = virtual_wait();
    wait.cancel.store(true, Ordering::SeqCst);
    assert!(matches!(
        client.finish_device(&authorization, &wait),
        Err(OAuthError::Cancelled)
    ));
    assert_eq!(
        never
            .requests()
            .iter()
            .filter(|r| r.path() == "/token")
            .count(),
        0
    );
}

#[test]
fn presets_carry_endpoints_and_the_apps_own_client_id() {
    let github = OAuthConfig::github("Iv1.app-own-id", Vec::<String>::new());
    assert_eq!(
        github.device_authorization_url.as_deref(),
        Some("https://github.com/login/device/code")
    );
    assert_eq!(
        github.token_url,
        "https://github.com/login/oauth/access_token"
    );
    assert_eq!(github.client_id, "Iv1.app-own-id");
    let google = OAuthConfig::google("g-id", ["https://www.googleapis.com/auth/gmail.readonly"]);
    assert!(google.device_authorization_url.is_some());
    assert!(OAuthConfig::cloudflare("cf", ["account:read"])
        .device_authorization_url
        .is_none());

    // A registration that fixes the redirect is honoured exactly.
    let openai =
        OAuthConfig::openai("app-id", ["openid"]).with_redirect("localhost", 0, "/auth/callback");
    let flow = OAuthClient::new(openai, http())
        .unwrap()
        .begin_loopback()
        .unwrap();
    assert!(flow.request.redirect_uri.starts_with("http://localhost:"));
    assert!(flow.request.redirect_uri.ends_with("/auth/callback"));
    assert!(flow
        .request
        .authorization_url
        .starts_with("https://auth.openai.com/oauth/authorize?"));

    let bad =
        OAuthConfig::github("x", Vec::<String>::new()).with_redirect("evil.example", 0, "/cb");
    assert!(matches!(
        OAuthClient::new(bad, http()),
        Err(OAuthError::InvalidConfig(_))
    ));
}
