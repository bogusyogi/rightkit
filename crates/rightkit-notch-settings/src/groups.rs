//! The groups a settings command changes one key at a time: the remote tools, the hub's limits and
//! the clipboard history, each with its bounds.

use rightkit_app_settings::fields::{listed_or_default, stored_unless};
use rightkit_app_settings::table::{Entry, Rule, apply_entry};
use rightkit_clipboard_history::model::hotkey_valid;
use rightkit_remote_gateway::settings::{
    FOREGROUND_MODES, HARD_AGENT_FOREGROUND_IDLE_SECONDS, HARD_AGENT_FOREGROUND_SECONDS,
    HARD_ASSISTANT_MODEL_CALLS_PER_DAY, HARD_ASSISTANT_SECONDS, HARD_CHAT_READ_MAX_BYTES,
    HARD_CHAT_READ_MAX_TURNS, HARD_CHAT_UNLOCK_MINUTES, HARD_DOCS_MAX_BYTES, HARD_FIND_MAX_RESULTS,
    HARD_IMAGE_MAX_BYTES, HARD_PAYMENTS_CAP_CENTS, HARD_READ_MAX_BYTES, OWNER_CHECK_MODES,
};

use crate::Arg;

/// The host's defaults for [`RemoteSettings`].
#[derive(Debug)]
pub struct RemoteDefaults {
    pub read_max_bytes: u64,
    pub find_max_results: u64,
    pub chat_read_max_turns: u64,
    pub chat_read_max_bytes: u64,
    pub image_max_bytes: u64,
    pub docs_max_bytes: u64,
    pub chat_unlock_minutes: u64,
    pub payments_auto_cap_cents: u64,
    pub payments_month_cap_cents: u64,
    pub phone_read: &'static str,
    pub phone_send: &'static str,
    pub phone_ttl_minutes: u64,
    pub owner_check: &'static str,
    pub agent_foreground_mode: &'static str,
    pub agent_foreground_seconds: u64,
    pub agent_foreground_idle_seconds: u64,
    pub assistant_recent_input_seconds: u64,
    pub assistant_model_calls_per_day: u64,
    pub assistant_escalate_seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteSettings {
    pub roots: Vec<String>,
    pub chat_read: Vec<String>,
    pub blocked_apps: Vec<String>,
    pub form_fill_standing: Vec<String>,
    pub form_fill_profile: Vec<String>,
    pub term_allow: Vec<String>,
    pub term_deny: Vec<String>,
    pub read_max_bytes: u64,
    pub find_max_results: u64,
    pub chat_read_max_turns: u64,
    pub chat_read_max_bytes: u64,
    pub image_max_bytes: u64,
    pub docs_max_bytes: u64,
    pub chat_unlock_minutes: u64,
    pub payments_auto_cap_cents: u64,
    pub payments_month_cap_cents: u64,
    pub login_managers: Vec<String>,
    pub phone_read: &'static str,
    pub phone_send: &'static str,
    pub phone_ttl_minutes: u64,
    pub owner_check: &'static str,
    pub agent_foreground_mode: &'static str,
    pub agent_foreground_seconds: u64,
    pub agent_foreground_idle_seconds: u64,
    pub assistant_recent_input_seconds: u64,
    pub assistant_model_calls_per_day: u64,
    pub assistant_escalate_seconds: u64,
    pub assistant_quiet_hours: Vec<String>,
    pub file_index_whole_disk: bool,
    pub file_index_volumes: Vec<String>,
    pub file_index_excludes: Option<Vec<String>>,
}

impl RemoteSettings {
    const MAX_LIST: usize = 16;
    const MAX_ITEM_BYTES: usize = 512;

    pub const fn new(defaults: &RemoteDefaults) -> Self {
        Self {
            roots: Vec::new(),
            chat_read: Vec::new(),
            blocked_apps: Vec::new(),
            form_fill_standing: Vec::new(),
            form_fill_profile: Vec::new(),
            term_allow: Vec::new(),
            term_deny: Vec::new(),
            read_max_bytes: defaults.read_max_bytes,
            find_max_results: defaults.find_max_results,
            chat_read_max_turns: defaults.chat_read_max_turns,
            chat_read_max_bytes: defaults.chat_read_max_bytes,
            image_max_bytes: defaults.image_max_bytes,
            docs_max_bytes: defaults.docs_max_bytes,
            chat_unlock_minutes: defaults.chat_unlock_minutes,
            payments_auto_cap_cents: defaults.payments_auto_cap_cents,
            payments_month_cap_cents: defaults.payments_month_cap_cents,
            login_managers: Vec::new(),
            phone_read: defaults.phone_read,
            phone_send: defaults.phone_send,
            phone_ttl_minutes: defaults.phone_ttl_minutes,
            owner_check: defaults.owner_check,
            agent_foreground_mode: defaults.agent_foreground_mode,
            agent_foreground_seconds: defaults.agent_foreground_seconds,
            agent_foreground_idle_seconds: defaults.agent_foreground_idle_seconds,
            assistant_recent_input_seconds: defaults.assistant_recent_input_seconds,
            assistant_model_calls_per_day: defaults.assistant_model_calls_per_day,
            assistant_escalate_seconds: defaults.assistant_escalate_seconds,
            assistant_quiet_hours: Vec::new(),
            file_index_whole_disk: false,
            file_index_volumes: Vec::new(),
            file_index_excludes: None,
        }
    }

