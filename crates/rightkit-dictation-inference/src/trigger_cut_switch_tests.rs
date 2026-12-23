//! The cut resolver with each experiment switch: the seam search, the preroll bound and the
//! residue strip.

use super::*;

/// 3 s at 16 kHz: loud 0..1.0 s, a 500 ms quiet gap 1.0..1.5 s, loud after.
fn gap_audio() -> Vec<f32> {
    let mut samples = Vec::with_capacity(48_000);
    for i in 0..48_000usize {
        let quiet = (16_000..24_000).contains(&i);
        let amp = if quiet { 0.001 } else { 0.3 };
        samples.push(if i % 2 == 0 { amp } else { -amp });
    }
    samples
}

#[test]
fn default_finds_seam_in_the_gap() {
    let samples = gap_audio();
    match resolve_trigger_audio_cut_with_switches(
        Some(26_000),
        None,
        Some(0),
        &samples,
        &CutResolverSwitches::default(),
    ) {
        TriggerAudioCut::Cut {
            cut_at,
            cut_source,
            seam_rms,
            ..
        } => {
            assert_eq!(cut_source, "static15_seam");
            assert!((16_000..24_000).contains(&cut_at));
            assert!(seam_rms.is_some());
        }
        other => panic!("expected seam cut, got {other:?}"),
    }
}

#[test]
fn f1_seam_search_off_cuts_at_the_onset() {
    let samples = gap_audio();
    let switches = CutResolverSwitches {
        seam_search: false,
        ..CutResolverSwitches::default()
    };
    assert_eq!(
        resolve_trigger_audio_cut_with_switches(Some(26_000), None, Some(0), &samples, &switches),
        TriggerAudioCut::Cut {
            onset_sample: 26_000,
            cut_at: 26_000,
            cut_source: KWS_ONSET_CUT_SOURCE,
            seam_rms: None,
            noise_floor_rms: None,
        }
    );
}

#[test]
fn f2_f3_preroll_moves_only_the_plausibility_bound() {
    let samples = gap_audio();
    // floor 32000: bound is onset + preroll + 500.
    // 150 ms: 26000+2400+500 < 32000 -> implausible.
    // 250 ms (default): 26000+4000+500 < 32000 -> implausible.
    // 400 ms: 26000+6400+500 >= 32000 -> plausible, but no speech precedes.
    let reason = |preroll_samples: usize| {
        let switches = CutResolverSwitches {
            preroll_samples,
            ..CutResolverSwitches::default()
        };
        match resolve_trigger_audio_cut_with_switches(
            Some(26_000),
            None,
            Some(32_000),
            &samples,
            &switches,
        ) {
            TriggerAudioCut::FullBuffer { reason } => reason,
            other => panic!("expected full buffer, got {other:?}"),
        }
    };
    assert_eq!(reason(2_400), "implausible");
    assert_eq!(reason(4_000), "implausible");
    assert_eq!(reason(6_400), "no_precommand_speech");
}

#[test]
fn f4_residue_strip_off_returns_text_unchanged() {
    let off = CutResolverSwitches {
        residue_strip: false,
        ..CutResolverSwitches::default()
    };
    assert_eq!(
        strip_control_residue("hello world zep", true, ControlIntent::Send, &off),
        "hello world zep"
    );
    let on = CutResolverSwitches::default();
    assert_eq!(
        strip_control_residue("hello world zep", true, ControlIntent::Send, &on),
        "hello world"
    );
}
