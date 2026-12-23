#![cfg(any(target_os = "windows", target_os = "macos"))]

use super::*;
use rightkit_transcript_library::delivery::{DeliveryOutcome, TargetSnapshot};

fn blank_target() -> TargetSnapshot {
    TargetSnapshot {
        process_id: None,
        process_name: None,
        window_title: None,
        window_handle: None,
        focused_control_handle: None,
        foreground_target: None,
        focused_text_input: None,
        is_elevated: None,
        stop_continuity: None,
        exe_path: None,
    }
}

/// Goal 3 (2026-09-14 mac/windows divergence fix): a selection that
/// changed underneath a captured AI-transform must fall back to the
/// clipboard on BOTH platforms, never lose the dictated text. This
/// exercises the shared commit builder used by both platforms'
/// stale-selection checks in `finalize_phase2_process` (a live AX/UIA
/// probe cannot be driven deterministically in a unit test, so the
/// probe outcome — "not live" — is asserted directly here rather than
/// through a real focus tracker).
#[test]
fn stale_selection_falls_back_to_copy_instead_of_dropping_text() {
    let commit = stale_selection_fallback_commit(
        "the transformed text",
        None,
        Some(1200),
        blank_target(),
        false,
    );
    match commit.outcome {
        FinalizeOutcome::Delivery { record, send_enter } => {
            assert!(!send_enter);
            assert!(matches!(
                record.outcome,
                DeliveryOutcome::CopiedFallback {
                    reason: CopyFallbackReason::FocusChanged
                }
            ));
        }
        other => panic!("expected Delivery/CopiedFallback, got {other:?}"),
    }
    assert!(commit.delivery_record.is_some());
    assert!(!commit.push_recent);
}
