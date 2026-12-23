use super::{
    capture_recovery::*, probe_decisions::*, worker_api::*, worker_clock::*, worker_main::*,
};

#[test]
fn worker_handle_epoch_only_interrupts_terminal_commands() {
    let (cmd_tx, cmd_rx) = channel();
    let (_event_tx, event_rx) = channel();
    let handle = WorkerHandle {
        cmd_tx: Some(cmd_tx),
        event_rx: Arc::new(Mutex::new(event_rx)),
        cancel_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        wait_signal: Arc::new(WorkerWaitSignal::default()),
        file_jobs: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };

    handle.send(WorkerCmd::ReloadModel { reply: None }).unwrap();
    handle
        .send(WorkerCmd::StartRecording {
            session_id: "epoch-test".into(),
            start_attempt: None,
        })
        .unwrap();
    assert_eq!(
        handle
            .cancel_epoch
            .load(std::sync::atomic::Ordering::Acquire),
        0
    );
    handle.send(WorkerCmd::Cancel).unwrap();
    assert_eq!(
        handle
            .cancel_epoch
            .load(std::sync::atomic::Ordering::Acquire),
        1
    );
    handle.send(WorkerCmd::Shutdown).unwrap();

    assert_eq!(
        handle
            .cancel_epoch
            .load(std::sync::atomic::Ordering::Acquire),
        2
    );
    assert!(matches!(
        cmd_rx.recv_timeout(Duration::from_secs(1)),
        Ok(WorkerCmd::ReloadModel { reply: None })
    ));
    assert!(matches!(
        cmd_rx.recv_timeout(Duration::from_secs(1)),
        Ok(WorkerCmd::StartRecording { session_id, .. }) if session_id == "epoch-test"
    ));
    assert!(matches!(
        cmd_rx.recv_timeout(Duration::from_secs(1)),
        Ok(WorkerCmd::Cancel)
    ));
    assert!(matches!(
        cmd_rx.recv_timeout(Duration::from_secs(1)),
        Ok(WorkerCmd::Shutdown)
    ));
}

