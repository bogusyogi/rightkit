//! The engine runtime's state machine and recent history, driven without a worker or a model.

use std::path::PathBuf;

use rightkit_dictation_runtime::runtime::{EngineRuntime, EngineState, FinalizeOutcome};
use rightkit_transcript_library::delivery::{
    CopyFallbackReason, DeliveryOutcome, DeliveryRecord, ForegroundTarget, TargetSnapshot,
};

fn new_runtime() -> EngineRuntime {
    // Nothing here may read or write the real per-user app data folder.
    let root = std::env::temp_dir().join(format!("rightkit-engine-state-{}", std::process::id()));
    rightkit_dictation_core::app_paths::set_app_data_root(root);
    EngineRuntime::new(PathBuf::from("."))
}

fn editable_target(label: &str) -> TargetSnapshot {
    TargetSnapshot {
        process_id: Some(1),
        process_name: Some("editor".into()),
        window_title: Some(label.into()),
        window_handle: Some(11),
        focused_control_handle: Some(22),
        foreground_target: Some(ForegroundTarget::WindowHandle { handle: 11 }),
        focused_text_input: Some(true),
        is_elevated: Some(false),
        stop_continuity: None,
        exe_path: None,
    }
}

#[test]
fn runtime_starts_idle() {
    let runtime = new_runtime();
    assert!(matches!(runtime.state(), EngineState::Idle));
}

#[test]
fn start_dictation_transitions_to_recording() {
    let mut runtime = new_runtime();
    runtime.start_dictation_warmed("session-1").unwrap();
    let state = runtime.state();
    assert!(
        matches!(state, EngineState::Recording { session_id } if session_id == "session-1"),
        "expected Recording, got {state:?}"
    );
}

#[test]
fn start_dictation_is_idempotent_for_same_session() {
    let mut runtime = new_runtime();
    runtime.start_dictation_warmed("session-1").unwrap();
    runtime.start_dictation_warmed("session-1").unwrap();
    let state = runtime.state();
    assert!(
        matches!(state, EngineState::Recording { session_id } if session_id == "session-1"),
        "expected Recording, got {state:?}"
    );
}

#[test]
fn begin_stop_transitions_to_transcribing() {
    let mut runtime = new_runtime();
    runtime.start_dictation_warmed("session-1").unwrap();
    runtime.begin_stop("session-1", false, false).unwrap();
    assert!(matches!(
        runtime.state(),
        EngineState::Transcribing { session_id } if session_id == "session-1"
    ));
}

#[test]
fn cancel_returns_to_idle() {
    let mut runtime = new_runtime();
    runtime.start_dictation_warmed("session-1").unwrap();
    runtime.cancel("session-1");
    assert!(matches!(runtime.state(), EngineState::Idle));
}

#[test]
fn cancel_on_unknown_session_is_noop() {
    let mut runtime = new_runtime();
    runtime.start_dictation_warmed("session-1").unwrap();
    runtime.cancel("session-other");
    assert!(matches!(runtime.state(), EngineState::Recording { .. }));
}

#[test]
fn stale_final_is_dropped() {
    let mut runtime = new_runtime();
    runtime.start_dictation_warmed("session-1").unwrap();
    runtime.cancel("session-1");
    // A late final after the cancel must be dropped, not delivered.
    let result = runtime.finalize_transcript("session-1", Ok("hi".into()));
    assert!(matches!(result, Ok(FinalizeOutcome::NoOp)));
}

#[test]
fn capture_failure_clears_only_matching_recording() {
    let mut runtime = new_runtime();
    runtime.begin_recording("capture-a", None, None).unwrap();
    assert!(!runtime.fail_recording_capture("stale"));
    assert_eq!(
        runtime.state(),
        &EngineState::Recording {
            session_id: "capture-a".into()
        }
    );
    assert!(runtime.fail_recording_capture("capture-a"));
    assert_eq!(runtime.state(), &EngineState::Idle);
    runtime.begin_recording("capture-b", None, None).unwrap();
    assert!(matches!(
        runtime.state(),
        EngineState::Recording { session_id } if session_id == "capture-b"
    ));
}

