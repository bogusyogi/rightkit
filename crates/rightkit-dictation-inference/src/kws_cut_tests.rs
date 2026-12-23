//! Which cut a confirmed command takes: the guarded confirm-path estimate, the choice between
//! it and the wake candidate's cut, the report labels, and the wake debounce.

use super::*;

const MS: usize = SAMPLE_RATE as usize / 1_000;

fn wake(start: usize, end: usize) -> WakeCandidate {
    WakeCandidate {
        id: 1,
        start_sample: start,
        end_sample: end,
        cut_start_sample: Some(start),
        cut_source: "emission",
    }
}

// A candidate whose span is 100_000..110_000, wake cut 100_000.
fn cand() -> WakeCandidate {
    wake(100_000, 110_000)
}

/// The cut evidence the clock stores with an adopted detection.
fn at(sample: usize) -> (Option<usize>, &'static str) {
    (Some(sample), "emission")
}

#[test]
fn estimate_inside_the_span_cuts_with_the_shift() {
    // -200 ms at 16 kHz is -3200 samples.
    assert_eq!(guarded_confirm_cut(cand(), 101_000, -200), Some(97_800));
}

#[test]
fn estimate_just_before_the_start_is_still_the_same_occurrence() {
    let lead = CONFIRM_ALIGNED_GUARD_LEAD_SAMPLES;
    assert_eq!(
        guarded_confirm_cut(cand(), 100_000 - lead, 0),
        Some(100_000 - lead)
    );
}

#[test]
fn estimate_from_an_earlier_occurrence_falls_back() {
    let lead = CONFIRM_ALIGNED_GUARD_LEAD_SAMPLES;
    assert_eq!(guarded_confirm_cut(cand(), 100_000 - lead - 1, -200), None);
}

#[test]
fn estimate_from_a_later_occurrence_falls_back() {
    assert_eq!(guarded_confirm_cut(cand(), 110_001, -200), None);
}

#[test]
fn the_cut_never_goes_below_zero() {
    let early = WakeCandidate {
        start_sample: 1_000,
        end_sample: 9_000,
        cut_start_sample: Some(1_000),
        cut_source: "emission",
        id: 1,
    };
    assert_eq!(guarded_confirm_cut(early, 1_000, -200), Some(0));
}

#[test]
fn resolve_cut_picks_without_shift() {
    assert_eq!(
        resolve_cut(KwsCutSource::ConfirmFirstToken, 50_000, 60_000),
        (60_000, "confirm_first_token")
    );
    assert_eq!(
        resolve_cut(KwsCutSource::ConfirmEarlier, 50_000, 40_000),
        (40_000, "confirm_earlier")
    );
    assert_eq!(
        resolve_cut(KwsCutSource::ConfirmEarlier, 50_000, 60_000),
        (50_000, "wake_earlier")
    );
    assert_eq!(
        resolve_cut(KwsCutSource::WakeWithinConfirm, 50_000, 50_000 + 400 * MS),
        (50_000, "wake_within_400ms")
    );
    assert_eq!(
        resolve_cut(
            KwsCutSource::WakeWithinConfirm,
            50_000,
            50_000 + 400 * MS + 1
        ),
        (50_000 + 400 * MS + 1, "confirm_beyond_400ms")
    );
}

#[test]
fn shipped_control_ignores_confirm_evidence() {
    assert_eq!(
        decide_latched_cut(KwsCutSource::WakeCandidate, cand(), false, None, -200),
        LatchedCut::Cut(100_000, "wake_candidate")
    );
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::WakeCandidate,
            cand(),
            true,
            Some(101_000),
            -200
        ),
        LatchedCut::Cut(100_000, "wake_candidate")
    );
}

#[test]
fn rollback_control_keeps_shift_and_wake_fallback() {
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::ConfirmAligned,
            cand(),
            true,
            Some(101_000),
            -200
        ),
        LatchedCut::Cut(97_800, "confirm_aligned")
    );
    assert_eq!(
        decide_latched_cut(KwsCutSource::ConfirmAligned, cand(), true, None, -200),
        LatchedCut::Cut(100_000, "fallback_no_aligned_onset")
    );
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::ConfirmAligned,
            cand(),
            true,
            Some(120_000),
            -200
        ),
        LatchedCut::Cut(100_000, "fallback_occurrence_mismatch")
    );
}