#[test]
fn idle_wait_wakes_for_commands_internal_work_and_disconnect() {
    let signal = Arc::new(WorkerWaitSignal::default());
    let (cmd_tx, cmd_rx) = channel();
    let signal_for_wait = Arc::clone(&signal);
    let waiting = std::thread::spawn(move || {
        Worker::wait_for_idle_command(&cmd_rx, &signal_for_wait, 0, None)
    });
    cmd_tx.send(WorkerCmd::Shutdown).unwrap();
    signal.notify();
    assert!(matches!(waiting.join().unwrap(), Ok(WorkerCmd::Shutdown)));

    let signal = Arc::new(WorkerWaitSignal::default());
    let (cmd_tx, cmd_rx) = channel();
    let signal_for_wait = Arc::clone(&signal);
    let observed = signal.snapshot();
    let waiting = std::thread::spawn(move || {
        Worker::wait_for_idle_command(&cmd_rx, &signal_for_wait, observed, None)
    });
    signal.notify();
    assert!(matches!(
        waiting.join().unwrap(),
        Err(RecvTimeoutError::Timeout)
    ));
    drop(cmd_tx);

    let (cmd_tx, cmd_rx) = channel();
    let (_event_tx, event_rx) = channel();
    let handle = WorkerHandle {
        cmd_tx: Some(cmd_tx),
        event_rx: Arc::new(Mutex::new(event_rx)),
        cancel_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        wait_signal: Arc::new(WorkerWaitSignal::default()),
        file_jobs: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    let signal_for_wait = Arc::clone(&handle.wait_signal);
    let observed = handle.wait_signal.snapshot();
    let waiting = std::thread::spawn(move || {
        Worker::wait_for_idle_command(&cmd_rx, &signal_for_wait, observed, None)
    });
    drop(handle);
    assert!(matches!(
        waiting.join().unwrap(),
        Err(RecvTimeoutError::Disconnected)
    ));
}

#[test]
fn idle_wait_does_not_miss_result_arriving_before_sleep() {
    let signal = WorkerWaitSignal::default();
    let (cmd_tx, cmd_rx) = channel();
    signal.notify();
    assert!(matches!(
        Worker::wait_for_idle_command(&cmd_rx, &signal, 0, None),
        Err(RecvTimeoutError::Timeout)
    ));
    drop(cmd_tx);
}

#[test]
fn reload_failure_is_owned_by_matching_start_session() {
    assert!(reload_failure_applies(
        true,
        Some(7),
        Some("session-7"),
        7,
        Some("session-7"),
    ));
    assert!(!reload_failure_applies(
        true,
        Some(6),
        Some("session-6"),
        7,
        Some("session-7"),
    ));
    assert!(!reload_failure_applies(
        true,
        Some(7),
        Some("session-old"),
        7,
        Some("session-7"),
    ));
    assert!(!reload_failure_applies(
        false,
        Some(7),
        Some("session-7"),
        7,
        Some("session-7"),
    ));
}

#[test]
fn capture_zero_guard_allows_startup_zeros_and_quiet_audio() {
    let mut guard = CaptureZeroGuard::default();
    guard.observe(&vec![0.0; CAPTURE_ZERO_GRACE_SAMPLES - 1]);
    assert!(!guard.needs_recovery());
    // Even very quiet finite audio is useful; this is not a VAD threshold.
    guard.observe(&[1.0e-12]);
    guard.observe(&vec![0.0; CAPTURE_ZERO_GRACE_SAMPLES - 1]);
    assert!(!guard.needs_recovery());
    guard.observe(&[0.0]);
    assert!(guard.needs_recovery());
}

#[test]
fn capture_zero_guard_recovers_once_across_recording_then_fails() {
    let mut guard = CaptureZeroGuard::default();
    // A failure in the middle of a chunk must count only its zero suffix.
    let mut chunk = vec![0.03; 800];
    chunk.extend(vec![0.0; CAPTURE_ZERO_GRACE_SAMPLES]);
    for samples in chunk.chunks(137) {
        guard.observe(samples);
    }
    assert!(guard.needs_recovery());
    assert!(guard.begin_repair().is_ok());
    assert!(!guard.needs_recovery());
    guard.observe(&[0.04, -0.02]);
    assert!(!guard.needs_recovery());
    guard.observe(&vec![0.0; CAPTURE_ZERO_GRACE_SAMPLES]);
    assert_eq!(guard.begin_repair(), Err(CAPTURE_NO_AUDIO_MESSAGE));
    // A new recording receives its own bounded budget.
    assert!(CaptureZeroGuard::default().begin_repair().is_ok());
}

#[test]
fn wake_diagnostics_are_numeric_only_and_identify_a_live_audio_kws_path() {
    let mut diagnostics = WakeDiagnostics::new(0.25, true);
    diagnostics.observe_audio(&[0.25, -0.25, 0.0, 0.0]);
    diagnostics.observe_decode(7);
    let value = diagnostics.payload("observing", "no_match", "info", "wake_observing");
    assert_eq!(value["event"], "wake_diagnostic");
    assert_eq!(value["mic_opened"], true);
    assert_eq!(value["audio_samples"], 4);
    assert_eq!(value["kws_decode_attempts"], 1);
    assert_eq!(value["score_available"], false);
    assert!(value.get("audio").is_none());
    assert!(value.get("transcript").is_none());
}

#[test]
fn quiet_final_audio_still_reaches_decoder() {
    let audio = vec![0.001; SAMPLE_RATE as usize];
    let mut calls = 0;
    let result = transcribe_conditioned(&audio, BlankPolicy::Final, |_| {
        calls += 1;
        Ok("decoded".to_string())
    });
    assert_eq!(result, Ok("decoded".to_string()));
    assert_eq!(calls, 1);
}

#[test]
fn blank_final_retries_same_route_and_recovers() {
    let audio = vec![0.001; SAMPLE_RATE as usize];
    let mut calls = 0;
    let result = transcribe_conditioned(&audio, BlankPolicy::Final, |_| {
        calls += 1;
        if calls == 1 {
            Ok(String::new())
        } else {
            Ok("recovered".to_string())
        }
    });
    assert_eq!(result, Ok("recovered".to_string()));
    assert_eq!(calls, 2);
}

#[test]
fn guarded_blank_final_retries_same_route_and_recovers() {
    let audio = vec![0.001; SAMPLE_RATE as usize];
    let mut calls = 0;
    let result = transcribe_conditioned(&audio, BlankPolicy::Final, |_| {
        calls += 1;
        if calls == 1 {
            Err(crate::asr::AUDIBLE_BLANK_TRANSCRIPTION_ERROR.to_string())
        } else {
            Ok("recovered".to_string())
        }
    });
    assert_eq!(result, Ok("recovered".to_string()));
    assert_eq!(calls, 2);
}

#[test]
fn blank_final_returns_audible_error_after_one_retry() {
    let audio = vec![0.001; SAMPLE_RATE as usize];
    let mut calls = 0;
    let result = transcribe_conditioned(&audio, BlankPolicy::Final, |_| {
        calls += 1;
        Ok(String::new())
    });
    assert_eq!(
        result,
        Err(crate::asr::AUDIBLE_BLANK_TRANSCRIPTION_ERROR.to_string())
    );
    assert_eq!(calls, 2);
}

#[test]
fn guarded_blank_final_returns_audible_error_after_one_retry() {
    let audio = vec![0.001; SAMPLE_RATE as usize];
    let mut calls = 0;
    let result: Result<String, String> = transcribe_conditioned(&audio, BlankPolicy::Final, |_| {
        calls += 1;
        Err(crate::asr::AUDIBLE_BLANK_TRANSCRIPTION_ERROR.to_string())
    });
    assert_eq!(
        result,
        Err(crate::asr::AUDIBLE_BLANK_TRANSCRIPTION_ERROR.to_string())
    );
    assert_eq!(calls, 2);
}

#[test]
fn silence_policy_discards_only_before_voice_then_stops_after_voice() {
    assert_eq!(
        silence_decision(false, Duration::from_millis(29_999)),
        SilenceDecision::KeepRecording
    );
    assert_eq!(
        silence_decision(false, Duration::from_millis(30_000)),
        SilenceDecision::DiscardInitialSilence
    );
    assert_eq!(
        silence_decision(true, Duration::from_millis(29_999)),
        SilenceDecision::KeepRecording
    );
    assert_eq!(
        silence_decision(true, Duration::from_millis(30_000)),
        SilenceDecision::KeepRecording
    );
    assert_eq!(
        silence_decision(true, Duration::from_millis(59_999)),
        SilenceDecision::KeepRecording
    );
    assert_eq!(
        silence_decision(true, Duration::from_millis(60_000)),
        SilenceDecision::StopAfterPostSpeechSilence
    );
}

#[test]
fn capture_ingress_rejects_non_finite_pcm_before_any_policy() {
    let healthy = vec![0.0, 0.25, -0.25];
    let healthy_history = validate_capture_pcm(&healthy, None).unwrap().history();
    assert!(validate_capture_pcm(&[0.0, f32::NAN], None).is_err());
    assert!(validate_capture_pcm(&[f32::INFINITY], None).is_err());
    let constant = vec![0.0; CAPTURE_LIVENESS_MIN_SAMPLES];
    assert!(validate_capture_pcm(&constant, None).is_ok());
    let clipped = vec![1.0; CAPTURE_LIVENESS_MIN_SAMPLES];
    assert!(validate_capture_pcm(&clipped, None).is_ok());
    let constant_history = validate_capture_pcm(&constant, None).unwrap().history();
    assert!(validate_capture_pcm(&constant, Some(&constant_history)).is_ok());
    let repeated = validate_capture_pcm(&healthy, Some(&healthy_history)).unwrap();
    assert!(repeated.discarded_repeat());
    let repeated_history = repeated.history();
    assert!(validate_capture_pcm(&healthy, Some(&repeated_history)).is_err());

    let changed = vec![0.0, 0.5, -0.5];
    let changed_history = validate_capture_pcm(&changed, Some(&repeated_history))
        .unwrap()
        .history();
    assert!(validate_capture_pcm(&healthy, Some(&changed_history)).is_ok());
}

/// A worker-clock instant `millis` after the start of the run.
fn worker_at(millis: u64) -> WorkerInstant {
    WorkerInstant::from_duration_since_start(Duration::from_millis(millis))
}

#[test]
fn opening_command_rolls_after_silero_without_waiting_for_pause() {
    assert_eq!(CMD_RETRY_MS, 50);
    assert_eq!(CMD_NEW_AUDIO_PROBE_SAMPLES, SAMPLE_RATE as usize / 20);
    let now = worker_at(10_000);
    assert!(opening_command_due_at(
        true,
        false,
        false,
        SAMPLE_RATE as usize / 2,
        0,
        Some(worker_at(10_000 - CMD_RETRY_MS)),
        now,
    ));
    assert!(!opening_command_due_at(
        false,
        false,
        false,
        SAMPLE_RATE as usize / 2,
        0,
        Some(worker_at(10_000 - CMD_RETRY_MS)),
        now,
    ));
}

#[test]
fn opening_command_fires_immediately_when_silero_closes_the_phrase() {
    let now = worker_at(10_000);
    assert!(opening_command_due_at(
        true,
        false,
        true,
        SAMPLE_RATE as usize,
        SAMPLE_RATE as usize,
        Some(now),
        now,
    ));
}

#[test]
fn opening_pause_probe_blocks_duplicate_while_in_flight() {
    let mut checked = false;
    mark_pause_probe_submitted(&mut checked, true);
    assert!(checked);
}

#[test]
fn opening_prefix_result_reopens_pause_probe_for_fresh_audio() {
    let mut checked = true;
    let mut pending = None;
    mark_opening_prefix_result_at(&mut checked, &mut pending, worker_at(10_000));
    assert!(!checked);
    assert!(pending.is_some());
}

#[test]
fn opening_command_requires_fresh_audio_and_stays_bounded() {
    let now = worker_at(10_000);
    assert!(!opening_command_due_at(
        true,
        false,
        false,
        CMD_MIN_PROBE_SAMPLES,
        CMD_MIN_PROBE_SAMPLES,
        Some(worker_at(10_000 - CMD_RETRY_MS)),
        now,
    ));
    assert!(!opening_command_due_at(
        true,
        false,
        false,
        CMD_WINDOW_SAMPLES + 1,
        0,
        Some(worker_at(10_000 - CMD_RETRY_MS)),
        now,
    ));
    assert!(opening_command_due_at(
        true,
        true,
        false,
        CMD_WINDOW_SAMPLES + CMD_NEW_AUDIO_PROBE_SAMPLES,
        CMD_WINDOW_SAMPLES,
        Some(worker_at(10_000 - CMD_RETRY_MS)),
        now,
    ));
}

#[test]
fn opening_prefix_retry_requires_fresh_post_pause_audio() {
    let now = worker_at(10_000);
    assert!(!opening_command_due_at(
        true,
        true,
        true,
        SAMPLE_RATE as usize,
        SAMPLE_RATE as usize,
        Some(now),
        now,
    ));
    assert!(opening_command_due_at(
        true,
        true,
        true,
        SAMPLE_RATE as usize + CMD_NEW_AUDIO_PROBE_SAMPLES,
        SAMPLE_RATE as usize,
        Some(now),
        now,
    ));
}

#[test]
fn ambiguous_opening_needs_same_action_on_later_pause_ready_probe() {
    let mut pending = None;

    // Field sequence: early ASR probes changed identity before one
    // pause-ready ambiguous result. No single result may stop recording.
    assert!(!opening_action_confirmation(
        &mut pending,
        "yeah",
        1_000,
        true,
        true,
    ));
    assert!(!opening_action_confirmation(
        &mut pending,
        "same",
        2_000,
        true,
        true,
    ));
    assert!(!opening_action_confirmation(
        &mut pending,
        "save",
        3_000,
        true,
        true,
    ));

    // Matching identity on a later probe can confirm only once the phrase
    // is pause-ready; equal sample counts are not a second observation.
    assert!(!opening_action_confirmation(
        &mut pending,
        "save",
        3_000,
        true,
        true,
    ));
    assert!(!opening_action_confirmation(
        &mut pending,
        "save",
        4_000,
        false,
        true,
    ));
    assert!(opening_action_confirmation(
        &mut pending,
        "save",
        5_000,
        true,
        true,
    ));
}

#[test]
fn complete_opening_needs_same_action_on_later_probe() {
    let mut pending = None;

    // Acoustic hypotheses can still change even when each result is a
    // grammar-complete command. One result must not stop recording.
    assert!(!opening_action_confirmation(
        &mut pending,
        "key:ctrl+s",
        1_000,
        true,
        false,
    ));
    assert!(opening_action_confirmation(
        &mut pending,
        "key:ctrl+s",
        2_000,
        true,
        false,
    ));
}

#[test]
fn blank_audible_probe_waits_for_more_audio_without_final_error() {
    let audio = vec![0.25; SAMPLE_RATE as usize];
    let mut calls = 0;
    let result = transcribe_conditioned(&audio, BlankPolicy::Probe, |_| {
        calls += 1;
        Ok(String::new())
    });
    assert_eq!(result, Ok(String::new()));
    assert_eq!(calls, 1);
}

#[test]
fn command_probe_keeps_pre_speech_prefix() {
    let speech_start = SAMPLE_RATE as usize;
    let start = speech_start.saturating_sub(CMD_PREROLL_SAMPLES);
    assert_eq!(command_probe_start_sample(Some(start), 0), start);
    // With no speech start, fall back to the LAST CMD_WINDOW_SAMPLES of
    // audio so the standalone probe sees real speech (zephyr tail already
    // does this — without it, the pre-decode voice gate fails on the
    // leading silence in the full buffer; field bug 2026-07-06).
    assert_eq!(command_probe_start_sample(None, CMD_WINDOW_SAMPLES), 0);
    assert_eq!(
        command_probe_start_sample(None, CMD_WINDOW_SAMPLES + 4000),
        4000
    );
}

#[test]
fn zephyr_tail_hit_is_decided_from_short_tail_text() {
    use rightkit_text_polish::text_pipeline::{has_trailing_control_wake, parse_control_command};
    assert!(parse_control_command("please send this zephyr send").is_some());
    assert!(parse_control_command("zephyr stop").is_some());
    assert!(parse_control_command("please stop by later").is_none());
    assert!(has_trailing_control_wake("please send this zefyr"));
    assert!(!has_trailing_control_wake("the zephyr wind"));
}

#[test]
fn runtime_capture_accepts_silent_pcm_from_a_live_device() {
    let silence = vec![0.0f32; SAMPLE_RATE as usize / 12];
    assert!(!capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::Data(silence.clone())
    ));
    assert!(validate_capture_pcm(&silence, None).is_ok());
    assert!(capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::NoCallbacks
    ));
    assert!(capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::NoSamples
    ));
}

