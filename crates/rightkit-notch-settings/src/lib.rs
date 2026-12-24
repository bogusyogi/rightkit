//! The settings of a Windows notch app: the file, its rules and the copy the running app reads.
//! The host gives its own defaults and names through [`Host`]. Empty on other platforms.
#![cfg(windows)]

mod dock;
mod groups;
mod live;
mod model;
mod schema;
mod words;

pub use groups::{
    ClipboardDefaults, ClipboardSettings, HubDefaults, HubSettings, RemoteDefaults, RemoteSettings,
};
pub use live::Live;
pub use model::{Defaults, Host, PillSettings, TOOLS, clamp_cadence, custom_scale_milli};
pub use rightkit_app_settings::fields::{FileStoreError as StoreError, ParseError};
pub use rightkit_app_settings::{CommandArg as Arg, HubCommand as Command};
pub use rightkit_notch_ui::host::WeeklyRing;
pub use rightkit_notch_ui::layout::Edge;
pub use rightkit_remote_gateway::settings::{
    OWNER_CHECK_MODES, PROTECTED_KEYS, PROTECTED_PREFIXES,
};
pub use schema::{COMMAND_LIMITS, MAX_FILE_BYTES, SCHEMA_VERSION};
pub use words::{
    AccentColor, Anchor, ColorTransitionStyle, LauncherHotkey, MonitorSetting, NotchScope,
    NotchSize, NotchSurfaceStyle, NotificationChannel, PeekDuration, ResetTimeFormat, Word,
    ask_target_of, is_display_id,
};

pub const CADENCE_MIN: u32 = 2;
pub const CADENCE_MAX: u32 = 10;
pub const MAX_MONITORS: usize = 64;
pub const MAX_KEY_BYTES: usize = 256;
pub const POSITION_DEFAULT: u16 = 500;
pub const POSITION_MAX: u16 = 1000;
pub const CUSTOM_SCALE_MIN: u16 = 500;
pub const CUSTOM_SCALE_MAX: u16 = 1500;
