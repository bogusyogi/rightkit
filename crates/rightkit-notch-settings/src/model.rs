//! The settings as the running app holds them, and the rules between them.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::marker::PhantomData;

use rightkit_app_settings::fields::{OrderedPair, per_mille, set_keyed, set_switch, switch_value};
use rightkit_daemon::instance_mutex::Report;
use rightkit_notch_ui::host::WeeklyRing;
use rightkit_notch_ui::layout::Edge;

use crate::groups::{
    ClipboardDefaults, ClipboardSettings, HubDefaults, HubSettings, RemoteDefaults, RemoteSettings,
};
use crate::words::{
    AccentColor, ColorTransitionStyle, LauncherHotkey, MonitorSetting, NotchScope, NotchSize,
    NotchSurfaceStyle, NotificationChannel, PeekDuration, ResetTimeFormat, Word,
};
use crate::{
    CADENCE_MAX, CADENCE_MIN, CUSTOM_SCALE_MAX, CUSTOM_SCALE_MIN, MAX_KEY_BYTES, MAX_MONITORS,
    POSITION_DEFAULT, POSITION_MAX,
};

const LIMIT_MAX: u16 = 1000;
pub(crate) const LIMITS: OrderedPair = OrderedPair {
    gap: 10,
    max: LIMIT_MAX,
};

/// The tools a settings command can switch off.
pub const TOOLS: [&str; 5] = ["snip", "screen", "window", "lock", "clip"];

/// The sounds a fresh install starts without.
const FRESH_SOUNDS_OFF: [&str; 3] = ["sessionEndSound", "usageResetSound", "limitReachedSound"];

/// The values the host chooses, generated from its settings manifest.
#[derive(Debug)]
pub struct Defaults {
    pub cadence_seconds: u32,
    pub custom_notch_scale: f64,
    pub watch_limit: f64,
    pub critical_limit: f64,
    pub notch_surface_style: &'static str,
    /// Session end, usage reset, limit reached, session blocked.
    pub sound_names: [&'static str; 4],
    pub launcher_ask_target: &'static str,
    /// The wheel's tools when the user has chosen none.
    pub wheel_tools: &'static [&'static str],
    /// Every switch with its default.
    pub switches: &'static [(&'static str, bool)],
    pub remote: RemoteDefaults,
    pub hub: HubDefaults,
    pub clipboard: ClipboardDefaults,
}

/// What the app gives its settings: its defaults, names and OS report.
pub trait Host: Copy + Eq + Debug + Send + Sync + 'static {
    /// The interface language choice.
    type Language: Word;
    const SYSTEM_LANGUAGE: Self::Language;
    const DEFAULTS: Defaults;
    /// The settings file's name in the app's folder.
    const FILE_NAME: &'static str;
    /// The store's schema namespace.
    const NAMESPACE: &'static str;
    /// The answers a stored hotkey conflict may hold, in the host's own words.
    const HOTKEY_ANSWERS: &'static [&'static str];
    /// Where a failed Win32 call of the file's permission check is reported.
    const WIN32_REPORT: Report;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PillSettings<H: Host> {
    pub visible: bool,
    pub cadence_seconds: u32,
    pub monitors: BTreeMap<String, MonitorSetting>,
    pub launch_at_login: bool,
    pub mac_shortcuts: bool,
    pub screenshot_shortcuts: bool,
    pub screenshot_to_desktop: bool,
    pub screenshot_timer: String,
    pub notch_minimized: bool,
    pub positions: BTreeMap<String, u16>,
    pub edges: BTreeMap<String, Edge>,
    pub edge_default: Edge,
    pub folds: bool,
    pub notch_size: NotchSize,
    pub custom_scale_on: bool,
    pub custom_scale_milli: u16,
    pub nearby_enabled: bool,
    pub nearby_alias: Option<String>,
    pub nearby_save_folder: Option<String>,
    pub agent_cli_path: Option<String>,
    pub device_link_relay_url: Option<String>,
    pub device_link_relay_admission: Option<String>,
    pub device_mesh_mailbox: Option<String>,
    pub agent_route: Option<String>,
    pub send_default_device: Option<String>,
    pub announce_usage_reset: bool,
    pub announce_session_limit: bool,
    pub announce_weekly_limit: bool,
    pub notification_channel: NotificationChannel,
    pub reset_time_format: ResetTimeFormat,
    pub weekly_ring: WeeklyRing,
    pub notch_scope: NotchScope,
    pub display_preference: Option<String>,
    pub peek_duration: PeekDuration,
    pub launcher_hotkey: LauncherHotkey,
    pub launcher_config: String,
    pub launcher_hotkey_conflict: Option<String>,
    pub clipboard_hotkey_conflict: Option<String>,
    pub settings_hotkey_conflict: Option<String>,
    pub wheel_middle_click_conflict: String,
    pub launcher_web_engine: String,
    pub launcher_ask_target: String,
    pub sound_names: [String; 4],
    pub accent_color: AccentColor,
    pub language: H::Language,
    pub watch_limit_milli: u16,
    pub critical_limit_milli: u16,
    pub notch_surface_style: NotchSurfaceStyle,
    pub color_transition_style: ColorTransitionStyle,
    pub mute_claude_alerts: bool,
    pub mute_codex_alerts: bool,
    pub auto_update_check: bool,
    pub installer_auto: bool,
    pub hidden_providers: Vec<String>,
    pub provider_order: Vec<String>,
    pub switches: BTreeMap<String, bool>,
    pub tools_off: Vec<String>,
    pub window_hotkeys: Vec<String>,
    pub auto_quit_apps: Vec<String>,
    pub wheel_tools: Option<Vec<String>>,
    pub clipboard: ClipboardSettings,
    pub remote: RemoteSettings,
    pub hub: HubSettings,
    host: PhantomData<H>,
}