#[test]
fn source_arms_ignore_the_shift() {
    for shift in [-200, 0, 300] {
        assert_eq!(
            decide_latched_cut(
                KwsCutSource::ConfirmFirstToken,
                cand(),
                true,
                Some(101_000),
                shift
            ),
            LatchedCut::Cut(101_000, "confirm_first_token")
        );
    }
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::ConfirmEarlier,
            cand(),
            true,
            Some(101_000),
            -200
        ),
        LatchedCut::Cut(100_000, "wake_earlier")
    );
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::ConfirmEarlier,
            cand(),
            true,
            Some(98_000),
            -200
        ),
        LatchedCut::Cut(98_000, "confirm_earlier")
    );
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::WakeWithinConfirm,
            cand(),
            true,
            Some(101_000),
            -200
        ),
        LatchedCut::Cut(100_000, "wake_within_400ms")
    );
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::WakeWithinConfirm,
            cand(),
            true,
            Some(108_000),
            -200
        ),
        LatchedCut::Cut(108_000, "confirm_beyond_400ms")
    );
}

#[test]
fn source_arms_abstain_instead_of_falling_back_to_wake() {
    for source in [
        KwsCutSource::ConfirmFirstToken,
        KwsCutSource::ConfirmEarlier,
        KwsCutSource::WakeWithinConfirm,
    ] {
        assert_eq!(
            decide_latched_cut(source, cand(), false, None, -200),
            LatchedCut::NoTrustedBoundary("no_trusted_boundary_no_origin")
        );
        assert_eq!(
            decide_latched_cut(source, cand(), true, None, -200),
            LatchedCut::NoTrustedBoundary("no_trusted_boundary_no_estimate")
        );
        assert_eq!(
            decide_latched_cut(source, cand(), true, Some(90_000), -200),
            LatchedCut::NoTrustedBoundary("no_trusted_boundary_occurrence_mismatch")
        );
        assert_eq!(
            decide_latched_cut(source, cand(), true, Some(110_001), -200),
            LatchedCut::NoTrustedBoundary("no_trusted_boundary_occurrence_mismatch")
        );
    }
}

#[test]
fn e2_e3_reject_an_out_of_range_wake_cut_even_if_the_confirm_estimate_passes() {
    let stale = WakeCandidate {
        start_sample: 100_000,
        end_sample: 110_000,
        cut_start_sample: Some(80_000),
        cut_source: "emission",
        id: 1,
    };
    for source in [
        KwsCutSource::ConfirmEarlier,
        KwsCutSource::WakeWithinConfirm,
    ] {
        assert_eq!(
            decide_latched_cut(source, stale, true, Some(101_000), -200),
            LatchedCut::NoTrustedBoundary("no_trusted_boundary_wake_cut_out_of_range")
        );
    }
    // E1 never selects the wake cut, so it is not blocked by it.
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::ConfirmFirstToken,
            stale,
            true,
            Some(101_000),
            -200
        ),
        LatchedCut::Cut(101_000, "confirm_first_token")
    );
    // A wake cut inside the 0.6 s lead is plausible.
    let lead_cut = 100_000 - CONFIRM_ALIGNED_GUARD_LEAD_SAMPLES;
    let near = WakeCandidate {
        cut_start_sample: Some(lead_cut),
        ..stale
    };
    assert!(cut_is_plausible(near, lead_cut));
    assert!(!cut_is_plausible(near, lead_cut - 1));
    assert!(!cut_is_plausible(near, 110_001));
}

#[test]
fn the_guard_is_plausibility_not_identity() {
    // An adjacent or repeated wake word inside the window passes the guard:
    // a first token 5 s after a 4 s-long candidate would not, but one at
    // the candidate's tail does, whichever occurrence it belongs to.
    assert!(guarded_confirm_cut(cand(), 109_900, 0).is_some());
    assert!(guarded_confirm_cut(cand(), 99_000, 0).is_some());
    // Outside the window it is only "not trusted for this candidate".
    assert_eq!(guarded_confirm_cut(cand(), 110_001, 0), None);
}

