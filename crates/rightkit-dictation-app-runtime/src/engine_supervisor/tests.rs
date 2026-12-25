use super::protocol::frame_to_engine_event;
use crate::delivery::{DeliveryOutcome, DeliveryRecord, TargetSnapshot};
use crate::engine_process::EngineEvent;
use rightkit_dictation_core::engine::SecretString;
use rightkit_dictation_core::engine::{
    DiagnosticsPayload, EngineFrame, EnginePayload, EngineSchemaName,
};

#[test]
fn hands_free_stop_destination_survives_wire_and_shell_event_conversion() {
    let mut target = test_target();
    target.stop_continuity = Some(rightkit_transcript_library::delivery::StopContinuity {
        captured_at: 9_007_199_254_740_993,
        process_instance: 1_789_342_496_123_456_789,
        native_control: Some(321),
    });
    let frame = sidecar_frame(
        EngineSchemaName::TranscribingStarted,
        "auto-stop-1",
        Some("session-1".into()),
        Some(EnginePayload::TranscribingStarted {
            stop_kind: None,
            stop_target: Some(target.clone()),
        }),
    );
    let wire = serde_json::to_vec(&frame).unwrap();
    let received: EngineFrame = serde_json::from_slice(&wire).unwrap();
    match frame_to_engine_event(&received) {
        Some(EngineEvent::TranscribingStarted {
            session_id,
            stop_target,
        }) => {
            assert_eq!(session_id, "session-1");
            assert_eq!(stop_target, Some(target));
        }
        other => panic!("expected stop destination in shell event, got {other:?}"),
    }
}

#[test]
fn capture_warning_travels_with_history_transcript() {
    let frame = sidecar_frame(
        EngineSchemaName::TranscriptFinal,
        "capture-recovery",
        Some("session-1".into()),
        Some(EnginePayload::TranscriptFinal {
            text: "Keep captured speech".into(),
            confidence: None,
            diagnostics: Some(
                serde_json::to_value(DiagnosticsPayload {
                    cancelled: Some(true),
                    capture_warning: Some("No microphone audio detected".into()),
                    ..Default::default()
                })
                .unwrap(),
            ),
        }),
    );
    assert!(matches!(frame_to_engine_event(&frame),
        Some(EngineEvent::TranscriptFinal { cancelled: true, capture_warning: Some(warning), text, .. })
        if warning == "No microphone audio detected" && text == "Keep captured speech"));
}

/// A destination with every identity field set.
fn test_target() -> TargetSnapshot {
    TargetSnapshot {
        process_id: Some(1),
        process_name: Some("test-target".to_string()),
        window_title: Some("Test Target".to_string()),
        window_handle: Some(1),
        focused_control_handle: Some(2),
        foreground_target: Some(crate::delivery::ForegroundTarget::WindowHandle { handle: 1 }),
        focused_text_input: Some(true),
        is_elevated: Some(false),
        stop_continuity: None,
        exe_path: None,
    }
}

fn sidecar_frame(
    schema_name: EngineSchemaName,
    request_id: &str,
    session_id: Option<String>,
    payload: Option<EnginePayload>,
) -> EngineFrame {
    EngineFrame::base(
        schema_name,
        request_id,
        session_id,
        "sidecar-1",
        payload,
        None,
    )
}

// Model-subdir routing now lives in `crate::model_paths::subdir_for_backend`
// (dispatch #17 dedup). Assert the Windows layout through that source of truth.
// The TDT answer depends on what is on disk, so it is asserted below against isolated state.
#[cfg(not(target_os = "macos"))]
#[test]
fn windows_model_subdir_routes_unified_default() {
    use crate::model_paths::subdir_for_backend;
    const UNIFIED: &str = "unified_static15_b128_sym_bits4_timestamp_hybrid";
    assert_eq!(subdir_for_backend("parakeet-unified"), UNIFIED);
    assert_eq!(subdir_for_backend("parakeet"), UNIFIED);
    assert_eq!(subdir_for_backend("rnnt"), UNIFIED);
    assert_eq!(subdir_for_backend("bogus"), UNIFIED);
}