#[test]
fn runtime_capture_reports_digital_zero_but_reopens_nonfinite_readiness_pcm() {
    let silence = vec![0.0f32; SAMPLE_RATE as usize / 12];
    assert!(!capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::Data(silence.clone())
    ));
    // capture_first_buffer_outcome classifies digital-zero / non-finite
    // first buffers on every platform; requires_reopen only catches the
    // non-finite case, so digital-zero silence is a valid readiness seed.
    assert_eq!(
        capture_first_buffer_outcome(&CaptureFirstBuffer::Data(silence)),
        "capture_stream_digital_zero"
    );
    let non_finite = vec![f32::NAN; SAMPLE_RATE as usize / 12];
    assert!(capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::Data(non_finite.clone())
    ));
    assert_eq!(
        capture_first_buffer_outcome(&CaptureFirstBuffer::Data(non_finite)),
        "capture_stream_non_finite"
    );
    assert!(validate_capture_pcm(&[0.0; 16], None).is_ok());
}

#[test]
fn tail_probe_policy_uses_full_context_on_every_platform() {
    let total = SAMPLE_RATE as usize * 10;
    assert_eq!(
        tail_probe_start_sample(total, TailProbeLane::Full),
        total - TAIL_WINDOW_SAMPLES
    );

    assert_eq!(
        tail_probe_start_sample(total, TailProbeLane::Fast),
        total - FAST_TAIL_WINDOW_SAMPLES
    );
    assert_eq!(FAST_TAIL_WINDOW_SAMPLES, SAMPLE_RATE as usize * 3);
}

