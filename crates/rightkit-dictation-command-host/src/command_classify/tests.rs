#![cfg(any(target_os = "windows", target_os = "macos"))]

use super::*;

/// The streaming path without the owner's real Shortcuts list.
fn classify_streaming(transcript: &str, is_pro: bool) -> CommandClassification {
    classify_with_shortcut_resolvers_on_platform(
        transcript,
        is_pro,
        true,
        |_| None,
        |_| None,
        |_| false,
        cfg!(target_os = "macos"),
    )
}

fn classify_with_shortcut_resolver(
    transcript: &str,
    is_pro: bool,
    streaming: bool,
    resolve_shortcut: impl Fn(&str) -> Option<String>,
) -> CommandClassification {
    classify_with_shortcut_resolvers_on_platform(
        transcript,
        is_pro,
        streaming,
        resolve_shortcut,
        |_| None,
        |_| false,
        true,
    )
}

fn classify_with_shortcut_resolvers(
    transcript: &str,
    is_pro: bool,
    streaming: bool,
    resolve_shortcut: impl Fn(&str) -> Option<String>,
    resolve_shortcut_streaming: impl Fn(&str) -> Option<String>,
) -> CommandClassification {
    classify_with_shortcut_resolvers_on_platform(
        transcript,
        is_pro,
        streaming,
        resolve_shortcut,
        resolve_shortcut_streaming,
        |_| false,
        true,
    )
}

// All standalone commands are Pro (locked 2026-06-30): on a free license every
// catalog command stays plain dictation; with Pro it dispatches. Free users keep
// inline formatting + zephyr stop/send/cancel, which are handled in text_pipeline.
// All standalone commands are Pro (locked 2026-06-30): on a free license every
// catalog command stays plain dictation; with Pro it dispatches. Free users keep
// inline formatting + zephyr stop/send/cancel, which are handled in text_pipeline.
#[test]
fn catalog_commands_require_pro() {
    assert!(classify_action("switch window", false).is_none());
    assert!(classify_action("Screenshot.", false).is_none());
    assert!(classify_action("undo", false).is_none());
    assert!(classify_action("switch window", true).is_some());
    assert!(classify_action("undo", true).is_some());
}

#[test]
fn plain_dictation_is_not_a_command() {
    assert!(classify_action("checking to see if this works", false).is_none());
}

#[test]
fn incomplete_launch_waits_for_next_word() {
    assert!(matches!(
        classify_streaming("open", true),
        CommandClassification::Prefix
    ));
    assert!(matches!(
        classify_streaming("launch", true),
        CommandClassification::Prefix
    ));
}

#[test]
fn shortcut_lookup_is_deferred_until_final_classification() {
    for transcript in ["shortcut good night", "run shortcut good night"] {
        let streaming = classify_with_shortcut_resolvers(
            transcript,
            true,
            true,
            |_| panic!("streaming classification must not use final resolver"),
            |_| None,
        );
        assert!(matches!(streaming, CommandClassification::Prefix));

        let calls = std::cell::Cell::new(0);
        let final_classification =
            classify_with_shortcut_resolver(transcript, true, false, |query| {
                calls.set(calls.get() + 1);
                assert_eq!(query, "good night");
                Some("Good Night".to_string())
            });
        assert!(matches!(
            final_classification,
            CommandClassification::Complete(CommandAction::RunShortcut { name })
                if name == "Good Night"
        ));
        assert_eq!(calls.get(), 1);
    }
}

