use super::*;

/// Words with their starts. The wake time is 10 s; the endings and offsets are ones recognition gave in the field.
fn cut(words: &[(&str, f32)], intent: ControlIntent) -> (String, &'static str) {
    let tokens: Vec<TimedToken> = words
        .iter()
        .enumerate()
        .map(|(index, (text, offset))| TimedToken {
            text: format!("{}{text}", if index == 0 { "" } else { " " }),
            start: 10.0 + offset,
            end: 10.0 + offset + 0.1,
        })
        .collect();
    let text = tokens.iter().map(|token| token.text.as_str()).collect();
    let cut = cut_confirmed_command(TranscriptionResult { text, tokens }, intent, 160_000);
    (cut.transcript.text, cut.method)
}

#[test]
fn misheard_commands_go_and_the_dictation_stays() {
    use ControlIntent::{Send, Stop};
    for (heard, intent) in [
        (&[("Jefferson.", -0.3)][..], Send),
        (&[("Zephyrs", -0.3), ("and.", 0.2)][..], Send),
        (&[("Saffer", -0.26), ("send.", 0.3)][..], Send),
        (&[("Zeppelstop.", -0.2)][..], Stop),
        (
            &[
                ("Is", -0.44),
                ("that", -0.12),
                ("for", 0.2),
                ("send?", 0.36),
            ][..],
            Send,
        ),
        (
            &[
                ("Is", -0.44),
                ("that", -0.12),
                ("first", 0.12),
                ("stop?", 0.44),
            ][..],
            Stop,
        ),
    ] {
        let mut words = vec![("please", -1.6), ("fix", -1.2), ("it.", -0.9)];
        words.extend_from_slice(heard);
        assert_eq!(cut(&words, intent).0, "please fix it.", "{heard:?}");
    }
}

#[test]
fn a_wake_time_that_is_too_early_does_not_take_a_dictated_word() {
    let words = [
        ("two", -0.84),
        ("questions", -0.36),
        ("Cyphers", 0.4),
        ("send.", 0.9),
    ];
    assert_eq!(
        cut(&words, ControlIntent::Send),
        ("two questions".into(), "sound_and_time")
    );
}

#[test]
fn an_ending_that_sounds_like_nothing_is_cut_at_the_wake_time() {
    let words = [
        ("run", -1.8),
        ("tests", -1.2),
        ("instead", -0.4),
        ("of", 0.16),
        ("fan.", 0.48),
    ];
    assert_eq!(cut(&words, ControlIntent::Send).0, "run tests");
}

#[test]
fn a_command_that_was_not_transcribed_costs_nothing() {
    let words = [("that", -3.5), ("is", -3.3), ("everything.", -3.2)];
    let (text, method) = cut(&words, ControlIntent::Stop);
    assert_eq!(
        (text.as_str(), method),
        ("that is everything.", "not_transcribed")
    );
}

#[test]
fn unusable_times_leave_the_text_alone() {
    let spoken = || TranscriptionResult {
        text: "keep this Jefferson".into(),
        tokens: vec![TimedToken {
            text: "keep".into(),
            start: f32::NAN,
            end: 1.0,
        }],
    };
    for (full, wake) in [
        (spoken(), 160_000),
        (spoken(), 0),
        (
            TranscriptionResult {
                tokens: Vec::new(),
                ..spoken()
            },
            160_000,
        ),
    ] {
        let cut = cut_confirmed_command(full, ControlIntent::Send, wake);
        assert_eq!(cut.transcript.text, "keep this Jefferson");
        assert!(!cut.resolved());
    }
}

#[test]
fn many_words_after_a_wrong_wake_time_are_kept() {
    let words = [
        ("one", -0.3),
        ("two", 0.1),
        ("four", 0.5),
        ("five", 0.9),
        ("eight", 1.3),
        ("nine", 1.7),
        ("ten", 2.1),
    ];
    let (text, method) = cut(&words, ControlIntent::Send);
    assert_eq!((text.split(' ').count(), method), (7, "too_many_words"));
}
