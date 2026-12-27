#![cfg(any(target_os = "windows", target_os = "macos"))]

use super::*;

#[cfg(target_os = "macos")]
#[test]
fn macos_target_snapshot_is_identity_only() {
    let target = macos_target_snapshot(
        rightkit_automation::desktop::macos::FrontApp {
            pid: 42,
            name: Some("Target".to_string()),
            bundle: Some("app.target".to_string()),
            bundle_path: None,
        },
        false,
    );
    assert_eq!(target.process_id, Some(42));
    assert_eq!(target.process_name.as_deref(), Some("Target"));
    assert_eq!(target.focused_text_input, None);
    assert!(matches!(
        target.foreground_target,
        Some(rightkit_transcript_library::delivery::ForegroundTarget::WindowHandle { .. }) | None
    ));
}

#[test]
fn focused_field_context_is_available_for_an_empty_editable_field() {
    let context = focused_field_context_from_values(false, None, Some("  "), None, 8)
        .expect("an accessible non-password field is still a valid capture");
    assert_eq!(context.window_title, None);
    assert_eq!(context.field_text, None);
    assert_eq!(context.selected_text, None);
}

#[test]
fn focused_field_context_rejects_passwords_and_caps_unicode_safely() {
    assert!(focused_field_context_from_values(
        true,
        Some("Login"),
        Some("secret"),
        Some("secret"),
        8,
    )
    .is_none());

    let context = focused_field_context_from_values(
        false,
        Some("  Compose  "),
        Some("abc😀defghij"),
        Some("  Priya  "),
        8,
    )
    .expect("normal field context");
    assert_eq!(context.window_title.as_deref(), Some("Compose"));
    assert_eq!(context.field_text.as_deref(), Some("abc😀d […] hij"));
    assert_eq!(context.selected_text.as_deref(), Some("Priya"));
}

#[cfg(target_os = "macos")]
#[test]
fn selection_fingerprint_requires_nonempty_selection_and_tracks_field_changes() {
    let selected = FocusedFieldContext {
        field_text: Some("before selected after".to_string()),
        selected_text: Some("selected".to_string()),
        ..Default::default()
    };
    assert!(selection_fingerprint(&selected).is_some());
    assert_ne!(
        selection_fingerprint(&selected),
        selection_fingerprint(&FocusedFieldContext {
            field_text: Some("different selected after".to_string()),
            ..selected.clone()
        })
    );
    assert_eq!(
        selection_fingerprint(&FocusedFieldContext {
            selected_text: Some("  \n\t".to_string()),
            ..Default::default()
        }),
        None
    );
}

#[test]
fn selected_transform_context_excludes_the_source_selection() {
    assert_eq!(
        field_text_without_selection(
            Some("Before. Selected source. After."),
            Some("Selected source."),
        )
        .as_deref(),
        Some("Before. After.")
    );
    assert_eq!(
        field_text_without_selection(Some("Selected source."), Some("Selected source.")),
        None
    );
    assert_eq!(
        field_text_without_selection(Some("Surrounding reference"), Some("Other")).as_deref(),
        Some("Surrounding reference")
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_terminal_targets_are_editable_paste_targets() {
    assert!(windows_terminal_target(
        Some("WindowsTerminal.exe"),
        Some("Administrator: PowerShell"),
        Some("CASCADIA_HOSTING_WINDOW_CLASS"),
    ));
    assert!(windows_terminal_target(
        Some("pwsh.exe"),
        None,
        Some("ConsoleWindowClass"),
    ));
    assert!(!windows_terminal_target(
        Some("explorer.exe"),
        Some("Downloads"),
        Some("CabinetWClass"),
    ));
}

#[test]
fn the_destination_is_the_app_at_recording_start_then_the_one_at_stop() {
    let app = |process_id| TargetSnapshot {
        process_id,
        ..empty_target()
    };
    let mut focus = FocusTracker::new();
    assert_eq!(focus.destination_pid(), None);
    focus.captured = Some(app(Some(7)));
    assert_eq!(focus.destination_pid(), Some(7));
    focus.set_recording_start_target(Some(app(None)));
    assert_eq!(focus.destination_pid(), Some(7));
    focus.set_recording_start_target(Some(app(Some(9))));
    assert_eq!(focus.destination_pid(), Some(9));
}
