use super::*;

#[test]
fn production_decoder_contract_is_cross_platform() {
    assert_eq!(NUM_THREADS, 1);
    assert_eq!(MAX_ACTIVE_PATHS, 8);
    assert_eq!(KwsSwitches::default().max_active_paths, 12);
    assert_eq!(NUM_TRAILING_BLANKS, 0);
    assert_eq!(CONFIRM_CONTEXT_SAMPLES, SAMPLE_RATE as usize * 2);
    assert_eq!(FRESH_CONFIRMATION_TAIL_SAMPLES, SAMPLE_RATE as usize / 5);
    assert_eq!(command_text("@ZEPHYR_STOP"), Some("zephyr stop"));
    assert_eq!(command_text("ZEPHYR_SEND"), Some("zephyr send"));
    assert_eq!(command_text("@ZEPHYR_CANCEL"), Some("zephyr cancel"));
}

#[test]
fn hey_wake_result_passes_filter_without_becoming_command_text() {
    assert!(accepts_keyword_result("@HEY_ZEPHYR"));
    assert_eq!(command_text("@HEY_ZEPHYR"), None);
}

#[test]
fn first_decode_boundary_is_relative_to_native_stream_origin() {
    assert_eq!(
        next_decode_boundary(123, KWS_DECODE_STEP_SAMPLES),
        123 + KWS_DECODE_STEP_SAMPLES
    );
    assert_eq!(
        next_decode_boundary(KWS_DECODE_STEP_SAMPLES, KWS_DECODE_STEP_SAMPLES),
        KWS_DECODE_STEP_SAMPLES * 2
    );
}

#[test]
fn cascade_clock_deduplicates_overlapping_wake_and_accrues_confirmation() {
    let mut clock = CascadeClock::default();
    assert!(clock
        .observe_wake(10_000, 18_000, (Some(10_000), "test"))
        .is_some());
    assert!(clock
        .observe_wake(10_240, 18_320, (Some(10_240), "test"))
        .is_none());
    assert!(!clock.expire_if_needed(41_999, CONFIRM_TIMEOUT_SAMPLES));
    assert!(clock.expire_if_needed(42_001, CONFIRM_TIMEOUT_SAMPLES));
    assert!(clock.candidate().is_none());
}

#[test]
fn cascade_clock_replaces_close_non_overlapping_wake() {
    let mut clock = CascadeClock::default();
    assert!(clock
        .observe_wake(10_000, 14_000, (Some(10_000), "test"))
        .is_some());
    // A second command can begin inside the old fixed one-second
    // refractory window. It must own confirmation and the eventual cut.
    assert!(clock
        .observe_wake(14_001, 18_000, (Some(14_001), "test"))
        .is_some());
    assert_eq!(
        clock.candidate(),
        Some(WakeCandidate {
            id: 2,
            start_sample: 14_001,
            end_sample: 18_000,
            cut_start_sample: Some(14_001),
            cut_source: "test",
        })
    );
}

#[test]
fn cascade_clock_expires_unconfirmed_wake_after_confirmation_timeout() {
    let mut clock = CascadeClock::default();
    assert!(clock
        .observe_wake(10_000, 14_000, (Some(10_000), "test"))
        .is_some());
    assert!(!clock.expire_if_needed(14_000 + CONFIRM_TIMEOUT_SAMPLES, CONFIRM_TIMEOUT_SAMPLES));
    assert!(clock.expire_if_needed(14_001 + CONFIRM_TIMEOUT_SAMPLES, CONFIRM_TIMEOUT_SAMPLES));
    assert_eq!(clock.candidate(), None);
}

#[test]
fn wake_decode_accepts_each_unseen_arrival_without_timer_gating() {
    assert_eq!(
        classify_confirmation_feed(320, 0, 640),
        ConfirmationFeed::Suffix { offset: 320 }
    );
    assert_eq!(
        classify_confirmation_feed(640, 0, 800),
        ConfirmationFeed::Suffix { offset: 640 }
    );
}

#[test]
fn persistent_confirmation_cursor_feeds_only_unseen_audio() {
    assert_eq!(
        classify_confirmation_feed(10_000, 9_000, 10_000),
        ConfirmationFeed::Duplicate
    );
    assert_eq!(
        classify_confirmation_feed(10_000, 9_000, 11_000),
        ConfirmationFeed::Suffix { offset: 1_000 }
    );
    assert_eq!(
        classify_confirmation_feed(10_000, 9_500, 11_000),
        ConfirmationFeed::Suffix { offset: 500 }
    );
}

#[test]
fn persistent_confirmation_cursor_rejects_stale_and_detects_gaps() {
    assert_eq!(
        classify_confirmation_feed(10_000, 9_000, 9_999),
        ConfirmationFeed::Stale
    );
    assert_eq!(
        classify_confirmation_feed(10_000, 10_001, 11_000),
        ConfirmationFeed::Gap
    );
}

#[test]
fn confirmed_action_boundary_uses_acoustic_wake_candidate() {
    let mapped = transcription_result_at_wake(
        KeywordResult {
            keyword: "@ZEPHYR_SEND".into(),
            // Confirmation timestamps are deliberately later than wake.
            timestamps: vec![1.4, 1.9],
            detection: None,
        },
        WakeCandidate {
            id: 1,
            start_sample: 24_000,
            end_sample: 31_000,
            cut_start_sample: Some(24_000),
            cut_source: "test",
        },
        16_000,
    );
    assert_eq!(mapped.text, "zephyr send");
    assert_eq!(mapped.tokens[0].start, 0.5);
    assert_eq!(mapped.tokens[0].end, 0.9375);
}

#[test]
fn rejects_keyword_paths_spanning_unrelated_speech() {
    assert!(!keyword_timestamps_are_plausible(
        &[],
        MAX_KEYWORD_SPAN_SECONDS
    ));
    assert!(!keyword_timestamps_are_plausible(
        &[7.6, 21.64],
        MAX_KEYWORD_SPAN_SECONDS
    ));
    assert!(!keyword_timestamps_are_plausible(
        &[1.0, 0.8],
        MAX_KEYWORD_SPAN_SECONDS
    ));
    assert!(keyword_timestamps_are_plausible(
        &[0.36, 1.48],
        MAX_KEYWORD_SPAN_SECONDS
    ));
}

#[test]
fn accepts_compact_path_without_inventing_a_second_timestamp_clock() {
    assert!(keyword_timestamps_are_plausible(
        &[7.6, 8.4],
        MAX_KEYWORD_SPAN_SECONDS
    ));
    assert!(keyword_timestamps_are_plausible(
        &[0.36, 1.12],
        MAX_KEYWORD_SPAN_SECONDS
    ));
}