#[test]
fn full_tail_fallback_requires_a_control_verb_and_fresh_audio() {
    // The measured 1.75-second Windows lane can retain the intent verb but
    // crop or distort the wake word. That requests the reliable 3s lane,
    // but never hot-loops on the same samples.
    assert!(should_run_full_tail_fallback(
        "enemies ever send.",
        false,
        TAIL_PREFIX_NEW_AUDIO_SAMPLES,
    ));
    assert!(should_run_full_tail_fallback(
        "and sephyr stop.",
        false,
        TAIL_PREFIX_NEW_AUDIO_SAMPLES,
    ));
    assert!(!should_run_full_tail_fallback(
        "enemies ever send.",
        false,
        TAIL_PREFIX_NEW_AUDIO_SAMPLES - 1,
    ));
    assert!(!should_run_full_tail_fallback(
        "enemies ever submit.",
        false,
        TAIL_PREFIX_NEW_AUDIO_SAMPLES,
    ));
    // Council revision: silence alone must never launch a blocking full
    // decode; the fallback requires transcript evidence of a control verb.
    assert!(!should_run_full_tail_fallback(
        "ordinary dictation",
        false,
        usize::MAX,
    ));
}

#[test]
fn full_tail_fallback_retries_an_armed_candidate() {
    assert!(should_run_full_tail_fallback(
        "ordinary dictation",
        true,
        TAIL_PREFIX_NEW_AUDIO_SAMPLES,
    ));
    assert!(!should_run_full_tail_fallback(
        "ordinary dictation",
        false,
        TAIL_PREFIX_NEW_AUDIO_SAMPLES,
    ));
}