#[test]
fn tombstoned_final_cannot_clobber_a_new_recording() {
    let mut runtime = new_runtime();
    runtime.start_dictation_warmed("session-1").unwrap();
    runtime.begin_stop("session-1", false, false).unwrap();
    runtime.cancel("session-1");
    runtime.start_dictation_warmed("session-2").unwrap();

    let result = runtime.finalize_transcript("session-1", Ok("late text".into()));
    assert!(matches!(result, Ok(FinalizeOutcome::NoOp)));
    assert!(matches!(
        runtime.state(),
        EngineState::Recording { session_id } if session_id == "session-2"
    ));
}

#[test]
fn final_error_transitions_to_error_state() {
    let mut runtime = new_runtime();
    runtime.start_dictation_warmed("session-1").unwrap();
    runtime.begin_stop("session-1", false, false).unwrap();
    let result = runtime.finalize_transcript("session-1", Err("transcribe failed".into()));
    assert!(result.is_err());
    assert!(matches!(
        runtime.state(),
        EngineState::Error { message, .. } if message == "transcribe failed"
    ));

    // A final-decode/reload error must not strand the engine in Transcribing.
    runtime
        .start_dictation_warmed("after-final-error")
        .expect("next recording accepted");
    assert!(
        matches!(runtime.state(), EngineState::Recording { session_id } if session_id == "after-final-error")
    );
}

#[test]
fn recent_history_is_empty_on_fresh_runtime() {
    let runtime = new_runtime();
    assert!(runtime.recent_history(5).is_empty());
}

#[test]
fn replace_recent_history_seeds_last_delivery() {
    let mut runtime = new_runtime();
    let record = DeliveryRecord::new(
        "delivery-1",
        "Hello world",
        DeliveryOutcome::Pasted,
        editable_target("textbox-A"),
    );
    runtime.replace_recent_history(vec![record.clone()]);
    let recent = runtime.recent_history(5);
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].delivery_id, "delivery-1");
    assert_eq!(
        runtime
            .last_delivery()
            .expect("seeded last delivery")
            .delivery_id,
        "delivery-1"
    );
}

#[test]
fn replace_recent_history_overwrites_previous_ring_contents() {
    let mut runtime = new_runtime();
    let first = DeliveryRecord::new(
        "delivery-1",
        "First",
        DeliveryOutcome::Pasted,
        editable_target("textbox-A"),
    );
    let second = DeliveryRecord::new(
        "delivery-2",
        "Second",
        DeliveryOutcome::Pasted,
        editable_target("textbox-B"),
    );
    runtime.replace_recent_history(vec![first]);
    runtime.replace_recent_history(vec![second.clone()]);
    let recent = runtime.recent_history(5);
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].delivery_id, "delivery-2");
    assert_eq!(
        runtime
            .last_delivery()
            .expect("reseeded last delivery")
            .delivery_id,
        second.delivery_id
    );
}

#[test]
fn cancel_suffix_request_never_delivers_a_late_final() {
    let mut runtime = new_runtime();
    runtime.start_dictation_warmed("session-cancel-1").unwrap();
    runtime
        .begin_stop("session-cancel-1", false, false)
        .unwrap();
    // Request::CancelDictation handler: `runtime.lock().cancel(&session_id)`.
    runtime.cancel("session-cancel-1");
    assert!(matches!(runtime.state(), EngineState::Idle));

    // A final that arrives after the cancel is stale and must be dropped.
    let result = runtime
        .finalize_transcript("session-cancel-1", Ok("this must not deliver".into()))
        .unwrap();
    assert!(matches!(result, FinalizeOutcome::NoOp));
}

#[test]
fn empty_transcript_produces_copied_fallback_with_no_text_delivery() {
    let mut runtime = new_runtime();
    runtime.start_dictation_warmed("session-empty-1").unwrap();
    runtime.begin_stop("session-empty-1", false, false).unwrap();
    let result = runtime
        .finalize_transcript("session-empty-1", Ok("   ".into()))
        .unwrap();
    match result {
        FinalizeOutcome::Delivery { record, .. } => {
            assert_eq!(record.transcript, "");
            assert!(matches!(
                record.outcome,
                DeliveryOutcome::CopiedFallback {
                    reason: CopyFallbackReason::EmptyTranscript
                }
            ));
        }
        other => panic!("expected Delivery(CopiedFallback(EmptyTranscript)), got {other:?}"),
    }
    assert!(matches!(runtime.state(), EngineState::Idle));
}
