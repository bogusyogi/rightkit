//! Model profiles: sourced values, safe defaults, layer precedence and hard limits (#2309).

use rightkit_llm::model_profile::{
    bundled, resolve, Basis, ProfileLimits, ProfileRequest, ProfileSettings, Route,
    DEFAULT_CONTEXT_WINDOW,
};

#[test]
fn every_bundled_profile_cites_a_source() {
    assert!(!bundled().is_empty());
    for profile in bundled() {
        assert!(!profile.source.is_empty(), "{}", profile.id);
        assert_eq!(profile.checked_on.len(), 10, "{}", profile.id);
    }
}

#[test]
fn a_documented_model_reports_its_values_and_derives_compaction() {
    let p = resolve(&ProfileRequest::new(
        "anthropic/claude-sonnet-5-5",
        Route::DirectApi,
    ));
    assert!(p.has_model_profile);
    assert_eq!(p.notice(), None);
    assert_eq!(p.context_window.value, 1_000_000);
    assert_eq!(p.context_window.basis, Basis::Documented);
    assert_eq!(p.max_output_tokens.unwrap().value, 128_000);
    assert_eq!(p.compaction_threshold_tokens, 700_000);
    assert_eq!(p.tool_calling, None);
}

#[test]
fn an_unknown_model_or_route_runs_on_safe_defaults_and_says_so() {
    for (id, route) in [
        ("acme/unknown", Route::DirectApi),
        ("anthropic/claude-sonnet-5-5", Route::CliDelegation),
    ] {
        let p = resolve(&ProfileRequest::new(id, route));
        assert!(!p.has_model_profile);
        assert!(p.notice().unwrap().contains(id));
        assert_eq!(p.context_window.value, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(p.context_window.basis, Basis::Defaulted);
        assert_eq!(p.max_output_tokens, None);
        assert_eq!(p.effort, None);
        assert_eq!(p.concurrency.value, 1);
    }
}

#[test]
fn later_layers_win_but_never_past_a_hard_limit() {
    let family = ProfileSettings {
        effort: Some("medium".into()),
        compaction_percent: Some(50),
        ..Default::default()
    };
    let measured = ProfileSettings {
        context_window: Some(200_000),
        ..Default::default()
    };
    let choice = ProfileSettings {
        context_window: Some(9_000_000),
        effort: Some("turbo".into()),
        ..Default::default()
    };
    let mut request = ProfileRequest::new("openai/gpt-6.1-sol", Route::DirectApi);
    request.family = Some(&family);
    request.measured = Some(&measured);
    let p = resolve(&request);
    assert_eq!(p.context_window.value, 200_000);
    assert_eq!(p.context_window.basis, Basis::Measured);
    assert_eq!(p.compaction_threshold_tokens, 100_000);

    request.choice = Some(&choice);
    let p = resolve(&request);
    assert_eq!(p.context_window.value, 1_050_000);
    assert_eq!(p.context_window.basis, Basis::Documented);
    assert_eq!(p.effort.unwrap().value, "medium");

    request.limits = ProfileLimits {
        max_context_window: Some(100_000),
        max_output_tokens: Some(4_000),
        max_concurrency: None,
    };
    let p = resolve(&request);
    assert_eq!(p.context_window.value, 100_000);
    assert_eq!(p.context_window.source, "app limit");
    assert_eq!(p.max_output_tokens.unwrap().value, 4_000);
}