#[test]
fn candidate_stays_fast_only_while_kws_still_sees_wake_or_verb() {
    assert!(should_keep_control_candidate_armed(false, true));
    assert!(!should_keep_control_candidate_armed(false, false));
    assert!(!should_keep_control_candidate_armed(true, true));
}

#[test]
fn full_tail_schedule_obeys_audio_gate_and_1500ms_candidate_expiry() {
    assert!(!tail_probe_due(SAMPLE_RATE as usize / 4, true));
    assert!(!tail_probe_due(SAMPLE_RATE as usize / 4 + 1, false));
    assert!(tail_probe_due(SAMPLE_RATE as usize / 4 + 1, true));
    assert!(!tail_prefix_expired(Duration::from_millis(1_499)));
    assert!(tail_prefix_expired(Duration::from_millis(1_500)));
    assert!(!should_run_full_tail_fallback(
        "ordinary dictation",
        true,
        TAIL_PREFIX_NEW_AUDIO_SAMPLES - 1,
    ));
    assert!(should_run_full_tail_fallback(
        "ordinary dictation",
        true,
        TAIL_PREFIX_NEW_AUDIO_SAMPLES,
    ));
}

#[test]
fn missed_vad_does_not_close_command_probing() {
    assert!(!pause_can_close_command_probe(false, true));
    assert!(!pause_can_close_command_probe(true, false));
    assert!(pause_can_close_command_probe(true, true));
}

#[test]
fn low_energy_first_speech_is_still_sent_to_silero() {
    let chunk = vec![0.0001; 320];
    let mut last_voice_at = worker_at(0);
    let mut heard_voice = false;
    let mut checked_this_pause = true;
    let mut speech_start_sample = None;
    let mut observed = false;

    observe_voice_chunk_at(
        &chunk,
        &mut last_voice_at,
        worker_at(10_000),
        &mut heard_voice,
        &mut checked_this_pause,
        |samples| {
            observed = true;
            assert_eq!(samples, chunk);
            true
        },
        &mut speech_start_sample,
        8_000,
    );

    assert!(observed, "Silero must own first-speech detection");
    assert!(heard_voice);
    assert!(!checked_this_pause);
    assert_eq!(speech_start_sample, Some(8_000 - CMD_PREROLL_SAMPLES));
}

#[test]
fn silero_silence_after_speech_does_not_refresh_voice_clock() {
    let chunk = vec![0.0; 320];
    let original_voice_at = worker_at(8_000);
    let mut last_voice_at = original_voice_at;
    let mut heard_voice = true;
    let mut checked_this_pause = true;
    let mut speech_start_sample = Some(4_000);
    let mut observed = false;

    observe_voice_chunk_at(
        &chunk,
        &mut last_voice_at,
        worker_at(10_000),
        &mut heard_voice,
        &mut checked_this_pause,
        |_| {
            observed = true;
            false
        },
        &mut speech_start_sample,
        12_000,
    );

    assert!(
        observed,
        "Silero must continue observing after first speech"
    );
    assert!(heard_voice, "silence must not erase prior speech evidence");
    assert_eq!(last_voice_at, original_voice_at);
    assert!(checked_this_pause);
    assert_eq!(speech_start_sample, Some(4_000));
}