#[test]
fn delivery_completed_preserves_send_enter_from_diagnostics() {
    let record = DeliveryRecord::new(
        "delivery-1",
        "Ship it.",
        DeliveryOutcome::Pasted,
        test_target(),
    );
    let diagnostics = serde_json::to_value(DiagnosticsPayload {
        delivery_record: Some(serde_json::to_value(&record).unwrap()),
        send_enter: Some(true),
        ..Default::default()
    })
    .unwrap();
    let frame = sidecar_frame(
        EngineSchemaName::TranscriptFinal,
        "request-1",
        Some("session-1".to_string()),
        Some(EnginePayload::TranscriptFinal {
            text: record.transcript.clone(),
            confidence: Some(1.0),
            diagnostics: Some(diagnostics),
        }),
    );

    let event = frame_to_engine_event(&frame).unwrap();

    assert!(matches!(
        event,
        EngineEvent::DeliveryCompleted {
            session_id,
            send_enter: true,
            ..
        } if session_id == "session-1"
    ));
}

#[test]
fn delivery_completed_legacy_diagnostics_default_send_enter_false() {
    let record = DeliveryRecord::new(
        "delivery-1",
        "Ship it.",
        DeliveryOutcome::Pasted,
        test_target(),
    );
    let diagnostics = serde_json::json!({
        "delivery_record": record,
    });
    let frame = sidecar_frame(
        EngineSchemaName::TranscriptFinal,
        "request-1",
        Some("session-1".to_string()),
        Some(EnginePayload::TranscriptFinal {
            text: "Ship it.".to_string(),
            confidence: Some(1.0),
            diagnostics: Some(diagnostics),
        }),
    );

    let event = frame_to_engine_event(&frame).unwrap();

    assert!(matches!(
        event,
        EngineEvent::DeliveryCompleted {
            send_enter: false,
            ..
        }
    ));
}

#[test]
fn revocation_ack_requires_cancel_reply_without_error() {
    use super::revocation::{classify_revocation_reply, RevocationOutcome};
    use rightkit_dictation_core::engine::{EngineErrorPayload, StopKind};
    let ack = sidecar_frame(
        EngineSchemaName::TranscribingStarted,
        "cancel:1:cancel:watchdog",
        Some("s".into()),
        Some(EnginePayload::TranscribingStarted {
            stop_kind: Some(StopKind::Cancel),
            stop_target: None,
        }),
    );
    assert_eq!(classify_revocation_reply(Ok(ack)), RevocationOutcome::Acked);

    let wrong_kind = sidecar_frame(
        EngineSchemaName::TranscribingStarted,
        "cancel:2",
        Some("s".into()),
        Some(EnginePayload::TranscribingStarted {
            stop_kind: Some(StopKind::Stop),
            stop_target: None,
        }),
    );
    assert!(matches!(
        classify_revocation_reply(Ok(wrong_kind)),
        RevocationOutcome::Failed { .. }
    ));

    let mut errored = sidecar_frame(
        EngineSchemaName::TranscribingStarted,
        "cancel:3",
        Some("s".into()),
        None,
    );
    errored.error = Some(EngineErrorPayload {
        code: "x".into(),
        message: "boom".into(),
        retryable: false,
        diagnostics: None,
    });
    assert!(matches!(
        classify_revocation_reply(Ok(errored)),
        RevocationOutcome::Failed { .. }
    ));

    assert!(matches!(
        classify_revocation_reply(Err("sidecar call timeout/request failure: timed out".into())),
        RevocationOutcome::Failed { .. }
    ));
}

#[test]
fn revoke_with_ack_does_not_spawn_a_sidecar_when_none_runs() {
    use super::revocation::RevocationOutcome;
    use rightkit_dictation_core::engine::StopKind;
    crate::test_support::data_root();
    let (supervisor, _rx) = super::EngineSupervisor::new(false);
    let frame = sidecar_frame(
        EngineSchemaName::TranscribingStarted,
        "cancel:9",
        Some("s".into()),
        Some(EnginePayload::TranscribingStarted {
            stop_kind: Some(StopKind::Cancel),
            stop_target: None,
        }),
    );
    assert_eq!(
        supervisor.revoke_with_ack(&frame, std::time::Duration::from_millis(50)),
        RevocationOutcome::NotRunning
    );
    assert_eq!(supervisor.generation(), 0);
}

