#![cfg(any(target_os = "windows", target_os = "macos"))]

use super::*;
use rightkit_transcript_library::delivery::DeliveryOutcome;

#[test]
fn stale_selection_falls_back_to_copy_instead_of_dropping_text() {
    let focus = Mutex::new(FocusTracker::new());
    let field = crate::focus::FocusedFieldContext {
        window_title: None,
        field_text: None,
        selected_text: Some("original selection 46e54d".into()),
    };
    let commit = finalize_selected_transform(
        &focus,
        Some(&field),
        FinalizeOutcome::Transcript {
            text: "the transformed text".into(),
            send_enter: true,
            raw_text: None,
            recording_ms: Some(1200),
            cancelled: false,
            context_request_attempted: Some(true),
            context_original_binding: Some(true),
        },
        None,
    );
    match commit.outcome {
        FinalizeOutcome::Delivery { record, send_enter } => {
            assert!(!send_enter);
            assert_eq!(record.transcript, "the transformed text");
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