#[test]
fn speech_after_command_pause_does_not_move_kws_context() {
    let chunk = vec![0.1; 320];
    let mut last_voice_at = worker_at(10_000 - (PAUSE_GATE_MS + 1));
    let mut heard_voice = true;
    let mut checked_this_pause = true;
    let mut speech_start_sample = Some(1_000);

    observe_voice_chunk_at(
        &chunk,
        &mut last_voice_at,
        worker_at(10_000),
        &mut heard_voice,
        &mut checked_this_pause,
        |_| true,
        &mut speech_start_sample,
        40_000,
    );

    assert_eq!(speech_start_sample, Some(1_000));
}

#[test]
fn speech_below_command_pause_keeps_current_kws_stream() {
    let chunk = vec![0.1; 320];
    let mut last_voice_at = worker_at(10_000 - PAUSE_GATE_MS.saturating_sub(1));
    let mut heard_voice = true;
    let mut checked_this_pause = true;
    let mut speech_start_sample = Some(1_000);

    observe_voice_chunk_at(
        &chunk,
        &mut last_voice_at,
        worker_at(10_000),
        &mut heard_voice,
        &mut checked_this_pause,
        |_| true,
        &mut speech_start_sample,
        40_000,
    );

    assert_eq!(speech_start_sample, Some(1_000));
}

#[test]
fn redacted_command_probe_keeps_counts_without_recognized_words() {
    let payload = command_probe_payload(CommandProbeLog {
        lane: "zephyr_tail_async",
        session_id: Some("session-1"),
        probe_ms: 2,
        recognized_text: "Zephyr send",
        classifier_result: "control_complete",
        speech_start_sample: Some(0),
        command_start: 0,
        command_samples: 16_000,
        total_samples: 16_000,
        pending_prefix: false,
        error: None,
    });
    let redacted = rightkit_dictation_core::redact_diagnostic_event(payload);
    assert_eq!(redacted["recognized_chars"], 11);
    assert_eq!(redacted["recognized_words"], 2);
    assert_eq!(redacted["recognized_empty"], false);
    assert_eq!(redacted["recognized_text"], "[redacted:diagnostics]");
    assert!(!redacted.to_string().contains("Zephyr"));
}

#[test]
fn capture_reopen_policy_reuses_an_unchanged_saved_device() {
    assert!(!capture_should_reopen(false, false));
    assert!(capture_should_reopen(true, false));
    assert!(capture_should_reopen(false, true));
}

#[test]
fn first_buffer_health_reopens_every_non_live_start_state() {
    use rightkit_audio::capture::{CaptureErrorKind, CaptureFirstBuffer};

    assert!(capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::NoCallbacks
    ));
    assert!(capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::NoSamples
    ));
    assert!(capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::StreamError(CaptureErrorKind::StreamInvalidated)
    ));
    assert!(!capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::Data(vec![0.0; CAPTURE_LIVENESS_MIN_SAMPLES])
    ));
    assert!(!capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::Data(vec![0.00001; CAPTURE_LIVENESS_MIN_SAMPLES - 1])
    ));
    assert!(!capture_first_buffer_requires_reopen(
        &CaptureFirstBuffer::Data(vec![0.00001; CAPTURE_LIVENESS_MIN_SAMPLES])
    ));
}

#[test]
fn capture_route_signature_detects_native_format_changes() {
    let devices = [DeviceInfo {
        id: 4,
        name: "MacBook Microphone".to_string(),
        native_rate: 48_000,
        channels: 1,
        sample_format: "F32".to_string(),
        is_default: true,
        transport: CaptureTransport::BuiltIn,
        form_factor: rightkit_audio::capture::CaptureFormFactor::Microphone,
        platform_id: Some("built-in".into()),
    }];
    let (_, baseline) = resolve_capture_route(None, &devices).unwrap();
    let mut changed = devices.clone();
    changed[0].native_rate = 24_000;
    let (_, call_route) = resolve_capture_route(None, &changed).unwrap();
    assert_ne!(baseline, call_route);
}

#[test]
fn system_default_switch_detects_identical_duplicate_devices() {
    let devices = [
        DeviceInfo {
            id: 0,
            name: "USB mic".to_string(),
            native_rate: 48_000,
            channels: 1,
            sample_format: "F32".to_string(),
            is_default: true,
            transport: CaptureTransport::Usb,
            form_factor: rightkit_audio::capture::CaptureFormFactor::Microphone,
            platform_id: Some("usb-a".into()),
        },
        DeviceInfo {
            id: 1,
            name: "USB mic".to_string(),
            native_rate: 48_000,
            channels: 1,
            sample_format: "F32".to_string(),
            is_default: false,
            transport: CaptureTransport::Usb,
            form_factor: rightkit_audio::capture::CaptureFormFactor::Microphone,
            platform_id: Some("usb-b".into()),
        },
    ];
    let (baseline_id, baseline) = resolve_capture_route(None, &devices).unwrap();
    let mut switched = devices.clone();
    switched[0].is_default = false;
    switched[1].is_default = true;
    let (switched_id, current) = resolve_capture_route(None, &switched).unwrap();

    assert_eq!(baseline_id, None);
    assert_eq!(switched_id, None);
    assert_eq!(
        baseline.as_ref().unwrap().platform_id.as_deref(),
        Some("usb-a")
    );
    assert_eq!(
        current.as_ref().unwrap().platform_id.as_deref(),
        Some("usb-b")
    );
    assert!(baseline.as_ref().unwrap().uses_system_default);
    assert!(current.as_ref().unwrap().uses_system_default);
    assert!(capture_route_changed(&baseline, &current));
}