#[test]
fn emission_sources_use_their_own_labels_and_never_shift() {
    // Same numbers as the aligned zero-shift sources; only the labels differ, and the
    // legacy shift argument (-200) must not move any of them.
    assert_eq!(
        resolve_cut(KwsCutSource::ConfirmFirstTokenEmission, 50_000, 60_000),
        (60_000, "confirm_first_token_emission")
    );
    assert_eq!(
        resolve_cut(KwsCutSource::ConfirmEarlierEmission, 50_000, 40_000),
        (40_000, "confirm_earlier_emission")
    );
    assert_eq!(
        resolve_cut(KwsCutSource::ConfirmEarlierEmission, 50_000, 60_000),
        (50_000, "wake_earlier_emission")
    );
    assert_eq!(
        resolve_cut(
            KwsCutSource::WakeWithinConfirmEmission,
            50_000,
            50_000 + 400 * MS
        ),
        (50_000, "wake_within_400ms_emission")
    );
    assert_eq!(
        resolve_cut(
            KwsCutSource::WakeWithinConfirmEmission,
            50_000,
            50_000 + 400 * MS + 1
        ),
        (50_000 + 400 * MS + 1, "confirm_beyond_400ms_emission")
    );
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::ConfirmFirstTokenEmission,
            cand(),
            true,
            Some(101_000),
            -200
        ),
        LatchedCut::Cut(101_000, "confirm_first_token_emission")
    );
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::ConfirmAligned,
            cand(),
            true,
            Some(101_000),
            -200
        ),
        LatchedCut::Cut(100_000 + 1_000 - 200 * MS, "confirm_aligned")
    );
}

#[test]
fn emission_sources_abstain_and_guard_like_the_aligned_arms() {
    for source in [
        KwsCutSource::ConfirmFirstTokenEmission,
        KwsCutSource::ConfirmEarlierEmission,
        KwsCutSource::WakeWithinConfirmEmission,
    ] {
        assert_eq!(
            decide_latched_cut(source, cand(), false, None, -200),
            LatchedCut::NoTrustedBoundary("no_trusted_boundary_no_origin")
        );
        assert_eq!(
            decide_latched_cut(source, cand(), true, None, -200),
            LatchedCut::NoTrustedBoundary("no_trusted_boundary_no_emission_timestamp")
        );
        assert_eq!(
            decide_latched_cut(source, cand(), true, Some(90_000), -200),
            LatchedCut::NoTrustedBoundary("no_trusted_boundary_outside_candidate_window")
        );
        assert_eq!(
            decide_latched_cut(source, cand(), true, Some(110_001), -200),
            LatchedCut::NoTrustedBoundary("no_trusted_boundary_outside_candidate_window")
        );
    }
    let stale = WakeCandidate {
        start_sample: 100_000,
        end_sample: 110_000,
        cut_start_sample: Some(80_000),
        cut_source: "emission",
        id: 1,
    };
    for source in [
        KwsCutSource::ConfirmEarlierEmission,
        KwsCutSource::WakeWithinConfirmEmission,
    ] {
        assert_eq!(
            decide_latched_cut(source, stale, true, Some(101_000), -200),
            LatchedCut::NoTrustedBoundary("no_trusted_boundary_wake_cut_out_of_range")
        );
    }
    assert_eq!(
        decide_latched_cut(
            KwsCutSource::ConfirmFirstTokenEmission,
            stale,
            true,
            Some(101_000),
            -200
        ),
        LatchedCut::Cut(101_000, "confirm_first_token_emission")
    );
}

#[test]
fn emission_sample_needs_origin_and_a_valid_timestamp() {
    // Missing origin or timestamp: unavailable, never origin 0 or a default.
    assert_eq!(
        emission_confirm_sample(None, Some(1.0)),
        (Some(16_000), None)
    );
    assert_eq!(emission_confirm_sample(Some(5_000), None), (None, None));
    assert_eq!(emission_confirm_sample(None, None), (None, None));
    // Non-finite, negative or absurd timestamps are not converted.
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.5, 7_200.0] {
        assert_eq!(
            emission_confirm_sample(Some(5_000), Some(bad)),
            (None, None)
        );
    }
    // Raw is stream-relative; mapped = origin + raw on the one stream clock.
    assert_eq!(
        emission_confirm_sample(Some(100_000), Some(0.5)),
        (Some(8_000), Some(108_000))
    );
}

