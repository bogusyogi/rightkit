//! Cancel and single-delivery rules of a dictation session, over an in-memory history store and a
//! host that records what it is asked to insert. No engine process is started.
use super::*;
use crate::delivery::{DeliveryOutcome, TargetSnapshot};
use crate::history::MemoryHistoryStore;
use crate::host::{
    install_host, DictationHost, FinalDelivery, FinalOutcome, SidecarRestartTiming, WakeLabProfile,
};

/// Every transcript the runtime asked the host to insert. Tests share the process-wide host, so
/// each uses its own text.
static INSERTED: StdMutex<Vec<String>> = StdMutex::new(Vec::new());

struct RecordingHost;

impl DictationHost for RecordingHost {
    fn settings_snapshot(&self) -> rightkit_dictation_core::settings::SettingsBlob {
        Default::default()
    }
    fn onboarding_complete(&self) -> bool {
        true
    }
    fn open_json_history(&self) -> Result<Box<dyn HistoryStore>, String> {
        Err("the JSON store is not used here".to_string())
    }
    fn open_encrypted_history(&self) -> Result<Box<dyn HistoryStore>, String> {
        Ok(Box::new(MemoryHistoryStore::default()))
    }
    fn deliver_final(&self, request: FinalDelivery<'_>) -> Result<FinalOutcome, String> {
        INSERTED
            .lock()
            .expect("inserted")
            .push(request.transcript.to_string());
        Ok(FinalOutcome::Delivered(DeliveryRecord::new(
            rightkit_transcript_library::delivery::next_delivery_id(0),
            request.transcript,
            DeliveryOutcome::Pasted,
            TargetSnapshot::empty(),
        )))
    }
    fn sidecar_restart_timing(&self) -> SidecarRestartTiming {
        unreachable!("no engine restart in these tests")
    }
    fn wake_lab_profile(&self) -> WakeLabProfile {
        unreachable!("no wake lab in these tests")
    }
    fn wake_lab_marker_path(&self) -> std::path::PathBuf {
        unreachable!("no wake lab in these tests")
    }
    fn wake_lab_config_path(&self) -> std::path::PathBuf {
        unreachable!("no wake lab in these tests")
    }
    fn replace_file_atomically(&self, _: &std::path::Path, _: &[u8]) -> std::io::Result<()> {
        unreachable!("no file is written in these tests")
    }
    fn history_export_labels(&self) -> rightkit_transcript_library::export::ExportLabels {
        Default::default()
    }
}

fn recording(session: &str) -> RuntimeApp {
    install_host(Arc::new(RecordingHost));
    let mut app = RuntimeApp::open_default().expect("runtime");
    let RuntimeApp::Engine(runtime) = &mut app;
    runtime.active_session = Some(session.to_string());
    runtime.state.set(AppState::Recording {
        session_id: session.to_string(),
    });
    app
}

fn transcribing(session: &str) -> RuntimeApp {
    let mut app = recording(session);
    app.prepare_stop_dictation(|_| {}).expect("stop");
    assert!(matches!(app.app_state(), AppState::Transcribing { .. }));
    app
}

fn accept(app: &mut RuntimeApp, session: &str, text: &str, cancelled: bool) -> AppState {
    app.accept_sidecar_transcript(
        session.to_string(),
        text.to_string(),
        false,
        Some(text.to_string()),
        Some(1_000),
        cancelled,
        None,
        None,
        None,
        || {},
        |_| {},
    )
    .expect("accept")
}

fn insertions_of(text: &str) -> usize {
    INSERTED
        .lock()
        .expect("inserted")
        .iter()
        .filter(|inserted| *inserted == text)
        .count()
}

fn saved(app: &mut RuntimeApp) -> Vec<(String, DeliveryOutcome)> {
    app.recent_history()
        .expect("history")
        .iter()
        .map(|record| (record.transcript.clone(), record.outcome.clone()))
        .collect()
}

#[test]
fn a_result_that_arrives_after_a_cancel_is_dropped() {
    let mut app = transcribing("late");
    app.prepare_cancel(CancelSource::ShortcutIntent);
    assert_eq!(app.app_state(), AppState::Armed);

    let state = accept(&mut app, "late", "late result", false);

    assert_eq!(state, AppState::Armed);
    assert_eq!(insertions_of("late result"), 0);
    assert!(saved(&mut app).is_empty());
}

