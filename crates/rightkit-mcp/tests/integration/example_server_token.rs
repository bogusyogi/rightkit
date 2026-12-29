//! The token rule of the example server (`examples/support/token.rs`).

#[path = "../../examples/support/token.rs"]
mod token;

use token::*;

#[test]
fn managed_host_refuses_env_value_and_names_variable_only() {
    let err = http_token(true, Some("fixture-not-real".into())).unwrap_err();
    assert!(err.contains("MANAGED_HOST_ENV_SECRET_REFUSED"));
    assert!(err.contains(TOKEN_ENV));
    assert!(err.contains("OS credential store"));
    assert!(!err.contains("fixture-not-real"));
}

#[test]
fn managed_host_refuses_http_without_env_value() {
    let err = http_token(true, None).unwrap_err();
    assert!(err.contains("MANAGED_HOST_ENV_SECRET_REFUSED"));
}

#[test]
fn unmanaged_host_keeps_env_fallback() {
    assert_eq!(
        http_token(false, Some("fixture-dev".into())).unwrap(),
        Some("fixture-dev".into())
    );
    assert_eq!(http_token(false, None).unwrap(), None);
}

#[test]
fn managed_marker_detection() {
    let marked = |k: &str| (k == MANAGED_HOST_MARKER).then(|| "/tmp/broker.sock".to_string());
    assert!(is_managed_host(marked));
    assert!(!is_managed_host(|_| None));
    assert!(!is_managed_host(
        |k| (k == MANAGED_HOST_MARKER).then(String::new)
    ));
}