#[test]
fn supervisor_final_wait_tracks_per_session() {
    crate::test_support::data_root();
    let (supervisor, _rx) = super::EngineSupervisor::new(false);
    assert!(!supervisor.final_wait_expired("s"));
    supervisor.note_recording_started("s");
    supervisor.arm_final_wait("s");
    assert!(!supervisor.final_wait_expired("s"));
    supervisor.clear_final_wait("s");
    assert!(!supervisor.final_wait_expired("s"));
}

/// A crash is recovered by demanding RightKit's on-demand restart, never by calling `rk.start()`
/// again (which would reset the rolling budget). Every demand below runs against a stub engine that
/// says hello and then dies; with a budget of 3 restarts the stub is spawned exactly 4 times
/// (the run plus 3 restarts) however many `start()` demands follow, and the exhausted budget is
/// reported, not reset.
#[cfg(unix)]
#[test]
fn repeated_start_demands_cannot_reset_the_restart_breaker() {
    use rightkit_job_queue::{OwnedCommand, RestartMode, RestartPolicy};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    let spawns = Arc::new(AtomicUsize::new(0));
    let counter = spawns.clone();
    let policy = RestartPolicy::new(
        RestartMode::OnDemand,
        3,
        Duration::from_secs(60),
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .unwrap();
    crate::test_support::data_root();
    let (supervisor, _events) = super::EngineSupervisor::with_parts(
        policy,
        Arc::new(Mutex::new(None)),
        false,
        move || {
            counter.fetch_add(1, Ordering::SeqCst);
            let mut command = OwnedCommand::new("/bin/sh");
            command.env_allowlist(["PATH"]);
            command.command_mut().arg("-c").arg(
                r#"printf '%s\n' '{"type":"hello","engine":"t","version":"t/1","contract_version":1,"instance":"i"}'; sleep 0.3; exit 1"#,
            );
            Ok(command)
        },
    );
    assert!(
        supervisor.start().is_ok(),
        "the first start is the explicit new run"
    );
    let mut last = Ok(String::new());
    for _ in 0..8 {
        let deadline = Instant::now() + Duration::from_secs(5);
        while supervisor.is_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        last = supervisor.start();
    }
    assert_eq!(
        spawns.load(Ordering::SeqCst),
        4,
        "demands must not reset the budget: 1 run + 3 granted restarts"
    );
    assert!(
        last.is_err(),
        "the spent budget is reported to the caller: {last:?}"
    );

    // An intentional shutdown ends the run: the next start is an explicit new run.
    supervisor.shutdown();
    assert!(supervisor.start().is_ok());
    assert_eq!(spawns.load(Ordering::SeqCst), 5);
    supervisor.shutdown();
}

#[cfg(unix)]
thread_local! {
    /// What the supervisor config provider below reports on THIS thread: BYOK delivery is eligible
    /// while set. `start()` reads the config on the caller's thread, so only the test that sets it
    /// sees it; the other supervisor tests in this binary run on their own threads and see none.
    static KEYS_ELIGIBLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Held by the tests that write or read the process-wide polish policy.
#[cfg(unix)]
static L3_POLICY_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The provider is process-wide and set once, so every test that needs one installs this one.
#[cfg(unix)]
fn install_test_config() {
    let _ = crate::install_supervisor_config_provider(|| crate::SupervisorConfig {
        ai_polish_enabled: KEYS_ELIGIBLE.get(),
        product_provider_ready: KEYS_ELIGIBLE.get(),
        ..Default::default()
    });
}

/// A change whose restart waits for a file job holds at once: the recorded policy is what the next
/// config push sends, and an engine that does not take the new keys loses cloud consent.
#[cfg(unix)]
#[test]
fn a_change_applied_without_a_restart_records_the_policy_and_fails_closed() {
    use rightkit_job_queue::{OwnedCommand, RestartMode, RestartPolicy};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    let _policy = L3_POLICY_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    install_test_config();
    let consent = || super::l3_policy_value()["cloud_consent"] == true;
    let policy = RestartPolicy::new(
        RestartMode::OnDemand,
        3,
        Duration::from_secs(60),
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .unwrap();
    // Says hello and never acknowledges a key hand-off.
    crate::test_support::data_root();
    let (supervisor, _events) = super::EngineSupervisor::with_parts(
        policy,
        Arc::new(Mutex::new(None)),
        false,
        || {
            let mut command = OwnedCommand::new("/bin/sh");
            command.env_allowlist(["PATH"]);
            command.command_mut().arg("-c").arg(
                r#"printf '%s\n' '{"type":"hello","engine":"t","version":"t/1","contract_version":1,"instance":"i"}'; while IFS= read -r line; do case "$line" in *shutdown*) exit 0;; esac; done"#,
            );
            Ok(command)
        },
    );

    KEYS_ELIGIBLE.set(true);
    assert_eq!(supervisor.apply_l3_policy_now(), Ok(()));
    assert!(consent());
    KEYS_ELIGIBLE.set(false);
    assert_eq!(supervisor.apply_l3_policy_now(), Ok(()));
    assert!(!consent(), "switched off: the next push carries no consent");

    assert!(supervisor.start().is_ok());
    KEYS_ELIGIBLE.set(true);
    assert!(supervisor.apply_l3_policy_now().is_err());
    assert!(!consent(), "the engine may still hold the old keys");
    assert!(supervisor.is_running(), "an engine in use is left alone");
    supervisor.shutdown();
}

/// engine-runtime#8, engine-runtime#c1. `KeyGate` keeps a generation's failed delivery for good,
/// so one lost ack left a cloud-polish user unable to start dictation until a settings change or
/// a relaunch. The failed generation is retired: the next `start()` spawns a fresh one that is
/// delivered to afresh.
#[cfg(unix)]
#[test]
fn a_failed_key_delivery_retires_its_generation_and_the_next_start_redelivers() {
    use rightkit_job_queue::{OwnedCommand, RestartMode, RestartPolicy};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    install_test_config();
    KEYS_ELIGIBLE.set(true);

    let spawns = Arc::new(AtomicUsize::new(0));
    let counter = spawns.clone();
    let policy = RestartPolicy::new(
        RestartMode::OnDemand,
        3,
        Duration::from_secs(60),
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .unwrap();
    // Says hello, then reads stdin forever without ever acknowledging the key hand-off; it leaves
    // when asked to shut down or when stdin closes.
    crate::test_support::data_root();
    let (supervisor, _events) = super::EngineSupervisor::with_parts(
        policy,
        Arc::new(Mutex::new(None)),
        false,
        move || {
            counter.fetch_add(1, Ordering::SeqCst);
            let mut command = OwnedCommand::new("/bin/sh");
            command.env_allowlist(["PATH"]);
            command.command_mut().arg("-c").arg(
                r#"printf '%s\n' '{"type":"hello","engine":"t","version":"t/1","contract_version":1,"instance":"i"}'; while IFS= read -r line; do case "$line" in *shutdown*) exit 0;; esac; done"#,
            );
            Ok(command)
        },
    );

    let first = supervisor.start();
    let error = first.expect_err("no ack: the delivery failed");
    assert!(
        error.starts_with("provider key delivery failed:"),
        "typed delivery failure, got {error}"
    );
    let failed_generation = supervisor.generation();
    assert!(
        !supervisor.is_running(),
        "the generation whose delivery failed is retired"
    );

    // The failure was that generation's alone: with delivery eligible again a start succeeds on a
    // new generation instead of returning the old failure forever.
    KEYS_ELIGIBLE.set(false);
    assert!(
        supervisor.start().is_ok(),
        "the next start is a fresh generation"
    );
    assert!(supervisor.generation() > failed_generation);
    assert_eq!(spawns.load(Ordering::SeqCst), 2);
    supervisor.shutdown();
}

/// A running engine whose key hand-off failed during a recording. It never answers a file request,
/// and creates `seen` when one reaches it.
#[cfg(unix)]
fn engine_with_a_failed_hand_off(
    seen: &std::path::Path,
) -> (
    super::EngineSupervisor,
    std::sync::mpsc::Receiver<super::SupervisorEvent>,
) {
    use rightkit_job_queue::{OwnedCommand, RestartMode, RestartPolicy};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    install_test_config();
    let _ = std::fs::remove_file(seen);
    let policy = RestartPolicy::new(
        RestartMode::OnDemand,
        3,
        Duration::from_secs(60),
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .unwrap();
    let marker = seen.to_path_buf();
    crate::test_support::data_root();
    let (supervisor, events) = super::EngineSupervisor::with_parts(
        policy,
        Arc::new(Mutex::new(None)),
        false,
        move || {
            let mut command = OwnedCommand::new("/bin/sh");
            command.env_allowlist(["PATH"]);
            command.command_mut().arg("-c").arg(
                r#"printf '%s\n' '{"type":"hello","engine":"t","version":"t/1","contract_version":1,"instance":"i"}'; while IFS= read -r line; do case "$line" in *shutdown*) exit 0;; *file_transcription_request*) : > "$0";; esac; done"#,
            ).arg(&marker);
            Ok(command)
        },
    );
    KEYS_ELIGIBLE.set(true);
    assert!(supervisor.start_without_keys().is_ok());
    let claim = supervisor.claim_provider_keys_for_start();
    assert!(supervisor.deliver_claimed_provider_keys(claim).is_err());
    (supervisor, events)
}

#[cfg(unix)]
fn file_request() -> EngineFrame {
    sidecar_frame(
        EngineSchemaName::FileTranscriptionRequest,
        "transcribe_file:1",
        None,
        Some(EnginePayload::FileTranscriptionRequest {
            path: "a.wav".into(),
            verbatim: false,
        }),
    )
}

#[cfg(unix)]
fn wait_for_marker(seen: &std::path::Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !seen.exists() {
        assert!(std::time::Instant::now() < deadline, "no file request");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(unix)]
#[test]
fn a_dictation_leaves_the_engine_to_a_running_file_and_retires_it_afterwards() {
    let seen = std::env::temp_dir().join(format!("rk-file-kept-{}", std::process::id()));
    let (supervisor, _events) = engine_with_a_failed_hand_off(&seen);
    let failed = supervisor.generation();
    let frame = file_request();

    std::thread::scope(|scope| {
        let file = scope.spawn(|| supervisor.call(&frame, std::time::Duration::from_secs(3)));
        wait_for_marker(&seen);
        assert!(supervisor.start_without_keys().is_ok());
        assert_eq!(supervisor.generation(), failed, "the file keeps its engine");
        assert!(file.join().unwrap().is_err(), "the stub never answers");
    });

    assert!(supervisor.start_without_keys().is_ok());
    assert!(supervisor.generation() > failed, "the retirement was kept");
    supervisor.shutdown();
    let _ = std::fs::remove_file(&seen);
}

#[cfg(unix)]
#[test]
fn a_removed_key_the_engine_did_not_take_retires_it_even_under_a_file() {
    let _policy = L3_POLICY_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let seen = std::env::temp_dir().join(format!("rk-file-stale-{}", std::process::id()));
    let (supervisor, _events) = engine_with_a_failed_hand_off(&seen);
    let failed = supervisor.generation();
    let frame = file_request();

    std::thread::scope(|scope| {
        let file = scope.spawn(|| supervisor.call(&frame, std::time::Duration::from_secs(30)));
        wait_for_marker(&seen);
        KEYS_ELIGIBLE.set(false);
        assert!(supervisor.apply_l3_policy_now().is_err());
        assert!(supervisor.start_without_keys().is_ok());
        assert!(supervisor.generation() > failed, "privacy before the file");
        assert!(file.join().unwrap().is_err());
    });
    supervisor.shutdown();
    let _ = std::fs::remove_file(&seen);
}

#[test]
fn supervisor_config_debug_redacts_keys() {
    let secrets = [
        "test-groq-secret",
        "test-nvidia-secret",
        "test-router-secret",
    ];
    let [groq, nvidia, openrouter] = secrets.map(|secret| Some(SecretString::new(secret.into())));
    let config = crate::SupervisorConfig {
        groq_key: groq,
        nvidia_key: nvidia,
        openrouter_key: openrouter,
        ..Default::default()
    };
    let rendered = format!("{config:?}");
    for secret in secrets {
        assert!(
            !rendered.contains(secret),
            "SupervisorConfig Debug leaked a key"
        );
    }
    assert!(rendered.contains("<redacted>"));
}

#[test]
fn capability_gate_requires_the_advertised_string() {
    assert!(!super::advertises_live_l3(&[]));
    assert!(!super::advertises_live_l3(&[
        "dictation".into(),
        "final_only".into()
    ]));
    assert!(super::advertises_live_l3(&[
        "dictation".into(),
        "live_l3_reconfigure".into()
    ]));
}

#[test]
fn idle_supervisor_without_a_sidecar_needs_no_restart_or_message() {
    crate::test_support::data_root();
    let (supervisor, _events) = super::EngineSupervisor::new(false);
    assert_eq!(supervisor.reconfigure_l3_live(), Ok(true));
}