#[test]
fn streaming_shortcut_candidate_requires_catalog_match() {
    let complete = classify_with_shortcut_resolvers(
        "shortcut good night",
        true,
        true,
        |_| panic!("streaming classification must not use final resolver"),
        |query| {
            assert_eq!(query, "good night");
            Some("Good Night".to_string())
        },
    );
    assert!(matches!(
        complete,
        CommandClassification::Complete(CommandAction::RunShortcut { name })
            if name == "Good Night"
    ));

    let incomplete =
        classify_with_shortcut_resolvers("shortcut good", true, true, |_| None, |_| None);
    assert!(matches!(incomplete, CommandClassification::Prefix));

    let unknown =
        classify_with_shortcut_resolvers("shortcut unknown", true, true, |_| None, |_| None);
    assert!(matches!(unknown, CommandClassification::Prefix));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn shortcut_grammar_is_not_a_command_on_unknown_platform() {
    assert!(matches!(
        classify_streaming("shortcut good night", true),
        CommandClassification::None
    ));
}

#[cfg(target_os = "windows")]
#[test]
fn common_windows_apps_complete_from_aliases_without_live_scan() {
    for transcript in [
        "open chrome",
        "open edge",
        "open calculator",
        "open command prompt",
    ] {
        assert!(matches!(
            classify_streaming(transcript, true),
            CommandClassification::Complete(CommandAction::LaunchApp { .. })
        ));
    }
}

#[test]
fn modifier_prefix_waits_for_key() {
    assert!(matches!(
        classify_streaming("control", true),
        CommandClassification::Prefix
    ));
}

#[test]
fn direct_catalog_prefix_waits_but_bare_shortcut_does_not() {
    assert!(matches!(
        classify_streaming("right", true),
        CommandClassification::Prefix
    ));
    assert!(matches!(
        classify_streaming("delete", true),
        CommandClassification::Prefix | CommandClassification::AmbiguousComplete(_)
    ));
    assert!(matches!(
        classify_streaming("shortcut", true),
        CommandClassification::None
    ));
}

#[test]
fn exact_prefix_command_waits_in_streaming_but_dispatches_final() {
    assert!(matches!(
        classify_streaming("copy", true),
        CommandClassification::AmbiguousComplete(_)
    ));
    assert!(matches!(
        classify_action("copy", true),
        Some(CommandAction::KeySequence { .. })
    ));
    assert!(matches!(
        classify_streaming("right click", true),
        CommandClassification::Complete(CommandAction::Mouse { .. })
    ));
    assert!(matches!(
        classify_streaming("right", true),
        CommandClassification::Prefix
    ));
    assert!(matches!(
        classify_streaming("eight", true),
        CommandClassification::None
    ));
}

#[test]
fn platform_specific_commands_do_not_cross_os_lines() {
    #[cfg(target_os = "windows")]
    {
        assert!(matches!(
            classify_streaming("task manager", true),
            CommandClassification::Complete(CommandAction::KeySequence { .. })
        ));
        assert!(matches!(
            classify_streaming("force quit", true),
            CommandClassification::None
        ));
    }
    #[cfg(target_os = "macos")]
    {
        assert!(matches!(
            classify_streaming("task manager", true),
            CommandClassification::None
        ));
        assert!(matches!(
            classify_streaming("force quit", true),
            CommandClassification::Complete(CommandAction::Special { .. })
        ));
    }
}

#[test]
fn unresolved_launch_phrase_stays_prefix_until_worker_timeout() {
    assert!(matches!(
        classify_streaming("open the document after lunch", true),
        CommandClassification::Prefix
    ));
}

#[test]
fn incomplete_app_decodes_do_not_launch_a_fuzzy_app() {
    for transcript in [
        "open ed",
        "open cat",
        "open cal",
        "open calculation",
        "open calculate",
        "open cross",
    ] {
        assert!(matches!(
            classify_streaming(transcript, true),
            CommandClassification::Prefix
        ));
    }
}

#[test]
fn unrelated_dictation_is_none() {
    assert!(matches!(
        classify_streaming("checking to see if this works", true),
        CommandClassification::None
    ));
}

#[test]
fn standalone_commands_require_pro() {
    // All standalone commands are Pro: a free user's transcript never classifies,
    // even when it matches a catalog command or a launch prefix.
    assert!(classify_action("copy", false).is_none());
    assert!(matches!(
        classify_streaming("open", false),
        CommandClassification::None
    ));
    assert!(matches!(
        classify_streaming("open figma", false),
        CommandClassification::None
    ));
}
