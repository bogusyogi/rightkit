#[test]
fn an_owner_session_keeps_the_main_webview_whole() {
    let build = |owner| {
        super::Shell::builder("app")
            .owner_session(owner)
            .webview_lifecycle(super::WebviewLifecycle::DestroyOnHide)
            .webview_idle(std::time::Duration::from_secs(60))
            .on_visibility(|_, _| {})
            .build()
            .cfg
    };
    let owner = build(true);
    assert!(owner.webview_lifecycle == super::WebviewLifecycle::KeepAlive);
    assert!(owner.idle_after.is_none() && owner.idle_options.is_none());
    assert!(owner.on_visibility.is_none());
    let person = build(false);
    assert!(person.webview_lifecycle == super::WebviewLifecycle::DestroyOnHide);
    assert!(person.idle_after.is_some() && person.on_visibility.is_some());
}

use super::*;
use tauri::plugin::Plugin;

#[test]
fn main_only_policy_guards_the_script_by_the_main_label() {
    let guard = "if (rkLabel ? rkLabel !== \"shell\" : !rkLocal) return;";
    let everywhere = Shell::builder("test-shell").main_label("shell").build();
    let script = everywhere.plugin().initialization_script_2().unwrap();
    assert!(!script.script.contains("rkLabel"));
    for scope in [HardeningScript::AllFrames, HardeningScript::TopFrameOnly] {
        let script = Shell::builder("test-shell")
            .main_label("shell")
            .hardening_script(scope)
            .webview_policy_main_only()
            .build()
            .plugin()
            .initialization_script_2()
            .unwrap()
            .script;
        // The guard returns from the hardening's own function, before the hardening.
        let (before, after) = script.split_once(guard).unwrap();
        assert!(before.contains("(function () {"));
        assert!(!before.contains("root.__rkShell"));
        assert!(after.contains("root.__rkShell"));
    }
}

#[test]
fn main_only_policy_covers_the_main_webview_alone() {
    assert!(policy_covers(None, "svc-video"));
    assert!(policy_covers(Some("main"), "main"));
    for other in ["svc-video", "popup-0", "main-2", ""] {
        assert!(!policy_covers(Some("main"), other));
    }
}

#[test]
fn full_plugin_preserves_all_frame_default_and_supports_top_frame_or_off() {
    let default = Shell::builder("test-shell").build().plugin();
    let script = default.initialization_script_2().unwrap();
    assert!(!script.for_main_frame_only);
    assert!(script.script.contains("root.__rkShell"));
    // The hardening is not behind a top-frame guard: it runs in child frames too.
    let (everywhere, _) = script
        .script
        .split_once("if (window.top === window.self) {")
        .unwrap();
    assert!(everywhere.contains("root.__rkShell"));
    assert!(!everywhere.contains("window.top !== window.self"));

    let top = Shell::builder("test-shell")
        .hardening_script(HardeningScript::TopFrameOnly)
        .build()
        .plugin();
    let script = top.initialization_script_2().unwrap();
    assert!(script.for_main_frame_only);
    // WebView2 injects into child frames too: return before any DOM hardening runs.
    assert!(script
        .script
        .starts_with("if (window.top !== window.self) { return; }"));
    assert!(script.script.contains("root.__rkShell"));

    let off = Shell::builder("test-shell")
        .hardening_script(HardeningScript::Off)
        .build()
        .plugin();
    // Other init scripts (titlebar, platform) may still be set; the DOM hardening must not be.
    assert!(off
        .initialization_script_2()
        .is_none_or(|s| !s.script.contains("root.__rkShell")));
}

#[test]
fn every_hardening_scope_carries_each_script_once_and_the_hardening_first() {
    for scope in [
        HardeningScript::AllFrames,
        HardeningScript::TopFrameOnly,
        HardeningScript::Off,
    ] {
        let plugin = Shell::builder("test-shell")
            .hardening_script(scope)
            .build()
            .plugin();
        let script = plugin
            .initialization_script_2()
            .map(|script| script.script)
            .unwrap_or_default();
        let mut expected = Vec::new();
        if scope != HardeningScript::Off {
            expected.push("root.__rkShell = {".to_owned());
        }
        expected.extend(platform_init_script());
        if cfg!(target_os = "macos") {
            expected.push(include_str!("titlebar_zoom.js").to_owned());
        }
        // A CI run on Windows is a hidden session.
        if cfg!(windows) && lifecycle::qa_hidden() {
            expected.push(include_str!("hidden_drag.js").to_owned());
        }
        let places: Vec<usize> = expected
            .iter()
            .map(|part| {
                assert_eq!(
                    script.matches(part.as_str()).count(),
                    1,
                    "{scope:?}: {part}"
                );
                script.find(part.as_str()).unwrap()
            })
            .collect();
        assert!(places.is_sorted(), "{scope:?}: {places:?}");
        // Each script has an error guard of its own.
        assert_eq!(
            script.matches("try { (function () {").count(),
            expected.len()
        );
    }
}
