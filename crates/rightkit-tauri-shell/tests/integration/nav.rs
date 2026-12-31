//! Navigation and window-open policy through the public `nav` API. Moved from the crate source; test names
//! and assertions are unchanged.

use rightkit_tauri_shell::nav::*;

use std::collections::BTreeMap;

use tauri::Url;

fn url(s: &str) -> Url {
    Url::parse(s).unwrap()
}

fn release_policy() -> NavPolicy {
    NavPolicy {
        allow_loopback: false,
        broker_host: Some("open.viewright.invalid".into()),
        ..NavPolicy::default()
    }
}

#[test]
fn app_content_loads_in_place_web_leaves_and_unknown_schemes_are_blocked() {
    let p = release_policy();
    assert_eq!(
        p.decide(&url("tauri://localhost/index.html")),
        NavDecision::Allow
    );
    assert_eq!(
        p.decide(&url("http://tauri.localhost/settings")),
        NavDecision::Allow
    );
    assert_eq!(
        p.decide(&url("https://example.com/a")),
        NavDecision::External {
            url: "https://example.com/a".into()
        }
    );
    assert_eq!(
        p.decide(&url("mailto:hi@example.com")),
        NavDecision::External {
            url: "mailto:hi@example.com".into()
        }
    );
    assert_eq!(
        p.decide(&url("file:///C:/Windows/win.ini")),
        NavDecision::Block
    );
    assert_eq!(p.decide(&url("javascript:alert(1)")), NavDecision::Block);
    // Loopback (a dev server) is only in place when allowed.
    assert!(matches!(
        p.decide(&url("http://localhost:5173/")),
        NavDecision::External { .. }
    ));
    let dev = NavPolicy {
        allow_loopback: true,
        ..release_policy()
    };
    assert_eq!(
        dev.decide(&url("http://localhost:5173/")),
        NavDecision::Allow
    );
}

#[test]
fn the_open_broker_forwards_only_external_schemes() {
    let p = release_policy();
    let ok = url("https://open.viewright.invalid/?target=https%3A%2F%2Fexample.com%2Fdoc");
    assert_eq!(
        p.decide(&ok),
        NavDecision::External {
            url: "https://example.com/doc".into()
        }
    );
    let bad = url("https://open.viewright.invalid/?target=file%3A%2F%2F%2Fetc%2Fpasswd");
    assert_eq!(p.decide(&bad), NavDecision::Block);
    assert_eq!(
        p.decide(&url("https://open.viewright.invalid/")),
        NavDecision::Block
    );
    assert!(!external_scheme_allowed("https://example.com/\u{7}bell"));
    assert!(!external_scheme_allowed("javascript:alert(1)"));
}

#[test]
fn only_sized_popups_to_pinned_oauth_origins_open_in_app() {
    let p = release_policy();
    let github = url("https://github.com/login/oauth/authorize?client_id=x");
    let app = url("tauri://localhost/");
    assert_eq!(
        p.decide_window_open(&github, true, Some(&app)),
        WindowOpenDecision::Popup
    );
    assert!(matches!(
        p.decide_window_open(&github, false, Some(&app)),
        WindowOpenDecision::External { .. }
    ));
    let foreign_opener = url("https://evil.example/");
    assert!(matches!(
        p.decide_window_open(&github, true, Some(&foreign_opener)),
        WindowOpenDecision::External { .. }
    ));
    assert!(matches!(
        p.decide_window_open(&url("https://evil.example/x"), true, Some(&app)),
        WindowOpenDecision::External { .. }
    ));
    assert_eq!(
        p.decide_window_open(&url("file:///x"), true, Some(&app)),
        WindowOpenDecision::Deny
    );
    assert_eq!(
        origin_of(&url("https://github.com:443/a")).as_deref(),
        Some("https://github.com")
    );
    assert_eq!(
        origin_of(&url("http://127.0.0.1:8080/")).as_deref(),
        Some("http://127.0.0.1:8080")
    );
}

