//! Rules for combining raw OS readings into the report the routing decision reads.
//! Pure functions only: no OS call is made here.

use std::time::Duration;

use rightkit_presence::activity::{
    report_from, RawSignals, RoutePresence, Signal, TYPING_WINDOW_SECS,
};

const NOW: i64 = 1_800_000_000;

fn window() -> Duration {
    Duration::from_secs(TYPING_WINDOW_SECS)
}

fn quiet(idle: Option<Duration>) -> RawSignals {
    RawSignals {
        idle,
        screen_locked: Signal::No,
        fullscreen: Signal::No,
        do_not_disturb: Signal::No,
        in_meeting: Signal::No,
    }
}

#[test]
fn recent_input_is_typing_and_fixes_the_last_input_time() {
    let report = report_from(NOW, &quiet(Some(Duration::from_secs(3))), window());
    assert_eq!(report.typing_now, Signal::Yes);
    assert_eq!(report.idle_secs, Some(3));
    assert_eq!(report.last_input_at, Some(NOW - 3));
    assert_eq!(report.presence, RoutePresence::Available);
}

#[test]
fn typing_window_edge_is_inclusive_and_one_second_past_it_is_not_typing() {
    let at_edge = report_from(NOW, &quiet(Some(window())), window());
    assert_eq!(at_edge.typing_now, Signal::Yes);

    let past = report_from(
        NOW,
        &quiet(Some(window() + Duration::from_secs(1))),
        window(),
    );
    assert_eq!(past.typing_now, Signal::No);
}

#[test]
fn unknown_idle_time_is_unknown_not_typing_and_not_a_guessed_time() {
    let report = report_from(NOW, &quiet(None), window());
    assert_eq!(report.typing_now, Signal::Unknown);
    assert_eq!(report.last_input_at, None);
    assert_eq!(report.idle_secs, None);
}

#[test]
fn idle_seconds_are_whole_seconds_rounded_down() {
    let report = report_from(NOW, &quiet(Some(Duration::from_millis(7_900))), window());
    assert_eq!(report.idle_secs, Some(7));
}

#[test]
fn locked_screen_beats_every_other_state() {
    let raw = RawSignals {
        idle: Some(Duration::from_secs(1)),
        screen_locked: Signal::Yes,
        fullscreen: Signal::Yes,
        do_not_disturb: Signal::Yes,
        in_meeting: Signal::Yes,
    };
    assert_eq!(
        report_from(NOW, &raw, window()).presence,
        RoutePresence::Locked
    );
}

#[test]
fn do_not_disturb_beats_meeting_and_fullscreen() {
    let raw = RawSignals {
        fullscreen: Signal::Yes,
        do_not_disturb: Signal::Yes,
        in_meeting: Signal::Yes,
        ..quiet(None)
    };
    assert_eq!(
        report_from(NOW, &raw, window()).presence,
        RoutePresence::DoNotDisturb
    );
}

#[test]
fn meeting_beats_fullscreen() {
    let raw = RawSignals {
        fullscreen: Signal::Yes,
        in_meeting: Signal::Yes,
        ..quiet(None)
    };
    assert_eq!(
        report_from(NOW, &raw, window()).presence,
        RoutePresence::InMeeting
    );
}

#[test]
fn fullscreen_alone_is_fullscreen() {
    let raw = RawSignals {
        fullscreen: Signal::Yes,
        ..quiet(None)
    };
    assert_eq!(
        report_from(NOW, &raw, window()).presence,
        RoutePresence::Fullscreen
    );
}

#[test]
fn unknown_signals_never_block_alerts() {
    let all_unknown = RawSignals::UNKNOWN;
    let report = report_from(NOW, &all_unknown, window());
    assert_eq!(report.presence, RoutePresence::Available);

    let meeting_only = RawSignals {
        in_meeting: Signal::Yes,
        ..RawSignals::UNKNOWN
    };
    assert_eq!(
        report_from(NOW, &meeting_only, window()).presence,
        RoutePresence::InMeeting
    );
}

#[test]
fn the_report_keeps_unknown_facts_so_the_host_can_tell_them_apart_from_no() {
    let report = report_from(NOW, &RawSignals::UNKNOWN, window());
    assert_eq!(report.screen_locked, Signal::Unknown);
    assert_eq!(report.do_not_disturb, Signal::Unknown);
    assert_eq!(report.in_meeting, Signal::Unknown);
    assert_eq!(report.fullscreen, Signal::Unknown);
}

#[test]
fn report_serialises_with_the_camel_case_names_the_host_matches() {
    let raw = RawSignals {
        idle: Some(Duration::from_secs(1)),
        in_meeting: Signal::Yes,
        ..quiet(None)
    };
    let json = serde_json::to_value(report_from(NOW, &raw, window())).unwrap();
    assert_eq!(json["presence"], "inMeeting");
    assert_eq!(json["typingNow"], "yes");
    assert_eq!(json["lastInputAt"], NOW - 1);
    assert_eq!(json["idleSecs"], 1);
}

#[test]
fn route_presence_wire_names_match_the_attention_crate() {
    // rightkit_agent_engine_attention::inbox::PresenceState uses these exact camelCase names.
    let names = [
        (RoutePresence::Available, "available"),
        (RoutePresence::InMeeting, "inMeeting"),
        (RoutePresence::Fullscreen, "fullscreen"),
        (RoutePresence::DoNotDisturb, "doNotDisturb"),
        (RoutePresence::Locked, "locked"),
    ];
    for (variant, wire) in names {
        assert_eq!(
            serde_json::to_string(&variant).unwrap(),
            format!("\"{wire}\"")
        );
        let back: RoutePresence = serde_json::from_str(&format!("\"{wire}\"")).unwrap();
        assert_eq!(back, variant);
    }
}

#[test]
fn an_unknown_route_presence_name_is_refused_not_mapped_to_available() {
    assert!(serde_json::from_str::<RoutePresence>("\"Available\"").is_err());
    assert!(serde_json::from_str::<RoutePresence>("\"busy\"").is_err());
}
