//! What a `set` command from a settings window changes: each key, the words and bounds it takes,
//! and the field it lands in.

use rightkit_app_settings::fields::{
    set_answer, set_chosen, set_finite, set_flag, set_for_all, set_known, set_listed_word,
    set_optional_text, set_parsed, set_stored_word, set_unless_word, set_valid_unless_default,
    set_visibility,
};
use rightkit_notch_ui::host::WeeklyRing;
use rightkit_notch_ui::layout::Edge;
use rightkit_notifications::media_sound::valid_sound_name;

use crate::model::{Host, PillSettings, TOOLS, custom_scale_milli};
use crate::words::{
    ASK_TARGETS, AccentColor, ColorTransitionStyle, FOLLOW_ACTIVE_WINDOW, LauncherHotkey,
    NotchScope, NotchSize, NotchSurfaceStyle, NotificationChannel, PeekDuration, ResetTimeFormat,
    SCREENSHOT_TIMERS, WEB_SEARCH_ENGINES, WHEEL_CONFLICT_ANSWERS, Word, is_display_id,
};
use crate::{Arg, MAX_KEY_BYTES};

/// What the host alone can judge about a value.
pub trait SetHost {
    /// The tools the wheel can offer.
    fn wheel_offered(&self) -> Vec<&'static str>;
    fn launcher_config_acceptable(&self, text: &str) -> bool;
    fn normalize_auto_quit(&self, ids: &[String]) -> Vec<String>;
    /// Binds the window action `action` to `shortcut`; false when refused.
    fn choose_window_hotkey(&self, chosen: &mut Vec<String>, action: &str, shortcut: &str) -> bool;
    /// Binds the key that opens settings; false when refused.
    fn choose_settings_hotkey(&self, chosen: &mut Vec<String>, shortcut: &str) -> bool;
    fn clear_window_hotkeys(&self, chosen: &mut Vec<String>);
}