    pub fn apply(&mut self, key: &str, value: &Arg) -> bool {
        apply_entry(REMOTE, self, key, value)
    }
}

macro_rules! list {
    ($key:literal, $field:ident) => {
        Entry::new(
            $key,
            Rule::List {
                slot: |s| &mut s.$field,
                max_items: RemoteSettings::MAX_LIST,
                max_item_bytes: RemoteSettings::MAX_ITEM_BYTES,
            },
        )
    };
}

macro_rules! count64 {
    ($key:literal, $field:ident, $low:expr, $high:expr) => {
        Entry::new(
            $key,
            Rule::Count64 {
                slot: |s| &mut s.$field,
                low: $low,
                high: $high as u32,
            },
        )
    };
}

macro_rules! count32 {
    ($key:literal, $field:ident, $low:expr, $high:expr) => {
        Entry::new(
            $key,
            Rule::Count32 {
                slot: |s| &mut s.$field,
                low: $low,
                high: $high,
            },
        )
    };
}

macro_rules! word {
    ($key:literal, $field:ident, $allowed:expr) => {
        Entry::new(
            $key,
            Rule::Word {
                slot: |s| &mut s.$field,
                allowed: $allowed,
            },
        )
    };
}

pub(crate) const REMOTE: &[Entry<RemoteSettings>] = &[
    list!("remoteRoots", roots),
    list!("remoteChatRead", chat_read),
    list!("remoteBlockedApps", blocked_apps),
    list!("remoteFormFillStanding", form_fill_standing),
    list!("remoteFormFillProfile", form_fill_profile),
    list!("remoteFormFillLoginManagers", login_managers),
    list!("remoteTermAllow", term_allow),
    list!("remoteTermDeny", term_deny),
    list!("assistantQuietHours", assistant_quiet_hours),
    list!("hubFileIndexVolumes", file_index_volumes),
    Entry::new(
        "hubFileIndexExcludes",
        Rule::ListIfSet {
            slot: |s| &mut s.file_index_excludes,
            max_items: RemoteSettings::MAX_LIST,
            max_item_bytes: RemoteSettings::MAX_ITEM_BYTES,
        },
    ),
    Entry::new(
        "hubFileIndexWholeDisk",
        Rule::Flag(|s| &mut s.file_index_whole_disk),
    ),
    count64!("remoteReadMaxBytes", read_max_bytes, 1, HARD_READ_MAX_BYTES),
    count64!(
        "remoteFindMaxResults",
        find_max_results,
        1,
        HARD_FIND_MAX_RESULTS
    ),
    count64!(
        "remoteChatReadMaxTurns",
        chat_read_max_turns,
        1,
        HARD_CHAT_READ_MAX_TURNS
    ),
    count64!(
        "remoteChatReadMaxBytes",
        chat_read_max_bytes,
        1,
        HARD_CHAT_READ_MAX_BYTES
    ),
    count64!(
        "remoteImageMaxBytes",
        image_max_bytes,
        1,
        HARD_IMAGE_MAX_BYTES
    ),
    count64!("remoteDocsMaxBytes", docs_max_bytes, 1, HARD_DOCS_MAX_BYTES),
    count64!(
        "chatUnlockMinutes",
        chat_unlock_minutes,
        0,
        HARD_CHAT_UNLOCK_MINUTES
    ),
    count64!(
        "remoteFormFillPaymentsAutoCapCents",
        payments_auto_cap_cents,
        0,
        HARD_PAYMENTS_CAP_CENTS
    ),
    count64!(
        "remoteFormFillPaymentsMonthCapCents",
        payments_month_cap_cents,
        0,
        HARD_PAYMENTS_CAP_CENTS
    ),
    count64!("devicePhoneReceiveTtlMinutes", phone_ttl_minutes, 1, 1440),
    count64!(
        "agentForegroundSeconds",
        agent_foreground_seconds,
        1,
        HARD_AGENT_FOREGROUND_SECONDS
    ),
    count64!(
        "agentForegroundIdleSeconds",
        agent_foreground_idle_seconds,
        30,
        HARD_AGENT_FOREGROUND_IDLE_SECONDS
    ),
    count64!(
        "assistantRecentInputSeconds",
        assistant_recent_input_seconds,
        1,
        HARD_ASSISTANT_SECONDS
    ),
    count64!(
        "assistantModelCallsPerDay",
        assistant_model_calls_per_day,
        1,
        HARD_ASSISTANT_MODEL_CALLS_PER_DAY
    ),
    count64!(
        "assistantEscalateSeconds",
        assistant_escalate_seconds,
        1,
        HARD_ASSISTANT_SECONDS
    ),
    word!("devicePhoneRead", phone_read, &["allow", "deny"]),
    word!("devicePhoneSend", phone_send, &["allow", "ask", "deny"]),
    word!("ownerCheck", owner_check, &OWNER_CHECK_MODES),
    word!(
        "agentForegroundMode",
        agent_foreground_mode,
        &FOREGROUND_MODES
    ),
];

/// The host's defaults for [`HubSettings`].
#[derive(Debug)]
pub struct HubDefaults {
    pub cpu_percent: u32,
    pub minutes: u32,
    pub footprint_mb: u32,
    pub threads: u32,
    pub write_mb_per_hour: u32,
    pub engine_memory_cap_mb: u32,
    pub membrane_memory_cap_mb: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubSettings {
    pub cpu_percent: u32,
    pub minutes: u32,
    pub footprint_mb: u32,
    pub threads: u32,
    pub write_mb_per_hour: u32,
    pub engine_memory_cap_mb: u32,
    pub membrane_memory_cap_mb: u32,
}

impl HubSettings {
    pub const fn new(defaults: &HubDefaults) -> Self {
        Self {
            cpu_percent: defaults.cpu_percent,
            minutes: defaults.minutes,
            footprint_mb: defaults.footprint_mb,
            threads: defaults.threads,
            write_mb_per_hour: defaults.write_mb_per_hour,
            engine_memory_cap_mb: defaults.engine_memory_cap_mb,
            membrane_memory_cap_mb: defaults.membrane_memory_cap_mb,
        }
    }