/// A default fraction in thousandths, rounded.
const fn default_milli(fraction: f64) -> u16 {
    (fraction * 1000.0 + 0.5) as u16
}

impl<H: Host> PillSettings<H> {
    /// The defaults, and what a refused file is replaced by in memory.
    pub const fn new() -> Self {
        Self {
            visible: true,
            cadence_seconds: H::DEFAULTS.cadence_seconds,
            monitors: BTreeMap::new(),
            edge_default: Edge::Top,
            launch_at_login: true,
            mac_shortcuts: true,
            screenshot_shortcuts: true,
            screenshot_to_desktop: false,
            screenshot_timer: String::new(),
            notch_minimized: false,
            positions: BTreeMap::new(),
            edges: BTreeMap::new(),
            folds: true,
            notch_size: NotchSize::Medium,
            custom_scale_on: false,
            custom_scale_milli: default_milli(H::DEFAULTS.custom_notch_scale),
            nearby_enabled: true,
            nearby_alias: None,
            nearby_save_folder: None,
            agent_cli_path: None,
            device_link_relay_url: None,
            device_link_relay_admission: None,
            device_mesh_mailbox: None,
            agent_route: None,
            send_default_device: None,
            announce_usage_reset: true,
            announce_session_limit: true,
            announce_weekly_limit: true,
            notification_channel: NotificationChannel::Notch,
            reset_time_format: ResetTimeFormat::Automatic,
            weekly_ring: WeeklyRing::Inside,
            notch_scope: NotchScope::AllDisplays,
            display_preference: None,
            peek_duration: PeekDuration::Standard,
            launcher_hotkey: LauncherHotkey::AltSpace,
            launcher_config: String::new(),
            launcher_hotkey_conflict: None,
            clipboard_hotkey_conflict: None,
            settings_hotkey_conflict: None,
            wheel_middle_click_conflict: String::new(),
            launcher_web_engine: String::new(),
            launcher_ask_target: String::new(),
            sound_names: [String::new(), String::new(), String::new(), String::new()],
            accent_color: AccentColor::Green,
            language: H::SYSTEM_LANGUAGE,
            watch_limit_milli: default_milli(H::DEFAULTS.watch_limit),
            critical_limit_milli: default_milli(H::DEFAULTS.critical_limit),
            notch_surface_style: NotchSurfaceStyle::from_default(H::DEFAULTS.notch_surface_style),
            color_transition_style: ColorTransitionStyle::HardStep,
            mute_claude_alerts: false,
            mute_codex_alerts: false,
            auto_update_check: true,
            installer_auto: false,
            hidden_providers: Vec::new(),
            provider_order: Vec::new(),
            switches: BTreeMap::new(),
            tools_off: Vec::new(),
            window_hotkeys: Vec::new(),
            auto_quit_apps: Vec::new(),
            wheel_tools: None,
            clipboard: ClipboardSettings::new(&H::DEFAULTS.clipboard),
            remote: RemoteSettings::new(&H::DEFAULTS.remote),
            hub: HubSettings::new(&H::DEFAULTS.hub),
            host: PhantomData,
        }
    }

