use super::*;
use std::cell::RefCell;

#[test]
fn standard_pace_and_a_beat_kept_elsewhere_is_not_read() {
    let options = LivenessOptions::standard(Duration::from_secs(10));
    assert_eq!(
        (
            options.every,
            options.stalled,
            options.repeat,
            options.beat_stale
        ),
        (
            Duration::from_secs(5),
            Duration::from_secs(15),
            Duration::from_secs(60),
            Duration::from_secs(10)
        )
    );
    let elsewhere = std::cell::Cell::new(true);
    let mut beat = beat_unless(|| elsewhere.get(), || Some(7));
    assert_eq!(beat(), None);
    elsewhere.set(false);
    assert_eq!(beat(), Some(Some(7)));
}

#[test]
fn a_stall_is_reported_once_and_then_recovered() {
    let options = LivenessOptions {
        every: Duration::from_secs(5),
        stalled: Duration::from_secs(15),
        repeat: Duration::from_secs(60),
        beat_stale: Duration::from_secs(10),
    };
    let seen = RefCell::new(Vec::new());
    let note = |event: Liveness| {
        seen.borrow_mut().push(match event {
            Liveness::Stalled { ms } => ms,
            Liveness::Recovered { ms } => ms + 1,
            Liveness::BeatStale { age_ms } => age_ms + 2,
            Liveness::BeatRecovered => 3,
        });
    };
    let mut state = State::default();
    state.main_thread(&options, 20_000, &note);
    state.main_thread(&options, 30_000, &note);
    state.main_thread(&options, 100, &note);
    state.beat(&options, Some(11_000), &note);
    state.beat(&options, Some(12_000), &note);
    state.beat(&options, None, &note);
    assert_eq!(*seen.borrow(), [20_000, 20_001, 11_002, 3]);
}
