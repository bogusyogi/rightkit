#![cfg(feature = "google")]
use super::*;
use crate::testing::{loopback_config, MockResponse, MockServer};
use serde_json::json;

#[test]
fn registration_posts_documented_json_and_returns_credentials() {
    let server = MockServer::start(|_, _| {
        MockResponse::json(
            200,
            &json!({"id":"1","name":"PostRight","client_id":"cid","client_secret":"csecret",
                        "redirect_uris":["https://app.example/cb"],"scopes":["write:statuses"]}),
        )
    });
    let http = Client::new(loopback_config());
    let app = register_at(
        &http,
        &server.url(""),
        "PostRight",
        &["https://app.example/cb"],
        &["write:statuses", "read:accounts"],
        Some("https://postright.example"),
    )
    .unwrap();
    assert_eq!(app.client_id, "cid");
    assert_eq!(app.client_secret.expose(), "csecret");
    assert_eq!(
        app.redirect_uris,
        vec!["https://app.example/cb".to_string()]
    );
    assert!(!format!("{app:?}").contains("csecret"));
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path(), "/api/v1/apps");
    assert_eq!(requests[0].header("accept"), Some("application/json"));
    let body = requests[0].body_json();
    assert_eq!(body["client_name"], "PostRight");
    assert_eq!(body["redirect_uris"], json!(["https://app.example/cb"]));
    assert_eq!(body["scopes"], "write:statuses read:accounts");
    assert_eq!(body["website"], "https://postright.example");
}

#[test]
fn registration_failures_carry_status_only() {
    for (status, body) in [
        (422, json!({"error":"Validation failed: csecret"})),
        (200, json!({"client_id":"cid"})),
        (200, json!({"client_secret":"csecret"})),
    ] {
        let server = MockServer::start(move |_, _| MockResponse::json(status, &body));
        let http = Client::new(loopback_config());
        let err = register_at(
            &http,
            &server.url(""),
            "App",
            &["https://a.example/cb"],
            &[],
            None,
        )
        .unwrap_err();
        assert!(
            matches!(err, ServerAuthError::RegistrationFailure { status: Some(s) } if s == status)
        );
        assert!(!format!("{err} {err:?}").contains("csecret"));
        assert_eq!(server.requests().len(), 1, "never retried");
    }
}

#[test]
fn registration_rejects_bad_input_before_any_request() {
    let http = Client::new(loopback_config());
    for instance in [
        "http://mastodon.example",
        "https://user:pw@mastodon.example",
        "https://mastodon.example/path",
        "https://mastodon.example/?q=1",
        "https://mastodon.example/#f",
        "not a url",
    ] {
        assert!(matches!(
            register_mastodon_app(&http, instance, "App", &["https://a.example/cb"], &[], None),
            Err(ServerAuthError::InvalidConfig)
        ));
    }
    assert!(matches!(
        register_mastodon_app(
            &http,
            "https://mastodon.example",
            "",
            &["https://a.example/cb"],
            &[],
            None
        ),
        Err(ServerAuthError::InvalidConfig)
    ));
    assert!(matches!(
        register_mastodon_app(&http, "https://mastodon.example", "App", &[], &[], None),
        Err(ServerAuthError::InvalidConfig)
    ));
}
