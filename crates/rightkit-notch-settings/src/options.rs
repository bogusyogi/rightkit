//! The words a settings window offers for each choice.

use rightkit_app_settings::Members;
use rightkit_app_settings::fields::VISIBILITY_WORDS;
use rightkit_notch_ui::host::WeeklyRing;
use rightkit_notch_ui::layout::Edge;
use rightkit_remote_gateway::settings::{FOREGROUND_MODES, OWNER_CHECK_MODES};

use crate::groups::{CLIPBOARD_CARD_SIZES, CLIPBOARD_PASTE_MODES, CLIPBOARD_PLACEMENTS};
use crate::model::{Host, PillSettings};
use crate::words::{
    ASK_TARGETS, AccentColor, ColorTransitionStyle, LauncherHotkey, NotchScope, NotchSize,
    NotchSurfaceStyle, NotificationChannel, PeekDuration, ResetTimeFormat,
};

/// Writes the offered words of every choice. `languages` are the host's interface languages and
/// `sounds` the sounds this computer can play.
pub fn write_options<'a, H: Host>(
    out: &mut Members<'_>,
    languages: impl IntoIterator<Item = &'a str>,
    sounds: &[String],
) {
    out.list(
        "notchEdge",
        [Edge::Right, Edge::Left, Edge::Top, Edge::Bottom].map(Edge::as_str),
    );
    out.list("notchVisibility", VISIBILITY_WORDS);
    out.list("notchSize", NotchSize::ALL.iter().map(|v| v.as_str()));
    out.list(
        "notchSurfaceStyle",
        NotchSurfaceStyle::ALL.iter().map(|v| v.as_str()),
    );
    out.list(
        "colorTransitionStyle",
        ColorTransitionStyle::ALL.iter().map(|v| v.as_str()),
    );
    out.list(
        "launcherHotkey",
        LauncherHotkey::ALL.iter().map(|v| v.as_str()),
    );
    out.list("launcherAskTarget", ASK_TARGETS);
    out.list("clipboardCardSize", CLIPBOARD_CARD_SIZES);
    out.list("clipboardStripPlacement", CLIPBOARD_PLACEMENTS);
    out.list("clipboardPasteMode", CLIPBOARD_PASTE_MODES);
    out.list("peekDuration", PeekDuration::ALL.iter().map(|v| v.as_str()));
    out.list(
        "weeklyRing",
        [WeeklyRing::Off, WeeklyRing::Inside, WeeklyRing::Outside].map(WeeklyRing::as_str),
    );
    out.list(
        "resetTimeFormat",
        ResetTimeFormat::ALL.iter().map(|v| v.as_str()),
    );
    out.list("ownerCheck", OWNER_CHECK_MODES);
    out.list("agentForegroundMode", FOREGROUND_MODES);
    for (key, _) in PillSettings::<H>::SOUND_KEYS {
        out.list(key, sounds);
    }
    out.list("notchScope", NotchScope::ALL.iter().map(|v| v.as_str()));
    out.list("language", languages);
    out.list(
        "notificationChannel",
        NotificationChannel::ALL.iter().map(|v| v.as_str()),
    );
    out.list("accentColor", AccentColor::ALL.iter().map(|v| v.as_str()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Arg;
    use crate::testhost::Test;
    use rightkit_app_settings::NotchState;

    #[test]
    fn every_offered_word_is_one_the_setting_takes() {
        let json = NotchState {
            product: "p",
            platform: "windows",
            version: "1",
            displays: Vec::new(),
            accounts: Vec::new(),
            gauges: Vec::new(),
            provider_order: Vec::new(),
            permissions: Vec::new(),
            launcher_status: None,
            launcher_status_problem: false,
            clipboard_count: 0,
            clipboard_bytes: 0,
            clipboard_status: "",
            screenshot_status: "",
            membrane: "",
            membrane_binary: None,
            engine_service: "",
            hub_process: "",
            drive_alert_id: None,
            window_management: "{}",
            auto_quit_apps: Vec::new(),
            running_apps: Vec::new(),
            settings_hotkey: "{}",
            updates: "{}",
            system: "{}",
        }
        .to_json(
            |_| {},
            |out| write_options::<Test>(out, ["en"], &["chime".to_string()]),
        );
        assert!(json.contains(r#""notchEdge":["right","left","top","bottom"]"#));
        assert!(json.contains(r#""weeklyRing":["off","inside","outside"]"#));
        assert!(json.contains(r#""sessionEndSoundName":["chime"]"#));
        let document: serde_json::Value = serde_json::from_str(&json).expect("a document");
        let lists = document["options"].as_object().expect("the offered lists");
        for key in [
            "notchEdge",
            "notchVisibility",
            "notchSize",
            "notchSurfaceStyle",
            "colorTransitionStyle",
            "launcherHotkey",
            "launcherAskTarget",
            "clipboardCardSize",
            "clipboardStripPlacement",
            "clipboardPasteMode",
            "peekDuration",
            "weeklyRing",
            "resetTimeFormat",
            "ownerCheck",
            "agentForegroundMode",
            "notchScope",
            "language",
            "notificationChannel",
            "accentColor",
        ] {
            assert!(lists.contains_key(key), "{key}");
        }
        for (key, words) in lists {
            let words = words.as_array().expect("a list");
            assert!(!words.is_empty(), "{key}");
            for word in words {
                let word = word.as_str().expect("a word");
                let mut settings = PillSettings::<Test>::new();
                assert!(
                    settings.apply_set(key, &Arg::Text(word.to_string()), &Test),
                    "{key} {word}"
                );
            }
        }
    }
}