    /// The settings of a fresh install, when there is no file yet.
    pub fn fresh() -> Self {
        let mut settings = Self::new();
        settings.edge_default = Edge::Right;
        settings.notch_size = NotchSize::Medium;
        settings.folds = false;
        settings.screenshot_to_desktop = false;
        for sound in FRESH_SOUNDS_OFF {
            settings.set_switch(sound, false);
        }
        settings
    }

    pub fn wheel_tools(&self) -> Vec<String> {
        self.wheel_tools.clone().unwrap_or_else(|| {
            H::DEFAULTS
                .wheel_tools
                .iter()
                .map(|tool| tool.to_string())
                .collect()
        })
    }

    pub fn switch(&self, key: &str) -> bool {
        switch_value(&self.switches, H::DEFAULTS.switches, key)
    }

    pub fn set_switch(&mut self, key: &str, on: bool) -> bool {
        set_switch(&mut self.switches, H::DEFAULTS.switches, key, on)
    }

    pub fn position(&self, key: &str) -> u16 {
        self.positions.get(key).copied().unwrap_or(POSITION_DEFAULT)
    }

    pub fn set_position(&mut self, key: &str, per_mille: u16) -> bool {
        set_keyed(
            &mut self.positions,
            key,
            per_mille.min(POSITION_MAX),
            POSITION_DEFAULT,
            MAX_MONITORS,
            MAX_KEY_BYTES,
        )
    }

    pub fn edge(&self, key: &str) -> Edge {
        self.edges.get(key).copied().unwrap_or(self.edge_default)
    }

    pub fn set_edge(&mut self, key: &str, edge: Edge) -> bool {
        let default = self.edge_default;
        set_keyed(
            &mut self.edges,
            key,
            edge,
            default,
            MAX_MONITORS,
            MAX_KEY_BYTES,
        )
    }

    pub fn notch_scale(&self) -> f32 {
        if self.custom_scale_on {
            f32::from(
                self.custom_scale_milli
                    .clamp(CUSTOM_SCALE_MIN, CUSTOM_SCALE_MAX),
            ) / 1000.0
        } else {
            self.notch_size.scale()
        }
    }

    pub fn set_watch_limit(&mut self, fraction: f64) {
        self.watch_limit_milli = LIMITS.low_below(limit_milli(fraction), self.critical_limit_milli);
    }

    pub fn set_critical_limit(&mut self, fraction: f64) {
        self.critical_limit_milli =
            LIMITS.high_above(limit_milli(fraction), self.watch_limit_milli);
    }

    pub fn monitor(&self, key: &str) -> MonitorSetting {
        self.monitors
            .get(key)
            .copied()
            .unwrap_or(MonitorSetting::DEFAULT)
    }

    pub fn set_cadence(&mut self, seconds: i64) -> bool {
        let value = clamp_cadence(seconds);
        let changed = self.cadence_seconds != value;
        self.cadence_seconds = value;
        changed
    }
}

impl<H: Host> Default for PillSettings<H> {
    fn default() -> Self {
        Self::new()
    }
}

pub fn custom_scale_milli(scale: f64) -> u16 {
    per_mille(scale, CUSTOM_SCALE_MIN, CUSTOM_SCALE_MAX)
}

fn limit_milli(fraction: f64) -> u16 {
    per_mille(fraction, 0, LIMIT_MAX)
}

pub fn clamp_cadence(seconds: i64) -> u32 {
    seconds.clamp(CADENCE_MIN as i64, CADENCE_MAX as i64) as u32
}