#[test]
fn a_host_can_add_internal_schemes_and_the_default_set_is_unchanged() {
    let default = release_policy();
    assert_eq!(
        default.decide(&url("pulse-app://localhost/x")),
        NavDecision::Block
    );

    let p = release_policy().with_internal_scheme("Pulse-App").unwrap();
    assert_eq!(
        p.decide(&url("pulse-app://localhost/x")),
        NavDecision::Allow
    );
    // The built-ins and the other decisions are untouched.
    assert_eq!(
        p.decide(&url("tauri://localhost/index.html")),
        NavDecision::Allow
    );
    assert_eq!(p.decide(&url("ftp://example.com/")), NavDecision::Block);
    assert!(matches!(
        p.decide(&url("https://example.com/")),
        NavDecision::External { .. }
    ));
}

#[test]
fn schemes_that_would_open_the_webview_to_the_world_are_refused() {
    let refused = [
        "",
        "javascript",
        "file",
        "http",
        "https",
        "mailto",
        "vbscript",
        "9app",
        "a b",
        "a:b",
    ];
    for bad in refused {
        assert!(
            release_policy().with_internal_scheme(bad).is_err(),
            "{bad:?}"
        );
    }
    let p = release_policy().with_internal_scheme("my-app+x.y").unwrap();
    assert_eq!(p.internal_schemes, vec!["my-app+x.y".to_owned()]);
}

#[test]
fn non_web_schemes_are_denied_and_only_unserved_ones_ask_for_consent() {
    let p = NavPolicy::default();
    let app = url("tauri://localhost/");
    assert_eq!(
        p.decide_window_open(&url("zoom:meeting?id=1"), true, Some(&app)),
        WindowOpenDecision::ProtocolConsent {
            scheme: "zoom".into()
        }
    );
    assert_eq!(
        p.protocol_consent_scheme(&url("zoom:meeting?id=1"))
            .as_deref(),
        Some("zoom")
    );
    for denied in [
        "file:///etc/hosts",
        "javascript:alert(1)",
        "data:text/html,x",
        "blob:x",
    ] {
        assert_eq!(
            p.decide_window_open(&url(denied), true, Some(&app)),
            WindowOpenDecision::Deny,
            "{denied}"
        );
        assert_eq!(p.protocol_consent_scheme(&url(denied)), None, "{denied}");
    }
    assert_eq!(p.protocol_consent_scheme(&url("https://x.example/")), None);
}

#[test]
fn a_pinned_origin_admits_only_its_own_opener() {
    let github = url("https://github.com/login/oauth/authorize?client_id=x");
    let policy = NavPolicy::default();
    let pin = Some("https://app.example");
    assert_eq!(
        policy.decide_window_open_pinned(&github, true, Some(&url("https://app.example/")), pin),
        WindowOpenDecision::Popup
    );
    assert!(matches!(
        policy.decide_window_open_pinned(&github, true, Some(&url("tauri://localhost/")), pin),
        WindowOpenDecision::External { .. }
    ));
    assert!(matches!(
        policy.decide_window_open_pinned(&github, true, None, pin),
        WindowOpenDecision::External { .. }
    ));
}

#[test]
fn strip_coop_headers_removes_both_opener_policies_case_insensitively() {
    let mut headers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    headers.insert(
        "Cross-Origin-Opener-Policy".into(),
        vec!["same-origin".into()],
    );
    headers.insert(
        "cross-origin-opener-policy-report-only".into(),
        vec!["same-origin".into()],
    );
    headers.insert("content-type".into(), vec!["text/html".into()]);
    let kept = strip_coop_headers(Some(&headers)).expect("some in, some out");
    assert_eq!(kept.len(), 1);
    assert!(kept.contains_key("content-type"));
    assert_eq!(strip_coop_headers(None), None);
}

#[test]
fn popup_origins_from_json_ignores_invalid_entries() {
    let raw = r#"["https://idp.example.com", "http://plain.example", "https://idp.example.com",
        "https://x.example/path", "not a url", 7, "https://idp.example.com:8443"]"#;
    assert_eq!(
        popup_origins_from_json(raw),
        vec![
            "https://idp.example.com".to_string(),
            "https://idp.example.com:8443".to_string()
        ]
    );
    assert!(popup_origins_from_json("{\"a\":1}").is_empty());
    assert!(popup_origins_from_json("not json").is_empty());
}
