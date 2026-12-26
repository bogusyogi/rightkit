//! The settings file: its members in the order they are checked, and where and how it is kept.

use std::path::PathBuf;

use rightkit_app_settings::fields::Bounds;
use rightkit_app_settings::table::{
    Field, Shape, Table, read_object, whole_in, write_entries, write_object,
};
use rightkit_app_settings::{CheckedFile, CommandLimits, SettingsPaths, enum_shape};
use rightkit_daemon::instance_mutex::is_restricted_path;
use rightkit_notch_ui::host::WeeklyRing;
use rightkit_notch_ui::layout::Edge;
use rightkit_notifications::media_sound::valid_sound_name;
use serde_json::Value;

use crate::groups::{CLIPBOARD, ClipboardSettings, HUB, HubSettings, REMOTE, RemoteSettings};
use crate::model::{Host, LIMITS, PillSettings};
use crate::words::{
    AccentColor, Anchor, ColorTransitionStyle, FOLLOW_ACTIVE_WINDOW, LauncherHotkey,
    MonitorSetting, NotchScope, NotchSize, NotchSurfaceStyle, NotificationChannel, PeekDuration,
    ResetTimeFormat, SCREENSHOT_TIMERS, WEB_SEARCH_ENGINES, WHEEL_CONFLICT_ANSWERS, Word,
    is_display_id,
};
use crate::{
    CADENCE_MAX, CADENCE_MIN, CUSTOM_SCALE_MAX, CUSTOM_SCALE_MIN, MAX_KEY_BYTES, MAX_MONITORS,
    POSITION_MAX, ParseError, StoreError,
};

pub const MAX_FILE_BYTES: usize = 64 * 1024;
pub const SCHEMA_VERSION: i64 = 1;
const MAX_DEPTH: usize = 8;
const BOUNDS: Bounds = Bounds {
    max_depth: MAX_DEPTH,
    max_members: 4 * MAX_MONITORS,
    max_list_items: 64,
    max_item_bytes: MAX_KEY_BYTES,
};

/// The bounds of one command file.
pub const COMMAND_LIMITS: CommandLimits = CommandLimits {
    max_bytes: MAX_FILE_BYTES,
    max_elements: 4 * MAX_MONITORS,
    max_depth: MAX_DEPTH,
    max_list_items: 64,
    max_item_bytes: MAX_KEY_BYTES,
};

/// The members of the four sound names, in the order of [`PillSettings::sound_names`].
const SOUND_MEMBERS: [&str; 4] = [
    "sessionEndSoundName",
    "usageResetSoundName",
    "limitReachedSoundName",
    "sessionBlockedSoundName",
];

const MONITOR: &[Field<MonitorSetting>] = &[
    Field::always("enabled", Shape::Flag(|s| &mut s.enabled)),
    Field::always("anchor", enum_shape!(anchor, Anchor)),
];

/// One sound name: empty for the default, else a safe file name.
macro_rules! sound_field {
    ($index:literal) => {
        Field::new(
            SOUND_MEMBERS[$index],
            Shape::Choice {
                read: |s, text| {
                    (text.is_empty() || valid_sound_name(text))
                        .then(|| s.sound_names[$index] = text.to_string())
                        .is_some()
                },
                write: |s| Some(s.sound_names[$index].clone()),
            },
        )
    };
}

impl<H: Host> PillSettings<H> {
    /// Each sound setting with the host's default sound.
    pub const SOUND_KEYS: [(&'static str, &'static str); 4] = [
        (SOUND_MEMBERS[0], H::DEFAULTS.sound_names[0]),
        (SOUND_MEMBERS[1], H::DEFAULTS.sound_names[1]),
        (SOUND_MEMBERS[2], H::DEFAULTS.sound_names[2]),
        (SOUND_MEMBERS[3], H::DEFAULTS.sound_names[3]),
    ];

