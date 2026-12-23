//! Stop-target delivery routing.

use crate::delivery::{ForegroundTarget, TargetSnapshot};

fn test_target() -> TargetSnapshot {
    TargetSnapshot {
        process_id: Some(1),
        process_name: Some("test-target".to_string()),
        window_title: Some("Test Target".to_string()),
        window_handle: Some(1),
        focused_control_handle: Some(2),
        foreground_target: Some(ForegroundTarget::WindowHandle { handle: 1 }),
        focused_text_input: Some(true),
        is_elevated: Some(false),
        stop_continuity: None,
        exe_path: None,
    }
}

mod target_routing {
    use super::test_target;
    use crate::delivery::{
        execute_targeted_delivery, legacy_non_windows_target_is_pasteable, target_matches_expected,
        CopyFallbackReason, ForegroundTarget, PendingStopContext, PendingStopContextLatch,
        StopOrigin, TargetSnapshot,
    };

    fn target(
        pid: u32,
        window: isize,
        control: Option<isize>,
        editable: Option<bool>,
    ) -> TargetSnapshot {
        let mut target = test_target();
        target.process_id = Some(pid);
        target.window_handle = Some(window);
        target.foreground_target = Some(ForegroundTarget::WindowHandle { handle: window });
        target.focused_control_handle = control;
        target.focused_text_input = editable;
        target
    }

    #[test]
    fn destination_is_stop_field_not_recording_start_field() {
        let recording_start = target(7, 700, Some(701), Some(true));
        let stopped = target(8, 800, Some(801), Some(true));
        let result = execute_targeted_delivery(
            Some(&stopped),
            99,
            || stopped.clone(),
            |destination, send| {
                assert!(send);
                Ok(destination)
            },
            |reason, _| Err(reason),
            true,
        );
        assert_eq!(result, Ok(stopped));
        assert_ne!(result, Ok(recording_start));
    }

    #[test]
    fn focus_change_after_stop_never_redirects_or_submits() {
        let stopped = target(7, 700, Some(701), Some(true));
        for moved in [
            target(8, 800, Some(801), Some(true)),
            target(7, 710, Some(711), Some(true)),
            target(7, 710, Some(701), Some(true)),
            target(7, 700, Some(702), Some(true)),
            target(99, 900, None, Some(false)),
        ] {
            let result = execute_targeted_delivery(
                Some(&stopped),
                99,
                || moved.clone(),
                |_, _| panic!("must not paste after focus moved"),
                |reason, destination| {
                    assert_eq!(destination, stopped);
                    reason
                },
                true,
            );
            assert_eq!(result, CopyFallbackReason::FocusChanged);
        }
    }

    #[test]
    fn missing_stop_target_never_recaptures_at_delivery() {
        let result = execute_targeted_delivery(
            None,
            99,
            || panic!("must not replace missing stop target"),
            |_, _| panic!("must not paste"),
            |reason, _| reason,
            true,
        );
        assert_eq!(result, CopyFallbackReason::FocusChanged);
    }

    #[test]
    fn stop_on_own_app_or_noneditable_field_does_not_restore_another_target() {
        for stopped in [
            target(99, 900, None, Some(false)),
            target(7, 700, Some(701), Some(false)),
        ] {
            assert_eq!(
                execute_targeted_delivery(
                    Some(&stopped),
                    99,
                    || panic!("invalid stop target"),
                    |_, _| panic!("must not paste"),
                    |reason, _| reason,
                    false,
                ),
                CopyFallbackReason::NoTextField
            );
        }
    }

    #[test]
    fn pending_stop_context_is_first_write_wins_and_reusable_after_clear() {
        let first = PendingStopContext::new("session-1", StopOrigin::Pill, vec![900]);
        let duplicate = PendingStopContext::new("session-1", StopOrigin::Generic, vec![]);
        let next = PendingStopContext::new("session-2", StopOrigin::Generic, vec![]);
        let mut latch = PendingStopContextLatch::default();

        assert!(latch.latch_first(first.clone()));
        assert!(!latch.latch_first(duplicate));
        assert_eq!(latch.as_ref(), Some(&first));

        latch.clear();
        assert!(latch.as_ref().is_none());
        assert!(latch.latch_first(next.clone()));
        assert_eq!(latch.as_ref(), Some(&next));
    }

    #[test]
    fn strict_expected_target_rejects_unknown_or_false_editability() {
        let expected = target(7, 700, Some(701), Some(true));
        let unknown = target(7, 700, Some(701), None);
        let not_editable = target(7, 700, Some(701), Some(false));

        assert!(!target_matches_expected(&unknown, &expected, true));
        assert!(!target_matches_expected(&not_editable, &expected, true));
        assert!(target_matches_expected(&unknown, &expected, false));
    }

    #[test]
    fn mac_legacy_target_without_ax_identity_remains_pasteable() {
        let mut mac_target = target(7, 700, None, None);
        mac_target.foreground_target = None;

        assert!(legacy_non_windows_target_is_pasteable(&mac_target, 99));
    }
}
