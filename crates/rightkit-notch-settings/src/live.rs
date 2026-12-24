//! The published copy of the settings the running app reads, with what each reader gets before
//! anything was published.

use std::collections::BTreeMap;
use std::sync::Arc;

use rightkit_app_settings::PublishedCopy;
use rightkit_app_settings::fields::switch_value;
use rightkit_notch_ui::host::WeeklyRing;

use crate::groups::ClipboardSettings;
use crate::model::{Host, PillSettings};
use crate::words::{LauncherHotkey, PeekDuration, ResetTimeFormat, ask_target_of};

pub struct Live<H: Host>(PublishedCopy<PillSettings<H>>);

impl<H: Host> Default for Live<H> {
    fn default() -> Self {
        Self::new()
    }
}

impl<H: Host> Live<H> {
    pub const fn new() -> Self {
        Self(PublishedCopy::new())
    }

    /// Replaces the published copy.
    pub fn publish(&self, settings: &PillSettings<H>) {
        self.0.set(settings.clone());
    }

    fn get(&self) -> Option<Arc<PillSettings<H>>> {
        self.0.get()
    }

    fn change(&self, edit: impl FnOnce(&mut PillSettings<H>)) {
        self.0.change(PillSettings::new, edit);
    }

    pub fn on(&self, key: &str) -> bool {
        self.get().map_or_else(
            || switch_value(&BTreeMap::new(), H::DEFAULTS.switches, key),
            |s| s.switch(key),
        )
    }

    pub fn launcher_config(&self) -> String {
        self.get()
            .map_or_else(String::new, |s| s.launcher_config.clone())
    }

    pub fn file_index_scope(&self) -> (bool, Vec<String>, Option<Vec<String>>) {
        self.get().map_or_else(Default::default, |s| {
            (
                s.remote.file_index_whole_disk,
                s.remote.file_index_volumes.clone(),
                s.remote.file_index_excludes.clone(),
            )
        })
    }

    /// Both ways of checking the owner until the settings say otherwise.
    pub fn owner_check(&self) -> &'static str {
        self.get().map_or("both", |s| s.remote.owner_check)
    }

    pub fn mailbox_set(&self) -> bool {
        self.get().is_some_and(|s| {
            s.device_mesh_mailbox
                .as_deref()
                .is_some_and(|id| !id.is_empty())
        })
    }

    pub fn send_default_device(&self) -> String {
        self.get()
            .and_then(|s| s.send_default_device.clone())
            .unwrap_or_default()
    }

    pub fn launcher_hotkey_conflict(&self) -> Option<String> {
        self.get().and_then(|s| s.launcher_hotkey_conflict.clone())
    }

    pub fn clipboard_hotkey_conflict(&self) -> Option<String> {
        self.get().and_then(|s| s.clipboard_hotkey_conflict.clone())
    }

    pub fn settings_hotkey_conflict(&self) -> Option<String> {
        self.get().and_then(|s| s.settings_hotkey_conflict.clone())
    }

    pub fn set_hotkey_conflict(&self, answer: Option<&str>) {
        self.change(|s| s.launcher_hotkey_conflict = answer.map(str::to_string));
    }

    pub fn set_clipboard_hotkey_conflict(&self, answer: Option<&str>) {
        self.change(|s| s.clipboard_hotkey_conflict = answer.map(str::to_string));
    }

    pub fn set_settings_hotkey_conflict(&self, answer: Option<&str>) {
        self.change(|s| s.settings_hotkey_conflict = answer.map(str::to_string));
    }

    /// The chosen sound, else the host's default; empty for an index there is no sound for.
    pub fn sound_name(&self, index: usize) -> String {
        let chosen = self
            .get()
            .and_then(|s| s.sound_names.get(index).cloned())
            .unwrap_or_default();
        if chosen.is_empty() {
            H::DEFAULTS
                .sound_names
                .get(index)
                .map_or("", |name| *name)
                .to_string()
        } else {
            chosen
        }
    }

    pub fn screenshot_timer_seconds(&self) -> u32 {
        self.get()
            .and_then(|s| s.screenshot_timer.parse().ok())
            .unwrap_or(0)
    }

    pub fn wheel_middle_click_conflict(&self) -> String {
        let answer = self
            .get()
            .map_or_else(String::new, |s| s.wheel_middle_click_conflict.clone());
        if answer.is_empty() {
            "ask".to_string()
        } else {
            answer
        }
    }

    pub fn set_wheel_conflict(&self, answer: &str) {
        self.change(|s| s.wheel_middle_click_conflict = answer.to_string());
    }

    pub fn launcher_web_engine(&self) -> String {
        self.get()
            .map_or_else(String::new, |s| s.launcher_web_engine.clone())
    }

    pub fn launcher_ask_target(&self) -> &'static str {
        let stored = self
            .get()
            .map_or_else(String::new, |s| s.launcher_ask_target.clone());
        ask_target_of(&stored, H::DEFAULTS.launcher_ask_target)
    }

    pub fn launcher_hotkey(&self) -> LauncherHotkey {
        self.get()
            .map_or(LauncherHotkey::AltSpace, |s| s.launcher_hotkey)
    }

    pub fn reset_as_remaining(&self) -> bool {
        self.get()
            .is_some_and(|s| s.reset_time_format == ResetTimeFormat::Remaining)
    }

    pub fn weekly_ring(&self) -> WeeklyRing {
        self.get().map_or(WeeklyRing::Inside, |s| s.weekly_ring)
    }

    pub fn peek_seconds(&self) -> u64 {
        self.get()
            .map_or(PeekDuration::Standard, |s| s.peek_duration)
            .seconds()
    }

    pub fn window_hotkeys(&self) -> Vec<String> {
        self.get()
            .map_or_else(Vec::new, |s| s.window_hotkeys.clone())
    }

    pub fn auto_quit_apps(&self) -> Vec<String> {
        self.get()
            .map_or_else(Vec::new, |s| s.auto_quit_apps.clone())
    }

    pub fn wheel_tools(&self) -> Vec<String> {
        self.get().map_or_else(Vec::new, |s| s.wheel_tools())
    }

    /// A tool is on until it is listed off.
    pub fn tool_on(&self, id: &str) -> bool {
        !self
            .get()
            .is_some_and(|s| s.tools_off.iter().any(|off| off == id))
    }

    pub fn clipboard(&self) -> ClipboardSettings {
        self.get().map_or_else(
            || ClipboardSettings::new(&H::DEFAULTS.clipboard),
            |s| s.clipboard.clone(),
        )
    }
}