#[test]
fn missing_saved_microphone_never_silently_switches_to_default() {
    let devices = [DeviceInfo {
        id: 0,
        name: "MacBook Microphone".to_string(),
        native_rate: 48_000,
        channels: 1,
        sample_format: "F32".to_string(),
        is_default: true,
        transport: CaptureTransport::BuiltIn,
        form_factor: rightkit_audio::capture::CaptureFormFactor::Microphone,
        platform_id: Some("built-in".into()),
    }];
    let saved = r#"device:{"platform_id":"missing","name":"USB mic"}"#;
    let error = resolve_capture_route(Some(saved), &devices).unwrap_err();
    assert_eq!(error, "saved microphone is unavailable: USB mic");
}

#[test]
fn duplicate_named_microphones_never_resolve_a_stale_platform_id() {
    let devices = [
        DeviceInfo {
            id: 1,
            name: "USB mic".to_string(),
            native_rate: 48_000,
            channels: 1,
            sample_format: "F32".to_string(),
            is_default: false,
            transport: CaptureTransport::Usb,
            form_factor: rightkit_audio::capture::CaptureFormFactor::Microphone,
            platform_id: Some("usb-a".into()),
        },
        DeviceInfo {
            id: 2,
            name: "USB mic".to_string(),
            native_rate: 48_000,
            channels: 1,
            sample_format: "F32".to_string(),
            is_default: false,
            transport: CaptureTransport::Usb,
            form_factor: rightkit_audio::capture::CaptureFormFactor::Microphone,
            platform_id: Some("usb-b".into()),
        },
    ];
    let saved = r#"device:{"platform_id":"missing","name":"USB mic"}"#;
    let error = resolve_capture_route(Some(saved), &devices).unwrap_err();
    assert_eq!(error, "saved microphone is unavailable: USB mic");
}

#[test]
fn active_capture_route_change_requires_a_stream_rebuild() {
    let before = CaptureRouteSignature {
        device_id: 0,
        platform_id: Some("built-in".into()),
        uses_system_default: true,
        name: "Laptop Microphone".into(),
        native_rate: 48_000,
        channels: 2,
        sample_format: "F32".into(),
        transport: CaptureTransport::BuiltIn,
        form_factor: rightkit_audio::capture::CaptureFormFactor::Microphone,
    };
    let during_call = CaptureRouteSignature {
        device_id: 1,
        platform_id: Some("headset".into()),
        uses_system_default: true,
        name: "Headset Microphone (Hands-Free)".into(),
        native_rate: 16_000,
        channels: 1,
        sample_format: "F32".into(),
        transport: CaptureTransport::Bluetooth,
        form_factor: rightkit_audio::capture::CaptureFormFactor::Headset,
    };
    assert!(capture_route_changed(&Some(before), &Some(during_call)));
}

#[test]
fn bluetooth_capture_gets_route_specific_settle_budget() {
    let bluetooth = CaptureRouteSignature {
        device_id: 1,
        platform_id: Some("headset".into()),
        uses_system_default: false,
        name: "Headset".into(),
        native_rate: 16_000,
        channels: 1,
        sample_format: "F32".into(),
        transport: CaptureTransport::Bluetooth,
        form_factor: rightkit_audio::capture::CaptureFormFactor::Headset,
    };
    assert_eq!(capture_settle_budget_ms(Some(&bluetooth), false), 1_500);
    assert_eq!(capture_settle_budget_ms(Some(&bluetooth), true), 1_500);
    assert_eq!(capture_settle_budget_ms(None, false), 250);
    assert_eq!(capture_settle_budget_ms(None, true), 500);
}

#[test]
fn command_probe_queue_is_bounded_and_reports_failure_without_blocking() {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    assert_eq!(
        enqueue_command_probe(&tx, serde_json::json!({"event": "first"})),
        CommandProbeEnqueueResult::Queued
    );
    assert_eq!(
        enqueue_command_probe(&tx, serde_json::json!({"event": "overflow"})),
        CommandProbeEnqueueResult::Full
    );
    drop(rx);
    assert_eq!(
        enqueue_command_probe(&tx, serde_json::json!({"event": "disconnected"})),
        CommandProbeEnqueueResult::Disconnected
    );
}

