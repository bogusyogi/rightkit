//! Parakeet detokenization against the shared golden case file (model-free).
//! The real-audio and real-model gates of this suite are not carried in this crate.

use rightkit_asr::longform;
use rightkit_asr::parakeet_core::{assemble_pieces, DetokPolicy};
use std::path::Path;

#[test]
fn canonical_detok_fixture_file_contract() {
    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        pieces: Vec<String>,
        expected: String,
    }
    let raw = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/detok_cases.json"),
    )
    .unwrap();
    let cases: Vec<Case> = serde_json::from_str(&raw).unwrap();
    assert!(cases.len() >= 5, "fixture must carry the detok golden cases");
    for c in cases {
        let got = assemble_pieces(&c.pieces, DetokPolicy::canonical_rust());
        assert_eq!(got.text, c.expected, "case={}", c.name);
    }
    // iOS legacy mode must not secretly add the digit-boundary repair.
    assert_eq!(
        assemble_pieces(["\u{2581}at", "6", "0"], DetokPolicy::sentencepiece_only(false)).text,
        "at60"
    );
    assert_eq!(
        assemble_pieces(["\u{2581}at", "6", "0"], DetokPolicy::canonical_rust()).text,
        "at 60"
    );
}

#[test]
fn subtitle_exports_follow_the_cue_rules() {
    use rightkit_asr::parakeet_core::TimedToken;
    let t = |s: &str, a: f32, b: f32| TimedToken { text: s.into(), start: a, end: b };
    let pieces = vec![
        t(" Hello", 0.0, 0.4),
        t(",", 0.4, 0.4),
        t(" world", 0.5, 0.9),
        t(".", 0.9, 0.9),
        t(" Then", 3.5, 3.8), // > 1 s gap closes the cue
        t(" more", 3.9, 4.2),
    ];
    let ex = longform::timed_exports(&pieces);
    let srt = ex.srt.unwrap();
    assert!(srt.starts_with("1\n00:00:00,000 --> 00:00:"), "{srt}");
    assert!(srt.contains("Hello, world."), "{srt}");
    assert!(srt.contains("2\n00:00:03,500 --> 00:00:04,200\nThen more"), "{srt}");
    let vtt = ex.vtt.unwrap();
    assert!(vtt.starts_with("WEBVTT\n\n00:00:00.000 --> "), "{vtt}");
    let json: serde_json::Value = serde_json::from_str(&ex.json.unwrap()).unwrap();
    assert_eq!(json["words"].as_array().unwrap().len(), 4);
    assert_eq!(json["segments"].as_array().unwrap().len(), 2);
    assert!(longform::timed_exports(&[]).srt.is_none());
}
