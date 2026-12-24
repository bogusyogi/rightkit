use std::collections::BTreeMap;

use rightkit_captions::placement::prefers_upper_band;
use rightkit_captions::sets::{CaptionSet, SetCue};
use rightkit_captions::track::{resolve_corrections, CaptionTrackFull, TrackBuilder};
use rightkit_captions::{config_for_preset, validate_style_id, TimedWord};
use rightkit_timeline::model::{CaptionCorrection, TextPosition};
use rightkit_timeline::{Fps, Preset};

fn word(text: &str, start: u64, end: u64) -> TimedWord {
    let mut word = TimedWord::new(text, start, end);
    word.source_ms = Some((start, end));
    word
}

/// The same source span placed twice, four seconds apart.
fn repeated() -> CaptionTrackFull {
    let mut builder = TrackBuilder::new(config_for_preset(Preset::YouTube));
    let first = [word("hello", 0, 400), word("there.", 450, 900)];
    let mut second = first.clone();
    for w in &mut second {
        w.start_ms += 4_000;
        w.end_ms += 4_000;
    }
    builder.push_occurrence(&first, "en", "source-a");
    builder.push_occurrence(&second, "en", "source-a");
    builder.finish()
}

fn correction(text: &str) -> CaptionCorrection {
    CaptionCorrection {
        text: text.into(),
        start_frame: 30,
        frames: 15,
        position: TextPosition { x: 500, y: 880 },
    }
}

#[test]
fn repeated_placements_get_their_own_cue_ids() {
    let track = repeated();
    assert_eq!(track.cues.len(), 2);
    assert_eq!(track.ids[1], format!("{}-2", track.ids[0]));
    assert_eq!(track.cues[1].first_word, 2);
}

#[test]
fn a_corrected_cue_leaves_the_burn_track_and_unmatched_keys_are_reported() {
    let track = repeated();
    let stored = BTreeMap::from([
        (track.ids[0].clone(), correction("HELLO")),
        ("cue-gone".to_string(), correction("lost")),
    ]);
    let resolved = resolve_corrections(&stored, &track.ids);
    assert_eq!(resolved.stale, ["cue-gone"]);
    let burn = track.without_corrected(&resolved);
    assert_eq!(burn.cues.len(), 1);
    assert_eq!((burn.cues[0].first_word, burn.cues[0].last_word), (0, 1));
    assert_eq!(burn.words.len(), 2);
    assert_eq!(burn.words[0].start_ms, 4_000);
}

#[test]
fn a_correction_replaces_text_and_timing_after_the_opening_card() {
    let mut track = repeated();
    let stored = BTreeMap::from([(track.ids[0].clone(), correction("HELLO"))]);
    let resolved = resolve_corrections(&stored, &track.ids);
    track.apply_corrections(&resolved, Fps::new(30, 1).unwrap(), 30);
    assert_eq!(track.cues[0].lines, ["HELLO"]);
    assert_eq!(
        (track.cues[0].start_ms, track.cues[0].end_ms),
        (2_000, 2_500)
    );
    assert_eq!(track.cues[1].start_ms, 4_000);
}

#[test]
fn caption_sets_refuse_overlaps_and_path_shaped_languages() {
    let cue = |start_ms, end_ms| SetCue {
        start_ms,
        end_ms,
        lines: vec!["line".into()],
    };
    let mut set = CaptionSet {
        language: "en-GB".into(),
        cues: vec![cue(0, 1_000), cue(1_000, 2_000)],
    };
    assert!(set.validate().is_ok());
    set.cues[1].start_ms = 999;
    assert!(set.validate().is_err());
    set.cues.clear();
    set.language = "../en".into();
    assert!(set.validate().is_err());
}

#[test]
fn style_ids_cannot_leave_their_folder() {
    assert!(validate_style_id("my-style-2").is_ok());
    for id in ["", "../x", "a/b", "Upper"] {
        assert!(validate_style_id(id).is_err(), "{id}");
    }
}

#[test]
fn captions_move_up_only_for_lower_text_and_a_clearer_upper_band() {
    assert!(prefers_upper_band([1.0, 2.0], [0, 1]));
    assert!(!prefers_upper_band([1.0, 2.0], [1, 1]));
    assert!(!prefers_upper_band([1.7, 2.0], [0, 1]));
}