/// A handle whose worker never answers, so a job stays in flight until it is cancelled.
fn silent_worker_handle() -> (WorkerHandle, Receiver<WorkerCmd>) {
    let (cmd_tx, cmd_rx) = channel::<WorkerCmd>();
    let (_event_tx, event_rx) = channel::<WorkerEvent>();
    let handle = WorkerHandle {
        cmd_tx: Some(cmd_tx),
        event_rx: Arc::new(Mutex::new(event_rx)),
        cancel_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        wait_signal: Arc::new(WorkerWaitSignal::default()),
        file_jobs: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    (handle, cmd_rx)
}

#[test]
fn own_file_transcription_stops_when_its_cancel_flag_is_set() {
    let (handle, cmd_rx) = silent_worker_handle();
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let job = {
        let handle = handle.clone();
        let cancel = Arc::clone(&cancel);
        std::thread::spawn(move || {
            handle.transcribe_file_own(std::path::PathBuf::from("a.wav"), cancel)
        })
    };
    let command = cmd_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("job sent");
    assert!(
        matches!(&command, WorkerCmd::TranscribeFileJob { progress, .. } if progress.own),
        "the app's own job must be marked own"
    );
    assert!(handle.has_file_work());
    cancel.store(true, std::sync::atomic::Ordering::Release);
    let error = job.join().unwrap().unwrap_err();
    assert_eq!(error, "file transcription cancelled");
    assert!(!handle.has_file_work());
}

#[test]
fn dummy_worker_reload_replies_ready() {
    let worker = spawn_dummy_worker(Arc::new(Mutex::new(FocusTracker::new()))).unwrap();
    assert!(!worker.reload_model().unwrap());
    let _ = worker.send(WorkerCmd::Shutdown);
}

#[test]
fn duration_cap_trips_at_exactly_the_configured_ceiling() {
    assert!(!recording_duration_cap_exceeded(MAX_RECORDING_SAMPLES - 1));
    assert!(recording_duration_cap_exceeded(MAX_RECORDING_SAMPLES));
    assert!(recording_duration_cap_exceeded(MAX_RECORDING_SAMPLES + 1));
    // Sanity: cap is 30 minutes at 16kHz, not some other unit slip.
    assert_eq!(MAX_RECORDING_SAMPLES, 30 * 60 * SAMPLE_RATE as usize);
}

#[test]
fn probe_gate_stashes_stop_without_dropping_it() {
    let (tx, rx) = channel::<WorkerCmd>();
    let mut stash: Option<WorkerCmd> = None;

    // Nothing queued yet — gate stays clear, nothing stashed.
    assert!(probe_gate_clear(&rx, &mut stash));
    assert!(stash.is_none());

    // Stop queued — gate closes, and the command is captured (not lost).
    tx.send(WorkerCmd::StopRecording { send_enter: true })
        .unwrap();
    assert!(!probe_gate_clear(&rx, &mut stash));
    assert!(stop_or_cancel_stashed(&stash));

    // A second peek must not pull another item off the channel (only one
    // command is ever in flight through the stash at a time).
    tx.send(WorkerCmd::Cancel).unwrap();
    assert!(!probe_gate_clear(&rx, &mut stash));
    assert!(matches!(
        stash,
        Some(WorkerCmd::StopRecording { send_enter: true })
    ));
    // The Cancel is still sitting in the channel, unconsumed.
    assert!(matches!(rx.try_recv(), Ok(WorkerCmd::Cancel)));
}

#[test]
fn all_zero_live_capture_reports_no_microphone_audio_on_any_platform() {
    // Goal 1 (2026-09-14 mac/windows divergence fix): the Stop-time
    // all-zero-buffer short-circuit is a pure function of the samples,
    // not a macOS-only behavior — Windows must get the same explicit
    // error instead of an ASR call on a garbage all-zero buffer.
    let all_zero = vec![0.0f32; SAMPLE_RATE as usize / 4];
    assert!(is_no_microphone_audio_at_stop(&all_zero, true));
    // A replayed (fixture/bakeoff) capture is exempt even when all-zero.
    assert!(!is_no_microphone_audio_at_stop(&all_zero, false));
    // An empty buffer never trips it (nothing to misreport).
    assert!(!is_no_microphone_audio_at_stop(&[], true));
    // Real (non-zero) audio never trips it.
    let mut has_signal = vec![0.0f32; SAMPLE_RATE as usize / 4];
    has_signal[10] = 0.01;
    assert!(!is_no_microphone_audio_at_stop(&has_signal, true));
}

#[test]
fn probe_gate_does_not_block_on_non_stop_commands() {
    let (tx, rx) = channel::<WorkerCmd>();
    let mut stash: Option<WorkerCmd> = None;
    tx.send(WorkerCmd::ReloadModel { reply: None }).unwrap();
    // A queued-but-unrelated command is stashed (not dropped) but does not
    // close the probe gate.
    assert!(probe_gate_clear(&rx, &mut stash));
    assert!(matches!(stash, Some(WorkerCmd::ReloadModel { .. })));
}

#[test]
fn only_a_replacement_microphone_fails_on_a_start_of_zeros() {
    use rightkit_audio::capture::CaptureFirstBuffer::{Data, NoCallbacks};

    let zeros = Data(vec![0.0; CAPTURE_LIVENESS_MIN_SAMPLES]);
    let quiet = Data(vec![0.00001; CAPTURE_LIVENESS_MIN_SAMPLES]);
    assert!(capture_start_failed(&zeros, true));
    assert!(!capture_start_failed(&zeros, false));
    assert!(!capture_start_failed(&quiet, true));
    assert!(capture_start_failed(&NoCallbacks, true));
}