/// The host's published copy as free functions of the module that invokes this.
#[macro_export]
macro_rules! live_functions {
    ($host:ty) => {
        static LIVE: $crate::Live<$host> = $crate::Live::new();

        pub fn on(key: &str) -> bool {
            LIVE.on(key)
        }
        pub fn launcher_config() -> String {
            LIVE.launcher_config()
        }
        pub fn file_index_scope() -> (bool, Vec<String>, Option<Vec<String>>) {
            LIVE.file_index_scope()
        }
        pub fn owner_check() -> &'static str {
            LIVE.owner_check()
        }
        pub fn mailbox_set() -> bool {
            LIVE.mailbox_set()
        }
        pub fn send_default_device() -> String {
            LIVE.send_default_device()
        }
        pub fn launcher_hotkey_conflict() -> Option<String> {
            LIVE.launcher_hotkey_conflict()
        }
        pub fn clipboard_hotkey_conflict() -> Option<String> {
            LIVE.clipboard_hotkey_conflict()
        }
        pub fn settings_hotkey_conflict() -> Option<String> {
            LIVE.settings_hotkey_conflict()
        }
        pub fn set_live_hotkey_conflict(answer: Option<&str>) {
            LIVE.set_hotkey_conflict(answer);
        }
        pub fn set_live_clipboard_hotkey_conflict(answer: Option<&str>) {
            LIVE.set_clipboard_hotkey_conflict(answer);
        }
        pub fn set_live_settings_hotkey_conflict(answer: Option<&str>) {
            LIVE.set_settings_hotkey_conflict(answer);
        }
        pub fn sound_name(index: usize) -> String {
            LIVE.sound_name(index)
        }
        pub fn screenshot_timer_seconds() -> u32 {
            LIVE.screenshot_timer_seconds()
        }
        pub fn wheel_middle_click_conflict() -> String {
            LIVE.wheel_middle_click_conflict()
        }
        pub fn set_live_wheel_conflict(answer: &str) {
            LIVE.set_wheel_conflict(answer);
        }
        pub fn launcher_web_engine() -> String {
            LIVE.launcher_web_engine()
        }
        pub fn launcher_ask_target() -> &'static str {
            LIVE.launcher_ask_target()
        }
        pub fn launcher_hotkey() -> $crate::LauncherHotkey {
            LIVE.launcher_hotkey()
        }
        pub fn reset_as_remaining() -> bool {
            LIVE.reset_as_remaining()
        }
        pub fn weekly_ring() -> $crate::WeeklyRing {
            LIVE.weekly_ring()
        }
        pub fn peek_seconds() -> u64 {
            LIVE.peek_seconds()
        }
        pub fn window_hotkeys() -> Vec<String> {
            LIVE.window_hotkeys()
        }
        pub fn auto_quit_apps() -> Vec<String> {
            LIVE.auto_quit_apps()
        }
        pub fn wheel_tools() -> Vec<String> {
            LIVE.wheel_tools()
        }
        pub fn tool_on(id: &str) -> bool {
            LIVE.tool_on(id)
        }
        pub fn clipboard() -> $crate::ClipboardSettings {
            LIVE.clipboard()
        }
    };
}
