//! Canonical detokenization cases (mandatory fillers, digit joins): token sequences that an
//! end-to-end run cannot feed one by one.
use rightkit_asr::parakeet_core::{
    assemble_pieces, assemble_timed_pieces, strip_mandatory_fillers_text,
    strip_mandatory_fillers_text_for, DecodedPiece, DetokPolicy,
};

/// Name, vocabulary pieces, expected text.
const CASES: &[(&str, &[&str], &str)] = &[
    ("thirteen", &["▁", "1", "3"], "13"),
    ("ten", &["▁", "1", "0"], "10"),
    ("ninety", &["▁", "9", "0"], "90"),
    ("decimal_13_2", &["▁", "1", "3", ".", "2"], "13.2"),
    ("decimal_then_group", &["▁", "3", ".", "8", "▁2", "7"], "3.8 27"),
    ("word_then_number", &["▁at", "6", "0"], "at 60"),
    ("uppercase_identifier", &["▁A", "4"], "A4"),
    ("article_then_number", &["▁a", "2", "4"], "a 24"),
    ("currency", &["$", "1", "0", "0"], "$100"),
    ("year_after_word", &["▁In", "2", "0", "2", "1"], "In 2021"),
    ("special_token_skip", &["<pad>", "▁hello"], "hello"),
    ("unk_kept", &["▁the", "▁<unk>"], "the <unk>"),
];

#[test]
fn canonical_detok_fixture_contract() {
    for (name, pieces, expected) in CASES {
        let got = assemble_pieces(*pieces, DetokPolicy::canonical_rust());
        assert_eq!(got.text, *expected, "case={name}");
    }
}

#[test]
fn timed_detok_preserves_timing_and_applies_display_spacing() {
    let pieces = vec![
        DecodedPiece {
            token_id: 10,
            piece: "▁at".into(),
            start: 0.0,
            end: 0.2,
        },
        DecodedPiece {
            token_id: 6,
            piece: "6".into(),
            start: 0.2,
            end: 0.3,
        },
        DecodedPiece {
            token_id: 0,
            piece: "0".into(),
            start: 0.3,
            end: 0.4,
        },
    ];
    let got = assemble_timed_pieces(&pieces, DetokPolicy::canonical_rust());
    assert_eq!(got.text, "at 60");
    assert_eq!(got.tokens.len(), 3);
    assert_eq!(got.tokens[1].text, " 6");
    assert_eq!(got.tokens[1].start, 0.2);
    assert_eq!(got.tokens[2].end, 0.4);
}

#[test]
fn ios_legacy_mode_does_not_secretly_add_at60_repair() {
    let got = assemble_pieces(["▁at", "6", "0"], DetokPolicy::sentencepiece_only(false));
    assert_eq!(got.text, "at60");
}

#[test]
fn um_is_a_word_unless_the_speech_is_known_to_be_english() {
    let pieces: Vec<DecodedPiece> = ["\u{2581}uh", "\u{2581}um", "\u{2581}fünf", "\u{2581}Um", "."]
        .iter()
        .enumerate()
        .map(|(i, piece)| DecodedPiece {
            token_id: i,
            piece: (*piece).into(),
            start: i as f32,
            end: i as f32 + 1.0,
        })
        .collect();
    let timed = assemble_timed_pieces(&pieces, DetokPolicy::canonical_rust());
    assert_eq!(timed.text, "um fünf Um.");

    assert_eq!(strip_mandatory_fillers_text("uh um homem"), "um homem");
    assert_eq!(strip_mandatory_fillers_text_for("Uh, um, hello", false), "um, hello");
    assert_eq!(strip_mandatory_fillers_text_for("Uh, um, hello", true), "hello");
}