#[test]
fn emission_guard_cases_stale_repeated_missing_and_shifted_origin() {
    let source = KwsCutSource::ConfirmFirstTokenEmission;
    let abstain = LatchedCut::NoTrustedBoundary("no_trusted_boundary_outside_candidate_window");
    // Stale earlier /z/: the emission sample lies before the window start minus the lead.
    let stale = 100_000 - CONFIRM_ALIGNED_GUARD_LEAD_SAMPLES - 1;
    assert_eq!(
        decide_latched_cut(source, cand(), true, Some(stale), -200),
        abstain
    );
    // Just inside the lead is accepted (plausibility only).
    assert!(matches!(
        decide_latched_cut(
            source,
            cand(),
            true,
            Some(100_000 - CONFIRM_ALIGNED_GUARD_LEAD_SAMPLES),
            -200
        ),
        LatchedCut::Cut(..)
    ));
    // A repeated wake word inside the window passes: the guard is temporal
    // plausibility, it cannot tell which spoken occurrence the sample belongs to.
    assert!(matches!(
        decide_latched_cut(source, cand(), true, Some(109_900), -200),
        LatchedCut::Cut(109_900, "confirm_first_token_emission")
    ));
    // Reset origin (stream clock restarted at 0): a small estimate falls outside.
    let (_, reset) = emission_confirm_sample(Some(0), Some(0.5));
    assert_eq!(
        decide_latched_cut(source, cand(), true, reset, -200),
        abstain
    );
    // Shifted origin (stream started later than the candidate): estimate past the end.
    let (_, shifted) = emission_confirm_sample(Some(200_000), Some(0.5));
    assert_eq!(
        decide_latched_cut(source, cand(), true, shifted, -200),
        abstain
    );
    // A failed guard never falls back to the wake cut for any emission source.
    for source in [
        KwsCutSource::ConfirmFirstTokenEmission,
        KwsCutSource::ConfirmEarlierEmission,
        KwsCutSource::WakeWithinConfirmEmission,
    ] {
        assert_eq!(
            decide_latched_cut(source, cand(), true, Some(stale), -200),
            abstain
        );
    }
}

#[test]
fn checked_emission_differs_from_the_legacy_defaulting_report_field() {
    // Legacy report: missing origin -> 0, missing time -> 0.0, negative -> 0.
    // Checked path: unavailable in all three cases.
    assert_eq!(emission_confirm_sample(None, Some(1.0)).1, None);
    assert_eq!(emission_confirm_sample(Some(1_000), None).1, None);
    assert_eq!(emission_confirm_sample(Some(1_000), Some(-0.1)).1, None);
    assert_eq!(
        emission_confirm_sample(Some(1_000), Some(1.0)).1,
        Some(17_000)
    );
}

#[test]
fn emission_labels_report_the_confirm_side() {
    assert_eq!(cut_side("confirm_first_token_emission"), "confirm");
    assert_eq!(cut_side("confirm_earlier_emission"), "confirm");
    assert_eq!(cut_side("confirm_beyond_400ms_emission"), "confirm");
    assert_eq!(cut_side("wake_earlier_emission"), "wake");
    assert_eq!(cut_side("wake_within_400ms_emission"), "wake");
    assert_eq!(cut_side("no_trusted_boundary_no_estimate"), "none");
    assert_eq!(
        cut_side("no_trusted_boundary_no_emission_timestamp"),
        "none"
    );
    assert_eq!(
        cut_side("no_trusted_boundary_outside_candidate_window"),
        "none"
    );
}

#[test]
fn cut_side_labels_every_outcome() {
    assert_eq!(cut_side("confirm_first_token"), "confirm");
    assert_eq!(cut_side("confirm_earlier"), "confirm");
    assert_eq!(cut_side("confirm_beyond_400ms"), "confirm");
    assert_eq!(cut_side("wake_earlier"), "wake");
    assert_eq!(cut_side("wake_within_400ms"), "wake");
    assert_eq!(cut_side("fallback_occurrence_mismatch"), "wake");
    assert_eq!(cut_side("no_trusted_boundary_no_estimate"), "none");
    assert_eq!(
        cut_side("no_trusted_boundary_wake_cut_out_of_range"),
        "none"
    );
}

#[test]
fn abstaining_result_keeps_the_command_and_has_no_timed_token() {
    let strict = WakeCandidate {
        cut_start_sample: None,
        ..cand()
    };
    let out = transcription_result_at_wake(
        KeywordResult {
            keyword: "@ZEPHYR_SEND".into(),
            timestamps: Vec::new(),
            detection: None,
        },
        strict,
        0,
    );
    assert_eq!(out.text, "zephyr send");
    assert!(out.tokens.is_empty());
}

#[test]
fn refractory_is_off_by_default_and_needs_a_previous_accept() {
    assert!(!refractory_blocks(Some(100_000), 100_100, 0));
    assert!(!refractory_blocks(None, 100_100, 16_000));
}

#[test]
fn refractory_blocks_within_one_second_of_the_previous_accepted_start() {
    assert!(refractory_blocks(Some(100_000), 109_600, 16_000));
    assert!(refractory_blocks(Some(100_000), 115_999, 16_000));
    assert!(!refractory_blocks(Some(100_000), 116_000, 16_000));
}