impl<H: Host> PillSettings<H> {
    /// Sets the setting a command names `key`. False, changing nothing, for a key that is not one
    /// or a value it does not take.
    pub fn apply_set(&mut self, key: &str, value: &Arg, host: &impl SetHost) -> bool {
        if let Arg::Bool(on) = value
            && self.set_switch(key, *on)
        {
            return true;
        }
        if let Some(action) = key.strip_prefix("windowHotkey.") {
            return match value {
                Arg::Text(text) => {
                    host.choose_window_hotkey(&mut self.window_hotkeys, action, text)
                }
                _ => false,
            };
        }
        match key {
            "windowHotkeys" => match value {
                Arg::List(items) if items.is_empty() => {
                    host.clear_window_hotkeys(&mut self.window_hotkeys);
                    true
                }
                _ => false,
            },
            "convAutoQuitApps" => match value {
                Arg::List(ids) => {
                    self.auto_quit_apps = host.normalize_auto_quit(ids);
                    true
                }
                _ => false,
            },
            "settingsHotkey" => match value {
                Arg::Text(text) => host.choose_settings_hotkey(&mut self.window_hotkeys, text),
                _ => false,
            },
            "launchAtLogin" | "launch_at_login" => set_flag(value, &mut self.launch_at_login),
            "autoUpdateCheck" | "auto_update_check" => set_flag(value, &mut self.auto_update_check),
            "nearbyEnabled" | "nearby_enabled" => set_flag(value, &mut self.nearby_enabled),
            "nearbyAlias" | "nearby_alias" => {
                set_optional_text(value, &mut self.nearby_alias, MAX_KEY_BYTES)
            }
            "nearbySaveFolder" | "nearby_save_folder" => {
                set_optional_text(value, &mut self.nearby_save_folder, MAX_KEY_BYTES)
            }
            "agentCliPath" | "agent_cli_path" => {
                set_optional_text(value, &mut self.agent_cli_path, MAX_KEY_BYTES)
            }
            "deviceLinkRelayUrl" | "device_link_relay_url" => {
                set_optional_text(value, &mut self.device_link_relay_url, MAX_KEY_BYTES)
            }
            "deviceLinkRelayAdmission" | "device_link_relay_admission" => {
                set_optional_text(value, &mut self.device_link_relay_admission, MAX_KEY_BYTES)
            }
            "deviceMeshMailbox" | "device_mesh_mailbox" => {
                set_optional_text(value, &mut self.device_mesh_mailbox, MAX_KEY_BYTES)
            }
            "agentRoute" | "agent_route" => {
                set_optional_text(value, &mut self.agent_route, MAX_KEY_BYTES)
            }
            "sendDefaultDevice" | "send_default_device" => {
                set_optional_text(value, &mut self.send_default_device, MAX_KEY_BYTES)
            }
            "announceUsageReset" | "announce_usage_reset" => {
                set_flag(value, &mut self.announce_usage_reset)
            }
            "announceSessionLimitReached" | "announce_session_limit" => {
                set_flag(value, &mut self.announce_session_limit)
            }
            "announceWeeklyLimitReached" | "announce_weekly_limit" => {
                set_flag(value, &mut self.announce_weekly_limit)
            }
            "mac_shortcuts" => set_flag(value, &mut self.mac_shortcuts),
            "screenshot_shortcuts" => set_flag(value, &mut self.screenshot_shortcuts),
            "screenshot_to_desktop" => set_flag(value, &mut self.screenshot_to_desktop),
            "installer_auto" => set_flag(value, &mut self.installer_auto),
            "folds" => set_flag(value, &mut self.folds),
            "visible" => set_flag(value, &mut self.visible),
            "mute_claude_alerts" => set_flag(value, &mut self.mute_claude_alerts),
            "mute_codex_alerts" => set_flag(value, &mut self.mute_codex_alerts),
            "toolsOff" | "tools_off" => set_known(value, &mut self.tools_off, TOOLS),
            "wheelTools" | "wheel_tools" => {
                set_chosen(value, &mut self.wheel_tools, host.wheel_offered())
            }
            "notchVisibility" => set_visibility(value, &mut self.visible, &mut self.folds),
            "notchEdge" => set_for_all(value, Edge::parse, &mut self.edge_default, &mut self.edges),
            "notchSurfaceStyle" | "notch_surface_style" => set_parsed(
                value,
                &mut self.notch_surface_style,
                NotchSurfaceStyle::parse,
            ),
            "colorTransitionStyle" | "color_transition_style" => set_parsed(
                value,
                &mut self.color_transition_style,
                ColorTransitionStyle::parse,
            ),
            "notchSize" => set_parsed(value, &mut self.notch_size, NotchSize::parse),
            "launcherConfig" | "launcher_config" => match value {
                Arg::Text(text) if host.launcher_config_acceptable(text) => {
                    self.launcher_config = text.clone();
                    true
                }
                _ => false,
            },
            "launcherHotkeyConflict" | "launcher_hotkey_conflict" => {
                set_answer(value, &mut self.launcher_hotkey_conflict, H::HOTKEY_ANSWERS)
            }
            "clipboardHotkeyConflict" | "clipboard_hotkey_conflict" => set_answer(
                value,
                &mut self.clipboard_hotkey_conflict,
                H::HOTKEY_ANSWERS,
            ),
            "settingsHotkeyConflict" | "settings_hotkey_conflict" => {
                set_answer(value, &mut self.settings_hotkey_conflict, H::HOTKEY_ANSWERS)
            }
            "wheelMiddleClickConflict" | "wheel_middle_click_conflict" => set_stored_word(
                value,
                &mut self.wheel_middle_click_conflict,
                &WHEEL_CONFLICT_ANSWERS,
                WHEEL_CONFLICT_ANSWERS[0],
            ),
            "screenshotTimer" | "screenshot_timer" => set_stored_word(
                value,
                &mut self.screenshot_timer,
                &SCREENSHOT_TIMERS,
                SCREENSHOT_TIMERS[0],
            ),
            "sessionEndSoundName"
            | "usageResetSoundName"
            | "limitReachedSoundName"
            | "sessionBlockedSoundName" => {
                let index = Self::SOUND_KEYS
                    .iter()
                    .position(|(k, _)| *k == key)
                    .unwrap_or(0);
                set_valid_unless_default(
                    value,
                    &mut self.sound_names[index],
                    valid_sound_name,
                    Self::SOUND_KEYS[index].1,
                )
            }
            "launcherWebSearchEngine" | "launcher_web_engine" => {
                set_listed_word(value, &mut self.launcher_web_engine, &WEB_SEARCH_ENGINES)
            }
            "launcherAskTarget" | "launcher_ask_target" => {
                set_listed_word(value, &mut self.launcher_ask_target, &ASK_TARGETS)
            }
            "launcherHotkey" | "launcher_hotkey" => {
                set_parsed(value, &mut self.launcher_hotkey, LauncherHotkey::parse)
            }
            "language" => set_parsed(value, &mut self.language, <H::Language as Word>::parse),
            "resetTimeFormat" | "reset_time_format" => {
                set_parsed(value, &mut self.reset_time_format, ResetTimeFormat::parse)
            }
            "weeklyRing" | "weekly_ring" => {
                set_parsed(value, &mut self.weekly_ring, WeeklyRing::parse)
            }
            "notchScope" | "notch_scope" => {
                set_parsed(value, &mut self.notch_scope, NotchScope::parse)
            }
            "displayPreference" | "display_preference" => set_unless_word(
                value,
                &mut self.display_preference,
                FOLLOW_ACTIVE_WINDOW,
                is_display_id,
            ),
            "peekDuration" | "peek_duration" => {
                set_parsed(value, &mut self.peek_duration, PeekDuration::parse)
            }
            "notificationChannel" | "notification_channel" => set_parsed(
                value,
                &mut self.notification_channel,
                NotificationChannel::parse,
            ),
            "accentColor" | "accent_color" => {
                set_parsed(value, &mut self.accent_color, AccentColor::parse)
            }
            "watchLimit" | "watch_limit" => {
                set_finite(value, |fraction| self.set_watch_limit(fraction))
            }
            "criticalLimit" | "critical_limit" => {
                set_finite(value, |fraction| self.set_critical_limit(fraction))
            }
            "cadence_seconds" => set_finite(value, |seconds| {
                self.set_cadence(seconds.round() as i64);
            }),
            "usesCustomNotchScale" | "uses_custom_notch_scale" => {
                set_flag(value, &mut self.custom_scale_on)
            }
            "customNotchScale" | "custom_notch_scale" => set_finite(value, |scale| {
                self.custom_scale_milli = custom_scale_milli(scale);
            }),
            _ => {
                self.clipboard.apply(key, value)
                    || self.remote.apply(key, value)
                    || self.hub.apply(key, value)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testhost::Test;

    fn set(settings: &mut PillSettings<Test>, key: &str, value: Arg) -> bool {
        settings.apply_set(key, &value, &Test)
    }

    fn text(word: &str) -> Arg {
        Arg::Text(word.to_string())
    }

    #[test]
    fn a_key_takes_only_its_own_words() {
        let mut s = PillSettings::<Test>::new();
        assert!(set(&mut s, "notchSize", text("large")));
        assert_eq!(s.notch_size, NotchSize::Large);
        assert!(!set(&mut s, "notchSize", text("huge")));
        assert!(set(&mut s, "screenshot_timer", text("off")));
        assert!(s.screenshot_timer.is_empty());
        assert!(set(&mut s, "clipboardPasteMode", text("copy")));
        assert_eq!(s.clipboard.paste_mode(), "copy");
        assert!(!set(&mut s, "nothing", text("x")));
    }

    #[test]
    fn the_host_judges_what_only_it_knows() {
        let mut s = PillSettings::<Test>::new();
        assert!(!set(&mut s, "launcherConfig", text("refused")));
        assert!(set(&mut s, "launcherConfig", text("{}")));
        assert!(set(&mut s, "windowHotkey.left", text("ctrl+a")));
        assert_eq!(s.window_hotkeys, ["left=ctrl+a"]);
        assert!(set(&mut s, "windowHotkeys", Arg::List(Vec::new())));
        assert!(s.window_hotkeys.is_empty());
    }
}
