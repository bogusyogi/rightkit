//! The words the settings file stores for each choice, and the small rules they carry.

use std::fmt::Debug;

use crate::MAX_KEY_BYTES;

/// A choice stored as a word. A host gives one for its interface languages.
pub trait Word: Copy + Eq + Debug + Send + Sync + 'static {
    fn parse(text: &str) -> Option<Self>;
    fn as_str(self) -> &'static str;
}

macro_rules! words {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $word:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $word),+
                }
            }

            pub fn parse(text: &str) -> Option<Self> {
                match text {
                    $($word => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

words!(
    /// The corner a monitor's notch is anchored to.
    Anchor {
        TopLeft = "top-left",
        TopRight = "top-right",
        BottomLeft = "bottom-left",
        BottomRight = "bottom-right",
    }
);

words!(NotchSize {
    Small = "small",
    Medium = "medium",
    Large = "large",
});

words!(NotchSurfaceStyle {
    Glass = "glass",
    DarkGlass = "darkGlass",
    Solid = "solid",
});

words!(ColorTransitionStyle {
    HardStep = "hardStep",
    Ramp = "ramp",
});

words!(LauncherHotkey {
    AltSpace = "altSpace",
    CtrlSpace = "ctrlSpace",
});

words!(NotificationChannel {
    Notch = "notch",
    Mac = "mac",
});

words!(PeekDuration {
    Brief = "brief",
    Standard = "standard",
    Long = "long",
});

words!(ResetTimeFormat {
    Automatic = "automatic",
    Remaining = "remaining",
});

words!(NotchScope {
    MainDisplay = "mainDisplay",
    AllDisplays = "allDisplays",
});

words!(
    /// The accent choice. The stored word names the choice; the colour drawn for it is the host's.
    AccentColor {
        System = "system",
        Pink = "ff33e1",
        Red = "eb4236",
        Orange = "eb8436",
        Yellow = "ffd400",
        Green = "00ff88",
        Teal = "00e5cc",
        Blue = "36a8eb",
        Indigo = "6c5ce7",
        Purple = "b026ff",
        OffWhite = "f7f6f5",
    }
);

impl NotchSize {
    pub fn scale(self) -> f32 {
        match self {
            NotchSize::Small => 0.8,
            NotchSize::Medium => 1.0,
            NotchSize::Large => 1.25,
        }
    }
}

impl NotchSurfaceStyle {
    /// The style a host's generated default names; `dark-glass` is read as `darkGlass`, and any
    /// other word is solid.
    pub const fn from_default(text: &str) -> Self {
        const fn same(a: &str, b: &str) -> bool {
            let (a, b) = (a.as_bytes(), b.as_bytes());
            if a.len() != b.len() {
                return false;
            }
            let mut i = 0;
            while i < a.len() {
                if a[i] != b[i] {
                    return false;
                }
                i += 1;
            }
            true
        }
        if same(text, "glass") {
            Self::Glass
        } else if same(text, "darkGlass") || same(text, "dark-glass") {
            Self::DarkGlass
        } else {
            Self::Solid
        }
    }
}

impl PeekDuration {
    pub fn seconds(self) -> u64 {
        match self {
            PeekDuration::Brief => 3,
            PeekDuration::Standard => 5,
            PeekDuration::Long => 10,
        }
    }
}

/// The delays a screenshot can be taken after, in seconds; `off` is stored as empty.
pub const SCREENSHOT_TIMERS: [&str; 4] = ["off", "3", "5", "10"];
/// The answers to another program holding the middle click; `ask` is stored as empty.
pub const WHEEL_CONFLICT_ANSWERS: [&str; 3] = ["ask", "override", "standDown"];
pub const WEB_SEARCH_ENGINES: [&str; 3] = ["google", "bing", "duckduckgo"];
/// Where a launcher question can be sent.
pub const ASK_TARGETS: [&str; 3] = ["inLauncher", "chatgpt", "off"];
/// The display choice that names no display.
pub const FOLLOW_ACTIVE_WINDOW: &str = "followActiveWindow";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorSetting {
    pub enabled: bool,
    pub anchor: Anchor,
}

impl MonitorSetting {
    pub const DEFAULT: Self = Self {
        enabled: true,
        anchor: Anchor::TopRight,
    };
}

/// Whether `text` names a Windows display device.
pub fn is_display_id(text: &str) -> bool {
    text.starts_with(r"\\.\") && text.len() <= MAX_KEY_BYTES
}

/// Where a launcher question goes. Nothing stored, or `claude` from an earlier build, is the
/// host's default; an unknown word is off.
pub fn ask_target_of(stored: &str, default: &'static str) -> &'static str {
    match stored {
        "inLauncher" => "inLauncher",
        "chatgpt" => "chatgpt",
        "off" => "off",
        "" | "claude" => default,
        _ => "off",
    }
}