#[test]
fn refractory_outlives_the_held_candidate_and_clear_resets_it() {
    let mut clock = CascadeClock {
        refractory_samples: 16_000,
        ..CascadeClock::default()
    };
    assert!(clock.observe_wake(100_000, 108_000, at(100_000)).is_some());
    assert!(clock.expire_if_needed(200_000, 24_000));
    assert!(clock.candidate().is_none());
    assert!(clock.observe_wake(110_000, 114_000, at(110_000)).is_none());
    assert!(clock.observe_wake(116_000, 120_000, at(116_000)).is_some());
    clock.clear();
    assert_eq!(clock.refractory_samples, 16_000);
    assert!(clock.last_accepted_start.is_none());
    assert!(clock.observe_wake(1_000, 5_000, at(1_000)).is_some());
}

#[test]
fn a_suppressed_detection_leaves_the_held_candidate_and_cut_unchanged() {
    let mut clock = CascadeClock {
        refractory_samples: 16_000,
        ..CascadeClock::default()
    };
    assert!(clock.observe_wake(100_000, 108_000, at(98_000)).is_some());
    let held = clock.candidate();
    // Different cut and start, inside the lifetime, not overlapping.
    assert!(clock.observe_wake(109_600, 115_000, at(90_000)).is_none());
    assert_eq!(clock.candidate(), held);
    assert_eq!(clock.last_accepted_start, Some(100_000));
    // An EARLIER-starting detection is also only suppressed, never applied.
    assert!(clock.observe_wake(95_000, 99_000, at(80_000)).is_none());
    assert_eq!(clock.candidate(), held);
}

#[test]
fn after_the_lifetime_the_switch_behaves_exactly_as_off() {
    let mut off = CascadeClock::default();
    let mut on = CascadeClock {
        refractory_samples: 16_000,
        ..CascadeClock::default()
    };
    for clock in [&mut off, &mut on] {
        assert!(clock.observe_wake(100_000, 108_000, at(98_000)).is_some());
    }
    // Start exactly 16_000 after the previous accepted start, no overlap.
    let (a, b) = (
        off.observe_wake(116_000, 120_000, at(115_000)),
        on.observe_wake(116_000, 120_000, at(115_000)),
    );
    assert_eq!(a, b);
    assert!(a.is_some());
    assert_eq!(off.candidate(), on.candidate());
    // A repeat of the new occurrence is debounced identically by overlap.
    assert_eq!(
        off.observe_wake(117_000, 121_000, at(116_000)),
        on.observe_wake(117_000, 121_000, at(116_000))
    );
    assert_eq!(off.candidate(), on.candidate());
}

#[test]
fn refractory_survives_an_unconfirmed_expiry_but_not_a_reset() {
    let mut clock = CascadeClock {
        refractory_samples: 16_000,
        ..CascadeClock::default()
    };
    assert!(clock.observe_wake(100_000, 108_000, at(100_000)).is_some());
    // Expiry clears only the candidate; the refractory clock is untouched.
    assert!(clock.expire_if_needed(108_000 + 24_001, 24_000));
    assert_eq!(clock.last_accepted_start, Some(100_000));
    assert!(clock.observe_wake(112_000, 116_000, at(112_000)).is_none());
    // reset_stream / invalidate_cascade call clear(): a new stream restarts
    // the sample clock, so the old refractory must not outlive it.
    clock.clear();
    assert!(clock.observe_wake(112_000, 116_000, at(112_000)).is_some());
}

#[test]
fn default_clock_keeps_overlap_only_debounce() {
    let mut clock = CascadeClock::default();
    assert!(clock.observe_wake(100_000, 108_000, at(100_000)).is_some());
    assert!(clock.observe_wake(104_000, 112_000, at(104_000)).is_none());
    assert!(clock.observe_wake(109_600, 115_000, at(109_600)).is_some());
}

#[test]
fn start_proximity_variant_is_separate_and_needs_a_held_cand() {
    let current = wake(100_000, 108_000);
    assert!(wake_is_duplicate(current, wake(104_000, 112_000), 0));
    assert!(!wake_is_duplicate(current, wake(109_600, 115_000), 0));
    assert!(wake_is_duplicate(current, wake(109_600, 115_000), 16_000));
    assert!(!wake_is_duplicate(current, wake(116_000, 120_000), 16_000));
}

#[test]
fn confirm_aligned_is_unchanged() {
    assert_eq!(
        resolve_cut(KwsCutSource::ConfirmAligned, 50_000, 60_000),
        (60_000, "confirm_aligned")
    );
}
