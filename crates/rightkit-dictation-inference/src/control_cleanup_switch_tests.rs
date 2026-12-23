//! The confirmed-control cleanup with each experiment switch: straddle tolerance and alignment.

use super::*;

fn token(text: &str, start: f32, end: f32) -> TimedToken {
    TimedToken {
        text: text.to_string(),
        start,
        end,
    }
}

fn result(text: &str) -> TranscriptionResult {
    TranscriptionResult {
        text: text.to_string(),
        tokens: Vec::new(),
    }
}

#[test]
fn f6_f7_tolerance_decides_which_straddling_word_snaps() {
    // Word starts 0.12 s before the boundary and runs past it.
    let near = [token(" hello", 0.0, 0.5), token(" Zachary", 35.30, 36.02)];
    assert_eq!(snap_boundary_to_straddling_word(&near, 35.42, 0.16), 35.30);
    assert_eq!(snap_boundary_to_straddling_word(&near, 35.42, 0.24), 35.30);
    assert_eq!(snap_boundary_to_straddling_word(&near, 35.42, 0.08), 35.42);
    // Word starts 0.22 s before the boundary: only 0.24 snaps.
    let far = [token(" hello", 0.0, 0.5), token(" Zachary", 35.20, 36.02)];
    assert_eq!(snap_boundary_to_straddling_word(&far, 35.42, 0.16), 35.42);
    assert_eq!(snap_boundary_to_straddling_word(&far, 35.42, 0.24), 35.20);
    assert_eq!(snap_boundary_to_straddling_word(&far, 35.42, 0.08), 35.42);
}

fn run(text: &str, switches: &CutResolverSwitches, accepted: bool) -> (CleanupResult, usize) {
    let audio = vec![0.0f32; 20 * 16_000];
    let mut calls = 0usize;
    let cleanup = cleanup_confirmed_control_with_switches(
        result(text),
        &audio,
        ControlIntent::Send,
        10 * 16_000,
        |_, _, _, _| {
            calls += 1;
            Ok(Alignment {
                boundary_sec: 0.5,
                accepted,
                method: "test",
                score: 0.0,
                joint_calls: 0,
            })
        },
        false,
        switches,
    );
    (cleanup, calls)
}

#[test]
fn f5_alignment_off_returns_the_text_strip_without_aligning() {
    let off = CutResolverSwitches {
        cleanup_first_alignment: false,
        ..CutResolverSwitches::default()
    };
    let (cleanup, calls) = run("hello world", &off, true);
    assert_eq!(calls, 0);
    assert_eq!(cleanup.method, "alignment_disabled");
    assert_eq!(cleanup.transcript.text, "hello world");

    let (cleanup, calls) = run("hello world", &CutResolverSwitches::default(), false);
    assert_eq!(calls, 1);
    assert_eq!(cleanup.method, "alignment_rejected");
}

#[test]
fn f4_text_strip_off_leaves_a_trailing_zephyr_alone() {
    let off = CutResolverSwitches {
        residue_strip: false,
        ..CutResolverSwitches::default()
    };
    // A bare wake word is not a literal command: the text strip leaves it, on or off.
    for switches in [&CutResolverSwitches::default(), &off] {
        let (cleanup, calls) = run("hello world zephyr", switches, false);
        assert_eq!(calls, 1);
        assert_eq!(cleanup.method, "alignment_rejected");
        assert_eq!(cleanup.transcript.text, "hello world zephyr");
    }

    let (cleanup, calls) = run(
        "hello world zephyr send",
        &CutResolverSwitches::default(),
        false,
    );
    assert_eq!(calls, 0);
    assert_eq!(cleanup.method, "text_strip");
    assert_eq!(cleanup.transcript.text, "hello world");

    let (cleanup, calls) = run("hello world zephyr send", &off, false);
    assert_eq!(calls, 1);
    assert_eq!(cleanup.method, "alignment_rejected");
    assert_eq!(cleanup.transcript.text, "hello world zephyr send");
}