    pub fn apply(&mut self, key: &str, value: &Arg) -> bool {
        apply_entry(HUB, self, key, value)
    }
}

pub(crate) const HUB: &[Entry<HubSettings>] = &[
    count32!("hubWatchdogCpuPercent", cpu_percent, 1, 1000),
    count32!("hubWatchdogMinutes", minutes, 1, 60),
    count32!("hubWatchdogFootprintMb", footprint_mb, 1, 65_536),
    count32!("hubWatchdogThreads", threads, 1, 10_000),
    count32!("hubWatchdogWriteMbPerHour", write_mb_per_hour, 1, 1_048_576),
    count32!("engineMemoryCapMb", engine_memory_cap_mb, 512, 65_536),
    count32!("membraneMemoryCapMb", membrane_memory_cap_mb, 512, 65_536),
];

/// The host's defaults for [`ClipboardSettings`].
#[derive(Debug)]
pub struct ClipboardDefaults {
    pub hotkey: &'static str,
    pub max_items: u32,
    pub max_mb: u32,
    pub max_age_days: u32,
    pub screenshot_hours: u32,
}

pub const CLIPBOARD_CARD_SIZES: [&str; 3] = ["small", "medium", "large"];
pub const CLIPBOARD_PLACEMENTS: [&str; 2] = ["notch", "bottom"];
pub const CLIPBOARD_PASTE_MODES: [&str; 2] = ["paste", "copy"];

/// The password managers whose copies are not kept unless the user says otherwise.
const EXCLUDED_APPS: [&str; 9] = [
    "1password.exe",
    "bitwarden.exe",
    "keepassxc.exe",
    "keepass.exe",
    "lastpass.exe",
    "dashlane.exe",
    "enpass.exe",
    "nordpass.exe",
    "roboform.exe",
];

/// The terminals that are pasted into with Ctrl+Shift+V.
const SHIFT_PASTE_APPS: [&str; 4] = [
    "windowsterminal.exe",
    "wezterm-gui.exe",
    "alacritty.exe",
    "kitty.exe",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardSettings {
    pub hotkey: String,
    pub card_size: String,
    pub placement: String,
    pub paste_mode: String,
    pub max_items: u32,
    pub max_mb: u32,
    pub max_age_days: u32,
    pub screenshot_hours: u32,
    pub excluded_apps: Option<Vec<String>>,
    pub shift_paste_apps: Option<Vec<String>>,
    default_hotkey: &'static str,
}

impl ClipboardSettings {
    pub const fn new(defaults: &ClipboardDefaults) -> Self {
        Self {
            hotkey: String::new(),
            card_size: String::new(),
            placement: String::new(),
            paste_mode: String::new(),
            max_items: defaults.max_items,
            max_mb: defaults.max_mb,
            max_age_days: defaults.max_age_days,
            screenshot_hours: defaults.screenshot_hours,
            excluded_apps: None,
            shift_paste_apps: None,
            default_hotkey: defaults.hotkey,
        }
    }

    pub fn hotkey(&self) -> &str {
        if self.hotkey.is_empty() {
            self.default_hotkey
        } else {
            &self.hotkey
        }
    }

    pub fn card_size(&self) -> &str {
        if self.card_size.is_empty() {
            "medium"
        } else {
            &self.card_size
        }
    }

    pub fn placement(&self) -> &str {
        if self.placement.is_empty() {
            "notch"
        } else {
            &self.placement
        }
    }

    pub fn paste_mode(&self) -> &str {
        if self.paste_mode.is_empty() {
            "paste"
        } else {
            &self.paste_mode
        }
    }

    /// The history strip sits at the bottom of the screen, not under the notch.
    pub fn at_bottom(&self) -> bool {
        self.placement() == "bottom"
    }

    /// Choosing an item only copies it; nothing is pasted.
    pub fn copies_only(&self) -> bool {
        self.paste_mode() == "copy"
    }

    pub fn excluded(&self) -> Vec<String> {
        listed_or_default(&self.excluded_apps, &EXCLUDED_APPS)
    }

    pub fn shift_paste(&self) -> Vec<String> {
        listed_or_default(&self.shift_paste_apps, &SHIFT_PASTE_APPS)
    }

    pub fn apply(&mut self, key: &str, value: &Arg) -> bool {
        apply_entry(CLIPBOARD, self, key, value)
    }
}

pub(crate) const CLIPBOARD: &[Entry<ClipboardSettings>] = &[
    Entry::new(
        "clipboardHotkey",
        Rule::Text {
            slot: |s| &mut s.hotkey,
            set: |s, text| {
                let text = text.trim().to_ascii_lowercase();
                if !hotkey_valid(&text) {
                    return false;
                }
                s.hotkey = stored_unless(&text, s.default_hotkey);
                true
            },
        },
    ),
    Entry::new(
        "clipboardCardSize",
        Rule::StoredWord {
            slot: |s| &mut s.card_size,
            allowed: &CLIPBOARD_CARD_SIZES,
            default: "medium",
        },
    ),
    Entry::new(
        "clipboardStripPlacement",
        Rule::StoredWord {
            slot: |s| &mut s.placement,
            allowed: &CLIPBOARD_PLACEMENTS,
            default: "notch",
        },
    ),
    Entry::new(
        "clipboardPasteMode",
        Rule::StoredWord {
            slot: |s| &mut s.paste_mode,
            allowed: &CLIPBOARD_PASTE_MODES,
            default: "paste",
        },
    ),
    count32!("clipboardMaxItems", max_items, 50, 5000),
    count32!("clipboardMaxMB", max_mb, 20, 4096),
    count32!("clipboardMaxAgeDays", max_age_days, 0, 365),
    count32!("clipboardScreenshotHours", screenshot_hours, 0, 720),
    Entry::new(
        "clipboardExcludedApps",
        Rule::CustomList {
            slot: |s| &mut s.excluded_apps,
            default: &EXCLUDED_APPS,
        },
    ),
    Entry::new(
        "clipboardShiftPasteApps",
        Rule::CustomList {
            slot: |s| &mut s.shift_paste_apps,
            default: &SHIFT_PASTE_APPS,
        },
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Host;
    use crate::testhost::Test;

    #[test]
    fn the_strip_and_a_paste_follow_the_stored_words() {
        let mut clip = ClipboardSettings::new(&Test::DEFAULTS.clipboard);
        assert!(!clip.at_bottom() && !clip.copies_only());
        clip.apply("clipboardStripPlacement", &Arg::Text("bottom".to_string()));
        clip.apply("clipboardPasteMode", &Arg::Text("copy".to_string()));
        assert!(clip.at_bottom() && clip.copies_only());
    }
}
