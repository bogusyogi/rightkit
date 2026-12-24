use rightkit_daemon::instance_mutex::Report;

use crate::{ClipboardDefaults, Defaults, Host, HubDefaults, RemoteDefaults, SetHost, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct English;

impl Word for English {
    fn parse(text: &str) -> Option<Self> {
        (text == "en").then_some(English)
    }
    fn as_str(self) -> &'static str {
        "en"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Test;

impl Host for Test {
    type Language = English;
    const SYSTEM_LANGUAGE: English = English;
    const DEFAULTS: Defaults = Defaults {
        cadence_seconds: 2,
        custom_notch_scale: 1.0,
        watch_limit: 0.7,
        critical_limit: 0.9,
        notch_surface_style: "solid",
        sound_names: ["a", "b", "c", "d"],
        launcher_ask_target: "off",
        wheel_tools: &[],
        switches: &[],
        remote: RemoteDefaults {
            read_max_bytes: 1,
            find_max_results: 1,
            chat_read_max_turns: 1,
            chat_read_max_bytes: 1,
            image_max_bytes: 1,
            docs_max_bytes: 1,
            chat_unlock_minutes: 0,
            payments_auto_cap_cents: 0,
            payments_month_cap_cents: 0,
            phone_read: "deny",
            phone_send: "deny",
            phone_ttl_minutes: 1,
            owner_check: "both",
            agent_foreground_mode: "ask",
            agent_foreground_seconds: 1,
            agent_foreground_idle_seconds: 30,
            assistant_recent_input_seconds: 1,
            assistant_model_calls_per_day: 1,
            assistant_escalate_seconds: 1,
        },
        hub: HubDefaults {
            cpu_percent: 1,
            minutes: 1,
            footprint_mb: 1,
            threads: 1,
            write_mb_per_hour: 1,
            engine_memory_cap_mb: 512,
            membrane_memory_cap_mb: 512,
        },
        clipboard: ClipboardDefaults {
            hotkey: "ctrl+shift+v",
            max_items: 50,
            max_mb: 20,
            max_age_days: 0,
            screenshot_hours: 0,
        },
    };
    const FILE_NAME: &'static str = "settings.json";
    const NAMESPACE: &'static str = "notch-settings-test";
    const HOTKEY_ANSWERS: &'static [&'static str] = &["mine", "other"];
    const WIN32_REPORT: Report = |_, _, _| {};
}

impl SetHost for Test {
    fn wheel_offered(&self) -> Vec<&'static str> {
        Vec::new()
    }
    fn launcher_config_acceptable(&self, text: &str) -> bool {
        text.starts_with('{')
    }
    fn normalize_auto_quit(&self, ids: &[String]) -> Vec<String> {
        ids.to_vec()
    }
    fn choose_window_hotkey(&self, chosen: &mut Vec<String>, action: &str, shortcut: &str) -> bool {
        chosen.push(format!("{action}={shortcut}"));
        true
    }
    fn choose_settings_hotkey(&self, _: &mut Vec<String>, _: &str) -> bool {
        false
    }
    fn clear_window_hotkeys(&self, chosen: &mut Vec<String>) {
        chosen.clear();
    }
}
