//! Rules for fullscreen and meeting detection over window observations, the preference gates,
//! and the layering of manual and automatic Do-Not-Disturb. Pure data in, no OS call.

use rightkit_presence::presence::{
    detect, reconcile, AutoPrefs, AutoState, Environment, PresenceDnd, Rect, WindowObservation,
    OBSERVATION_HOLD,
};

const MONITOR: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 1000.0,
    height: 800.0,
};

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn win(owner: &str, title: &str, bounds: Rect) -> WindowObservation {
    WindowObservation {
        owner: owner.into(),
        title: title.into(),
        layer: 0,
        bounds: Some(bounds),
    }
}

fn full(owner: &str, title: &str) -> WindowObservation {
    win(owner, title, rect(0.0, 0.0, 1000.0, 800.0))
}

fn no_detection() -> Environment {
    Environment::default()
}

// ---- fullscreen -------------------------------------------------------------------------------

#[test]
fn a_window_covering_the_monitor_is_fullscreen() {
    let env = detect(MONITOR, &[full("Safari", "Start Page")], "Pulse");
    assert!(env.fullscreen_on_main_monitor);
    assert!(!env.meeting_or_share_active);
}

#[test]
fn a_window_covering_just_under_97_percent_of_the_monitor_is_not_fullscreen() {
    // 95 % of the height: below the 97 % threshold.
    let env = detect(
        MONITOR,
        &[win("Safari", "Page", rect(0.0, 0.0, 1000.0, 760.0))],
        "Pulse",
    );
    assert_eq!(env, no_detection());
}

#[test]
fn a_window_covering_more_than_97_percent_of_the_monitor_is_fullscreen() {
    // 97.5 % of the height.
    let env = detect(
        MONITOR,
        &[win("Safari", "Page", rect(0.0, 0.0, 1000.0, 780.0))],
        "Pulse",
    );
    assert!(env.fullscreen_on_main_monitor);
}

#[test]
fn only_the_part_of_a_window_on_the_monitor_counts() {
    // Sits 800 pt to the right of the monitor: no overlap at all.
    let env = detect(
        MONITOR,
        &[win("Safari", "Page", rect(1000.0, 0.0, 1000.0, 800.0))],
        "Pulse",
    );
    assert_eq!(env, no_detection());
}

#[test]
fn windows_on_a_non_zero_layer_are_ignored() {
    let mut menu = full("Safari", "Overlay");
    menu.layer = 25;
    assert_eq!(detect(MONITOR, &[menu], "Pulse"), no_detection());
}

#[test]
fn malformed_windows_without_bounds_are_skipped() {
    let mut w = full("Safari", "Page");
    w.bounds = None;
    assert_eq!(detect(MONITOR, &[w], "Pulse"), no_detection());
}

#[test]
fn the_desktop_chrome_owners_are_never_taken_for_fullscreen() {
    for owner in ["Dock", "dock", "Window Server", ""] {
        let env = detect(MONITOR, &[full(owner, "")], "Pulse");
        assert_eq!(env, no_detection(), "owner {owner:?} must be ignored");
    }
}

#[test]
fn the_app_own_windows_are_ignored_by_owner_and_by_title_case_insensitively() {
    assert_eq!(
        detect(MONITOR, &[full("PULSE", "")], "Pulse"),
        no_detection(),
        "own owner, any case"
    );
    assert_eq!(
        detect(MONITOR, &[full("Zoom", "pulse review")], "Pulse"),
        no_detection(),
        "own name in the title"
    );
}

#[test]
fn an_empty_own_name_ignores_nothing_but_the_chrome() {
    let env = detect(MONITOR, &[full("Safari", "Page")], "");
    assert!(env.fullscreen_on_main_monitor);
}

#[test]
fn a_zero_sized_monitor_detects_nothing() {
    let degenerate = rect(0.0, 0.0, 0.0, 0.0);
    assert_eq!(
        detect(degenerate, &[full("Zoom", "Zoom Meeting")], "Pulse"),
        no_detection()
    );
}

// ---- meetings and shares ----------------------------------------------------------------------

#[test]
fn a_large_meeting_app_window_is_a_meeting() {
    let env = detect(
        MONITOR,
        &[win("zoom.us", "Zoom Meeting", rect(0.0, 0.0, 500.0, 400.0))],
        "Pulse",
    );
    assert!(env.meeting_or_share_active);
    assert!(!env.fullscreen_on_main_monitor);
}