#[test]
fn a_late_result_does_not_end_the_next_dictation() {
    let mut app = transcribing("first");
    app.prepare_cancel(CancelSource::ShortcutIntent);
    let RuntimeApp::Engine(runtime) = &mut app;
    runtime.active_session = Some("second".to_string());
    runtime.state.set(AppState::Recording {
        session_id: "second".to_string(),
    });

    let state = accept(&mut app, "first", "stale words", false);

    assert_eq!(
        state,
        AppState::Recording {
            session_id: "second".to_string()
        }
    );
    assert!(app.is_active_session("second"));
    assert_eq!(insertions_of("stale words"), 0);
}

#[test]
fn a_cancelled_recording_is_saved_and_never_inserted() {
    let mut app = recording("cancelled");
    app.prepare_cancel_to_history(|_| {}).expect("cancel");

    let state = accept(&mut app, "cancelled", "cancelled words", false);

    assert_eq!(
        state,
        AppState::Cancelled {
            transcript: "cancelled words".to_string()
        }
    );
    assert_eq!(insertions_of("cancelled words"), 0);
    assert_eq!(
        saved(&mut app),
        [("cancelled words".to_string(), DeliveryOutcome::Cancelled)]
    );
}

#[test]
fn a_result_the_engine_marks_cancelled_is_never_inserted() {
    let mut app = transcribing("spoken");

    accept(&mut app, "spoken", "spoken cancel", true);

    assert_eq!(insertions_of("spoken cancel"), 0);
    assert_eq!(
        saved(&mut app),
        [("spoken cancel".to_string(), DeliveryOutcome::Cancelled)]
    );
}

#[test]
fn a_repeated_final_result_is_inserted_once() {
    let mut app = transcribing("twice");

    accept(&mut app, "twice", "said once", false);
    let state = accept(&mut app, "twice", "said once", false);

    assert!(matches!(state, AppState::Pasted { .. }));
    assert_eq!(insertions_of("said once"), 1);
    assert_eq!(
        saved(&mut app),
        [("said once".to_string(), DeliveryOutcome::Pasted)]
    );
}

#[test]
fn a_late_start_sample_never_replaces_the_frozen_start_target() {
    let mut app = recording("late-start");
    let RuntimeApp::Engine(runtime) = &mut app;
    let frozen = TargetSnapshot {
        process_id: Some(10),
        window_handle: Some(100),
        process_name: Some("Frozen".into()),
        ..TargetSnapshot::empty()
    };
    let late = TargetSnapshot {
        process_id: Some(20),
        window_handle: Some(200),
        process_name: Some("Late".into()),
        ..TargetSnapshot::empty()
    };
    let context = rightkit_dictation_core::engine::RecordingContext {
        app_name: None,
        window_title: None,
        field_text: None,
        selected_text: None,
        state: rightkit_dictation_core::engine::RecordingContextState::NonEmpty,
        request_attempted: false,
    };
    let (tx, rx) = std::sync::mpsc::channel();
    runtime.start_target = Some(frozen.clone());
    runtime.start_capture_rx = Some(rx);
    tx.send((late, None, context, None)).expect("late sample");

    runtime.drain_start_capture();

    assert_eq!(runtime.start_target, Some(frozen));
}

#[test]
fn toggle_waits_once_for_the_aborting_ptt_session_only() {
    let mut app = recording("held-ctrl");
    app.prepare_cancel_from(CancelSource::PttChordAbort, |_| {})
        .expect("chord abort");
    assert!(matches!(
        app.prepare_start_dictation(TargetSnapshot::empty(), |_| {}),
        Err(error) if error == "still finishing the previous dictation"
    ));
    assert_eq!(app.take_toggle_handoff().as_deref(), Some("held-ctrl"));
    assert_eq!(app.take_toggle_handoff(), None);
    accept(&mut app, "held-ctrl", "aborted chord", true);
    assert!(!app.is_active_session("held-ctrl"));
    assert_eq!(insertions_of("aborted chord"), 0);

    let mut manual = recording("escape");
    manual
        .prepare_cancel_from(CancelSource::FnEscape, |_| {})
        .expect("cancel");
    assert_eq!(manual.take_toggle_handoff(), None);
    let mut busy = transcribing("busy");
    busy.prepare_cancel_from(CancelSource::PttChordAbort, |_| {})
        .expect("noop");
    assert_eq!(busy.take_toggle_handoff(), None);
}