    /// The settings file, member by member, in the order it is checked.
    pub const DOCUMENT: Table<Self> = Table {
        version_key: "schema_version",
        version: SCHEMA_VERSION,
        bounds: BOUNDS,
        max_bytes: MAX_FILE_BYTES,
        defaults: Self::new,
        fields: Self::FIELDS,
    };

    /// How the file is loaded and saved.
    pub const FILE: CheckedFile<Self> = CheckedFile {
        namespace: H::NAMESPACE,
        schema_version: SCHEMA_VERSION as u32,
        version_key: "schema_version",
        max_bytes: MAX_FILE_BYTES,
        decode: |document| Self::DOCUMENT.decode(document),
        encode: |settings| Self::DOCUMENT.encode(settings),
        fresh: Self::fresh,
        fallback: Self::new,
        previously_accepted: |path| is_restricted_path(path, H::WIN32_REPORT),
    };

    /// The file in the app's folder; `None` when the app has no folder.
    pub fn paths(dir: Option<PathBuf>) -> Result<SettingsPaths, StoreError> {
        let dir = dir.ok_or(StoreError::NoBaseDirectory)?;
        Ok(SettingsPaths {
            file: dir.join(H::FILE_NAME),
            dir,
        })
    }

    const FIELDS: &'static [Field<Self>] = &[
        Field::always("visible", Shape::Flag(|s| &mut s.visible)),
        Field::always(
            "cadence_seconds",
            Shape::Whole {
                slot: |s| &mut s.cadence_seconds,
                low: CADENCE_MIN,
                high: CADENCE_MAX,
            },
        ),
        Field::always(
            "monitors",
            Shape::Keyed {
                max_entries: MAX_MONITORS,
                max_key_bytes: MAX_KEY_BYTES,
                read: |s, key, value, around| {
                    let mut setting = MonitorSetting::DEFAULT;
                    read_object(MONITOR, around, value, &mut setting)?;
                    s.monitors.insert(key.to_string(), setting);
                    Ok(())
                },
                write: |s| {
                    s.monitors
                        .iter()
                        .map(|(key, setting)| -> Result<(String, Value), ParseError> {
                            let members = write_object(MONITOR, setting, &MonitorSetting::DEFAULT)?;
                            Ok((key.clone(), Value::Object(members)))
                        })
                        .collect()
                },
            },
        ),
        Field::new("launch_at_login", Shape::Flag(|s| &mut s.launch_at_login)),
        Field::new("folds", Shape::Flag(|s| &mut s.folds)),
        Field::new(
            "uses_custom_notch_scale",
            Shape::Flag(|s| &mut s.custom_scale_on),
        ),
        Field::new("mac_shortcuts", Shape::Flag(|s| &mut s.mac_shortcuts)),
        Field::new(
            "screenshot_shortcuts",
            Shape::Flag(|s| &mut s.screenshot_shortcuts),
        ),
        Field::new(
            "screenshot_to_desktop",
            Shape::Flag(|s| &mut s.screenshot_to_desktop),
        ),
        Field::new("notch_minimized", Shape::Flag(|s| &mut s.notch_minimized)),
        Field::new("nearby_enabled", Shape::Flag(|s| &mut s.nearby_enabled)),
        Field::new(
            "announce_usage_reset",
            Shape::Flag(|s| &mut s.announce_usage_reset),
        ),
        Field::new(
            "announce_session_limit",
            Shape::Flag(|s| &mut s.announce_session_limit),
        ),
        Field::new(
            "announce_weekly_limit",
            Shape::Flag(|s| &mut s.announce_weekly_limit),
        ),
        Field::new(
            "mute_claude_alerts",
            Shape::Flag(|s| &mut s.mute_claude_alerts),
        ),
        Field::new(
            "mute_codex_alerts",
            Shape::Flag(|s| &mut s.mute_codex_alerts),
        ),
        Field::new(
            "auto_update_check",
            Shape::Flag(|s| &mut s.auto_update_check),
        ),
        Field::new("installer_auto", Shape::Flag(|s| &mut s.installer_auto)),
        Field::new("nearby_alias", Shape::Text(|s| &mut s.nearby_alias)),
        Field::new(
            "nearby_save_folder",
            Shape::Text(|s| &mut s.nearby_save_folder),
        ),
        Field::new(
            "agent_cli_path",
            Shape::FilledText(|s| &mut s.agent_cli_path),
        ),
        Field::new(
            "device_link_relay_url",
            Shape::FilledText(|s| &mut s.device_link_relay_url),
        ),
        Field::new(
            "device_link_relay_admission",
            Shape::FilledText(|s| &mut s.device_link_relay_admission),
        ),
        Field::new(
            "device_mesh_mailbox",
            Shape::FilledText(|s| &mut s.device_mesh_mailbox),
        ),
        Field::new("agent_route", Shape::FilledText(|s| &mut s.agent_route)),
        Field::new(
            "send_default_device",
            Shape::FilledText(|s| &mut s.send_default_device),
        ),
        Field::new("hidden_providers", Shape::List(|s| &mut s.hidden_providers)),
        Field::new("provider_order", Shape::List(|s| &mut s.provider_order)),
        Field::new("tools_off", Shape::List(|s| &mut s.tools_off)),
        Field::new("window_hotkeys", Shape::List(|s| &mut s.window_hotkeys)),
        Field::new("auto_quit_apps", Shape::List(|s| &mut s.auto_quit_apps)),
        Field::new("wheel_tools", Shape::ListIfSet(|s| &mut s.wheel_tools)),
        Field::new(
            "clipboard",
            Shape::Group {
                read: |s, key, value| {
                    s.clipboard.apply(key, value);
                },
                write: |s| {
                    let defaults = ClipboardSettings::new(&H::DEFAULTS.clipboard);
                    write_entries(CLIPBOARD, &s.clipboard, &defaults)
                },
            },
        ),
        Field::new(
            "remote",
            Shape::Group {
                read: |s, key, value| {
                    s.remote.apply(key, value);
                },
                write: |s| {
                    let defaults = RemoteSettings::new(&H::DEFAULTS.remote);
                    write_entries(REMOTE, &s.remote, &defaults)
                },
            },
        ),
        Field::new(
            "hub",
            Shape::Group {
                read: |s, key, value| {
                    s.hub.apply(key, value);
                },
                write: |s| {
                    let defaults = HubSettings::new(&H::DEFAULTS.hub);
                    write_entries(HUB, &s.hub, &defaults)
                },
            },
        ),
        Field::new(
            "switches",
            Shape::Switches {
                slot: |s| &mut s.switches,
                table: H::DEFAULTS.switches,
            },
        ),
        Field::new(
            "positions",
            Shape::Keyed {
                max_entries: MAX_MONITORS,
                max_key_bytes: MAX_KEY_BYTES,
                read: |s, key, value, _| {
                    let position = whole_in(value, 0, i64::from(POSITION_MAX))?;
                    s.positions.insert(key.to_string(), position as u16);
                    Ok(())
                },
                write: |s| {
                    Ok(s.positions
                        .iter()
                        .map(|(key, value)| (key.clone(), Value::from((*value).min(POSITION_MAX))))
                        .collect())
                },
            },
        ),
        Field::new(
            "edges",
            Shape::Keyed {
                max_entries: MAX_MONITORS,
                max_key_bytes: MAX_KEY_BYTES,
                read: |s, key, value, _| {
                    let edge = value.as_str().and_then(Edge::parse);
                    s.edges
                        .insert(key.to_string(), edge.ok_or(ParseError::Malformed)?);
                    Ok(())
                },
                write: |s| {
                    Ok(s.edges
                        .iter()
                        .map(|(key, edge)| (key.clone(), Value::from(edge.as_str())))
                        .collect())
                },
            },
        ),
        Field::new("edge", enum_shape!(edge_default, Edge)),
        Field::new("notch_size", enum_shape!(notch_size, NotchSize)),
        Field::new(
            "notch_surface_style",
            enum_shape!(notch_surface_style, NotchSurfaceStyle),
        ),
        Field::new(
            "color_transition_style",
            enum_shape!(color_transition_style, ColorTransitionStyle),
        ),
        Field::new(
            "launcher_config",
            Shape::FreeText(|s| &mut s.launcher_config),
        ),
        Field::new(
            "launcher_hotkey_conflict",
            Shape::Answer {
                slot: |s| &mut s.launcher_hotkey_conflict,
                allowed: H::HOTKEY_ANSWERS,
            },
        ),
        Field::new(
            "clipboard_hotkey_conflict",
            Shape::Answer {
                slot: |s| &mut s.clipboard_hotkey_conflict,
                allowed: H::HOTKEY_ANSWERS,
            },
        ),
        Field::new(
            "settings_hotkey_conflict",
            Shape::Answer {
                slot: |s| &mut s.settings_hotkey_conflict,
                allowed: H::HOTKEY_ANSWERS,
            },
        ),
        Field::new(
            "screenshot_timer",
            Shape::StoredWord {
                slot: |s| &mut s.screenshot_timer,
                allowed: &SCREENSHOT_TIMERS,
                default: "off",
            },
        ),
        Field::new(
            "wheel_middle_click_conflict",
            Shape::StoredWord {
                slot: |s| &mut s.wheel_middle_click_conflict,
                allowed: &WHEEL_CONFLICT_ANSWERS,
                default: "ask",
            },
        ),
        Field::new(
            "launcher_web_engine",
            Shape::ListedWord {
                slot: |s| &mut s.launcher_web_engine,
                allowed: &WEB_SEARCH_ENGINES,
                omitted: "google",
            },
        ),
        Field::new(
            "launcher_ask_target",
            Shape::ListedWord {
                slot: |s| &mut s.launcher_ask_target,
                allowed: &["inLauncher", "chatgpt", "claude", "off"],
                omitted: "",
            },
        ),
        sound_field!(0),
        sound_field!(1),
        sound_field!(2),
        sound_field!(3),
        Field::new(
            "launcher_hotkey",
            enum_shape!(launcher_hotkey, LauncherHotkey),
        ),
        Field::new(
            "notification_channel",
            enum_shape!(notification_channel, NotificationChannel),
        ),
        Field::new(
            "reset_time_format",
            enum_shape!(reset_time_format, ResetTimeFormat),
        ),
        Field::new("weekly_ring", enum_shape!(weekly_ring, WeeklyRing)),
        Field::new("notch_scope", enum_shape!(notch_scope, NotchScope)),
        Field::new(
            "display_preference",
            Shape::Choice {
                read: |s, text| {
                    if text == FOLLOW_ACTIVE_WINDOW {
                        s.display_preference = None;
                        return true;
                    }
                    is_display_id(text)
                        .then(|| s.display_preference = Some(text.to_string()))
                        .is_some()
                },
                write: |s| s.display_preference.clone(),
            },
        ),
        Field::new("peek_duration", enum_shape!(peek_duration, PeekDuration)),
        Field::new(
            "custom_notch_scale",
            Shape::Scaled {
                slot: |s| &mut s.custom_scale_milli,
                low: CUSTOM_SCALE_MIN,
                high: CUSTOM_SCALE_MAX,
            },
        ),
        Field::new("accent_color", enum_shape!(accent_color, AccentColor)),
        Field::new("language", enum_shape!(language, H::Language)),
        Field::new(
            "watch_limit",
            Shape::Pair {
                other: "critical_limit",
                rules: LIMITS,
                low: |s| &mut s.watch_limit_milli,
                high: |s| &mut s.critical_limit_milli,
            },
        ),
    ];
}