#[test]
fn a_tiny_meeting_window_below_18_percent_is_not_a_meeting() {
    // 100 x 100 on an 800 000 pt monitor is 1.25 %.
    let env = detect(
        MONITOR,
        &[win("Zoom", "Zoom Meeting", rect(0.0, 0.0, 100.0, 100.0))],
        "Pulse",
    );
    assert_eq!(env, no_detection());
}

#[test]
fn a_browser_tab_titled_as_a_meet_call_is_a_meeting_when_large() {
    let env = detect(
        MONITOR,
        &[win(
            "Google Chrome",
            "Weekly sync - Google Meet",
            rect(0.0, 0.0, 600.0, 500.0),
        )],
        "Pulse",
    );
    assert!(env.meeting_or_share_active);
}

#[test]
fn a_screen_share_title_counts_as_a_share() {
    let env = detect(
        MONITOR,
        &[win(
            "Chrome",
            "You are presenting",
            rect(0.0, 0.0, 600.0, 500.0),
        )],
        "Pulse",
    );
    assert!(env.meeting_or_share_active);
}

#[test]
fn a_large_ordinary_window_is_not_a_meeting() {
    let env = detect(
        MONITOR,
        &[win("Notes", "Shopping list", rect(0.0, 0.0, 600.0, 500.0))],
        "Pulse",
    );
    assert_eq!(env, no_detection());
}

#[test]
fn chinese_meeting_app_names_are_recognised() {
    let env = detect(
        MONITOR,
        &[win("腾讯会议", "", rect(0.0, 0.0, 600.0, 500.0))],
        "Pulse",
    );
    assert!(env.meeting_or_share_active);
}

#[test]
fn one_qualifying_window_is_enough_even_with_other_windows_present() {
    let env = detect(
        MONITOR,
        &[
            win("Notes", "Shopping list", rect(0.0, 0.0, 100.0, 100.0)),
            win("Slack", "Huddle", rect(0.0, 0.0, 600.0, 500.0)),
        ],
        "Pulse",
    );
    assert!(env.meeting_or_share_active);
}

#[test]
fn a_chat_app_window_without_a_meeting_title_is_not_a_meeting() {
    let env = detect(
        MONITOR,
        &[
            win("Slack", "General", rect(0.0, 0.0, 600.0, 500.0)),
            win(
                "Microsoft Teams",
                "Chat | Team",
                rect(0.0, 0.0, 600.0, 500.0),
            ),
        ],
        "Pulse",
    );
    assert_eq!(env, no_detection());
}

#[test]
fn a_call_app_window_whose_title_macos_withholds_still_counts() {
    let seen = |owner: &str| {
        detect(
            MONITOR,
            &[win(owner, "", rect(0.0, 0.0, 600.0, 500.0))],
            "Pulse",
        )
        .meeting_or_share_active
    };
    assert!(seen("Microsoft Teams"));
    assert!(!seen("Slack"));
}

// ---- preference gates -------------------------------------------------------------------------

fn env_both() -> Environment {
    Environment {
        fullscreen_on_main_monitor: true,
        meeting_or_share_active: true,
    }
}

#[test]
fn with_both_preferences_off_nothing_is_applied() {
    assert_eq!(
        reconcile(AutoPrefs::default(), env_both()),
        AutoState::default()
    );
}

#[test]
fn each_preference_only_gates_its_own_automatic_state() {
    let hide_only = reconcile(
        AutoPrefs {
            auto_hide_fullscreen: true,
            auto_dnd_meetings: false,
        },
        env_both(),
    );
    assert_eq!(
        hide_only,
        AutoState {
            hidden_for_fullscreen: true,
            dnd_for_meeting: false
        }
    );

    let dnd_only = reconcile(
        AutoPrefs {
            auto_hide_fullscreen: false,
            auto_dnd_meetings: true,
        },
        env_both(),
    );
    assert_eq!(
        dnd_only,
        AutoState {
            hidden_for_fullscreen: false,
            dnd_for_meeting: true
        }
    );
}

#[test]
fn a_preference_that_is_on_follows_the_environment_and_clears_when_it_ends() {
    let on = AutoPrefs {
        auto_hide_fullscreen: true,
        auto_dnd_meetings: true,
    };
    assert_eq!(
        reconcile(on, env_both()),
        AutoState {
            hidden_for_fullscreen: true,
            dnd_for_meeting: true
        }
    );
    assert_eq!(reconcile(on, no_detection()), AutoState::default());
}

