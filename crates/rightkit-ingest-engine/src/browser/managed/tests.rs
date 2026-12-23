use super::*;
use rightkit_browser::{InterceptFailure, InterceptStage, InterceptedRequest};
use std::future::Future;
use std::task::{Context, Poll, Waker};

fn request(resource_type: &str, stage: InterceptStage) -> InterceptedRequest {
    InterceptedRequest {
        request_id: "1".into(),
        url: "https://example.com/a".into(),
        method: "GET".into(),
        headers: vec![
            ("accept".into(), "*/*".into()),
            ("User-Agent".into(), "ua".into()),
        ],
        resource_type: resource_type.into(),
        frame_id: "f".into(),
        has_post_data: false,
        redirected_from: None,
        stage,
        response_status: None,
        response_headers: Vec::new(),
    }
}

/// The blocker's decision for one paused request. The blocker answers without waiting, so a
/// single poll with a no-op waker is enough.
fn decide(resource_type: &str, stage: InterceptStage) -> InterceptDecision {
    let blocker = resource_blocker();
    let mut pending = blocker(request(resource_type, stage));
    let mut cx = Context::from_waker(Waker::noop());
    match pending.as_mut().poll(&mut cx) {
        Poll::Ready(decision) => decision,
        Poll::Pending => panic!("the resource blocker answers without waiting"),
    }
}

#[test]
fn config_user_agent_and_headers_override_the_article_defaults() {
    let browser = ManagedBrowser::from_config(BrowserConfig {
        user_agent: Some("custom".into()),
        extra_headers: vec![("X-Test".into(), "1".into())],
        ..BrowserConfig::default()
    });
    let setup = browser.page_setup();
    assert_eq!(setup.user_agent.as_deref(), Some("custom"));
    assert_eq!(setup.headers, vec![("X-Test".to_string(), "1".to_string())]);
}

#[test]
fn resource_blocking_fails_only_the_four_heavy_types() {
    for kind in ["Image", "Media", "Font", "Stylesheet"] {
        assert_eq!(
            decide(kind, InterceptStage::Request),
            InterceptDecision::Fail(InterceptFailure::BlockedByClient),
            "{kind}"
        );
    }
    for kind in ["Document", "Script", "XHR", "Fetch"] {
        assert_eq!(
            decide(kind, InterceptStage::Request),
            InterceptDecision::Continue,
            "{kind}"
        );
    }
    // The blocker judges only the request stage; a response is never failed.
    assert_eq!(
        decide("Image", InterceptStage::Response),
        InterceptDecision::Continue
    );
}

#[test]
fn launch_options_follow_head_mode_stealth_and_profile() {
    let plain = launch_options(&BrowserConfig::default(), false);
    assert!(plain.headless);
    assert!(plain.extra_args.is_empty());
    assert_eq!(plain.profile, ProfileSpec::Temporary);

    let root = tempfile::tempdir().unwrap();
    let headed = launch_options(
        &BrowserConfig {
            head_mode: HeadMode::WithHead,
            profile_dir: Some(root.path().join("instagram")),
            ..BrowserConfig::default()
        },
        true,
    );
    assert!(!headed.headless);
    assert_eq!(
        headed.extra_args,
        vec!["--disable-blink-features=AutomationControlled".to_string()]
    );
    assert_eq!(
        headed.profile,
        ProfileSpec::Named {
            root: root.path().to_path_buf(),
            name: "instagram".into()
        }
    );
}

#[test]
fn eval_text_keeps_strings_and_serialises_the_rest() {
    assert_eq!(eval_text(Value::String("a b".into())), "a b");
    assert_eq!(eval_text(Value::Bool(true)), "true");
    assert_eq!(eval_text(serde_json::json!([1, "x"])), "[1,\"x\"]");
    assert_eq!(eval_text(Value::Null), "null");
}

#[test]
fn blocking_or_head_mode_turns_stealth_on_with_article_identity() {
    for config in [
        BrowserConfig {
            block_resources: true,
            ..BrowserConfig::default()
        },
        BrowserConfig {
            head_mode: HeadMode::WithHead,
            ..BrowserConfig::default()
        },
    ] {
        let browser = ManagedBrowser::from_config(config);
        assert!(browser.stealth);
        let setup = browser.page_setup();
        assert_eq!(setup.user_agent.as_deref(), Some(article_user_agent()));
        assert_eq!(setup.headers, article_headers());
    }
}

#[test]
fn default_config_is_not_stealth() {
    let browser = ManagedBrowser::from_config(BrowserConfig::default());
    assert!(!browser.stealth);
    let setup = browser.page_setup();
    assert!(setup.user_agent.is_none());
    assert!(setup.headers.is_empty());
    assert!(!setup.block_resources);
}

#[test]
fn calls_before_open_say_the_browser_is_not_open() {
    let browser = ManagedBrowser::from_config(BrowserConfig::default());
    assert_eq!(
        browser.eval("1", &|| false).unwrap_err(),
        "browser is not open"
    );
    assert!(browser.close().is_ok());
}