// ---- Do-Not-Disturb layering ------------------------------------------------------------------

#[test]
fn a_new_presence_controller_starts_with_nothing_on() {
    let state = PresenceDnd::new().snapshot();
    assert!(!state.manual_dnd);
    assert!(!state.auto_hidden);
    assert!(!state.auto_dnd);
    assert!(!state.effective_dnd);
    assert_eq!(state.controls_supported, cfg!(target_os = "macos"));
}

#[test]
fn effective_dnd_is_manual_or_automatic() {
    let p = PresenceDnd::new();
    p.set_manual_dnd(true);
    assert!(p.effective_dnd());

    p.set_manual_dnd(false);
    p.set_auto(AutoState {
        hidden_for_fullscreen: false,
        dnd_for_meeting: true,
    });
    assert!(
        p.effective_dnd(),
        "automatic DND alone turns effective DND on"
    );
}

#[test]
fn turning_manual_dnd_off_does_not_clear_a_meeting_dnd() {
    let p = PresenceDnd::new();
    p.set_auto(AutoState {
        hidden_for_fullscreen: false,
        dnd_for_meeting: true,
    });
    p.set_manual_dnd(true);
    p.set_manual_dnd(false);
    let s = p.snapshot();
    assert!(s.auto_dnd);
    assert!(s.effective_dnd);
    assert!(!s.manual_dnd);
}

#[test]
fn set_auto_reports_exactly_which_automatic_flag_flipped() {
    let p = PresenceDnd::new();
    let on_dnd = AutoState {
        hidden_for_fullscreen: false,
        dnd_for_meeting: true,
    };
    assert_eq!(p.set_auto(on_dnd), (false, true));
    assert_eq!(p.set_auto(on_dnd), (false, false), "no change, no report");

    let hide = AutoState {
        hidden_for_fullscreen: true,
        dnd_for_meeting: true,
    };
    assert_eq!(p.set_auto(hide), (true, false));
    assert!(p.snapshot().auto_hidden);
}

#[test]
fn preferences_round_trip_through_the_controller() {
    let p = PresenceDnd::new();
    let prefs = AutoPrefs {
        auto_hide_fullscreen: true,
        auto_dnd_meetings: false,
    };
    p.set_prefs(prefs);
    assert_eq!(p.prefs(), prefs);
}

#[test]
fn an_injected_observation_is_held_against_live_polling() {
    let p = PresenceDnd::new();
    let injected = AutoState {
        hidden_for_fullscreen: false,
        dnd_for_meeting: true,
    };
    assert_eq!(p.apply_observation(injected), (false, true));

    // A live sample that disagrees is not applied while the hold lasts.
    assert_eq!(p.apply_live(AutoState::default()), None);
    assert!(p.snapshot().auto_dnd, "the injected state stays");
}

#[test]
fn live_samples_apply_when_no_observation_is_held() {
    let p = PresenceDnd::new();
    let live = AutoState {
        hidden_for_fullscreen: true,
        dnd_for_meeting: false,
    };
    assert_eq!(p.apply_live(live), Some((true, false)));
    assert!(p.snapshot().auto_hidden);
}

#[test]
fn the_observation_hold_is_thirty_seconds() {
    assert_eq!(OBSERVATION_HOLD.as_secs(), 30);
}

// ---- wire shapes ------------------------------------------------------------------------------

#[test]
fn a_window_record_without_optional_fields_still_parses_and_a_missing_bounds_is_none() {
    let w: WindowObservation = serde_json::from_str(r#"{"owner":"Zoom"}"#).unwrap();
    assert_eq!(w.owner, "Zoom");
    assert_eq!(w.title, "");
    assert_eq!(w.layer, 0);
    assert_eq!(w.bounds, None);
}

#[test]
fn auto_prefs_default_every_missing_flag_to_off() {
    let p: AutoPrefs = serde_json::from_str("{}").unwrap();
    assert_eq!(p, AutoPrefs::default());
}

#[test]
fn presence_state_serialises_with_camel_case_keys() {
    let json = serde_json::to_value(PresenceDnd::new().snapshot()).unwrap();
    for key in [
        "manualDnd",
        "autoHidden",
        "autoDnd",
        "effectiveDnd",
        "controlsSupported",
    ] {
        assert!(json.get(key).is_some(), "missing key {key}");
    }
}
