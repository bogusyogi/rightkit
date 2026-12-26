//! The kinds of card a notch raises and their rules: how long each stays, which sound it has and
//! when it is heard, what a press on it does, and which asks go first. The words, the drawing and
//! the effects are the host's.

use crate::{Event, Meter};

/// Seconds a reset card stays.
pub const RESET_SECONDS: u64 = 5;
/// Seconds a limit, drive or clipboard card stays.
pub const LIMIT_SECONDS: u64 = 6;
/// Seconds a card that wants an answer or an action stays.
pub const ANSWER_SECONDS: u64 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Reset,
    SessionLimitReached,
    WeeklyLimitReached,
    Finished,
    Blocked,
    DriveFilling,
    DriveFull,
    DriveHealth,
    Clipboard,
    ClipboardOff,
    Answer,
    HubLatched,
    EngineStalled,
    EnginePaused,
}

/// The sound a card asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chime {
    Finished,
    Blocked,
    Notice,
    Attention,
}

/// A switch of the person's that decides whether a sound is heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundSwitch {
    Notifications,
    SessionEnd,
    UsageReset,
    LimitReached,
    DriveAlert,
}

/// What the button of a card does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    OpenStorage,
    OpenSettings,
    RetryHub,
    RestartEngine,
}

/// The asks that hold the surface, first shown first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AskSlot {
    Pairing,
    Approval,
    Wheel,
    Key,
    Plugin,
    AgentRun,
}

impl Kind {
    /// The name in the host's log.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Reset => "reset",
            Kind::SessionLimitReached => "session_limit",
            Kind::WeeklyLimitReached => "weekly_limit",
            Kind::Finished => "agent_finished",
            Kind::Blocked => "agent_blocked",
            Kind::DriveFilling => "drive_filling",
            Kind::DriveFull => "drive_full",
            Kind::DriveHealth => "drive_health",
            Kind::Clipboard => "clipboard",
            Kind::ClipboardOff => "clipboard_off",
            Kind::Answer => "agent_answer",
            Kind::HubLatched => "hub_latched",
            Kind::EngineStalled => "engine_stalled",
            Kind::EnginePaused => "engine_paused",
        }
    }

    /// How long the card stays; `peek` is the person's choice for a finished or blocked session.
    pub fn seconds(self, peek: impl FnOnce() -> u64) -> u64 {
        match self {
            Kind::Reset => RESET_SECONDS,
            Kind::Finished | Kind::Blocked => peek(),
            Kind::SessionLimitReached
            | Kind::WeeklyLimitReached
            | Kind::DriveFilling
            | Kind::DriveFull
            | Kind::DriveHealth
            | Kind::Clipboard
            | Kind::ClipboardOff => LIMIT_SECONDS,
            Kind::Answer | Kind::HubLatched | Kind::EngineStalled | Kind::EnginePaused => {
                ANSWER_SECONDS
            }
        }
    }

    pub fn chime(self) -> Chime {
        match self {
            Kind::Finished => Chime::Finished,
            Kind::Blocked => Chime::Blocked,
            Kind::Reset
            | Kind::DriveFilling
            | Kind::DriveFull
            | Kind::DriveHealth
            | Kind::Clipboard
            | Kind::ClipboardOff
            | Kind::Answer => Chime::Notice,
            Kind::HubLatched
            | Kind::EngineStalled
            | Kind::EnginePaused
            | Kind::SessionLimitReached
            | Kind::WeeklyLimitReached => Chime::Attention,
        }
    }

    /// Whether the card's sound is wanted. A reset card with its own notice is a threshold
    /// crossing, which is silent.
    pub fn audible(self, has_notice: bool, on: impl FnOnce(SoundSwitch) -> bool) -> bool {
        match self {
            Kind::Finished | Kind::Blocked => on(SoundSwitch::SessionEnd),
            Kind::Reset => !has_notice && on(SoundSwitch::UsageReset),
            Kind::SessionLimitReached | Kind::WeeklyLimitReached => on(SoundSwitch::LimitReached),
            Kind::DriveFilling | Kind::DriveFull | Kind::DriveHealth => on(SoundSwitch::DriveAlert),
            Kind::Clipboard
            | Kind::ClipboardOff
            | Kind::Answer
            | Kind::HubLatched
            | Kind::EngineStalled
            | Kind::EnginePaused => false,
        }
    }

    pub fn is_drive(self) -> bool {
        matches!(
            self,
            Kind::DriveFilling | Kind::DriveFull | Kind::DriveHealth
        )
    }

    pub fn is_limit(self) -> bool {
        matches!(self, Kind::SessionLimitReached | Kind::WeeklyLimitReached)
    }

    /// Whether the card is about one provider's usage or sessions.
    pub fn about_provider(self) -> bool {
        matches!(
            self,
            Kind::Reset
                | Kind::SessionLimitReached
                | Kind::WeeklyLimitReached
                | Kind::Finished
                | Kind::Blocked
        )
    }

    /// The kind and level an accessibility tree names a showing card by. Both drive levels are
    /// `drive_full`, told apart by the level.
    pub fn tree_mark(self) -> (&'static str, &'static str) {
        match self {
            Kind::Reset => ("reset", ""),
            Kind::SessionLimitReached => ("session_limit_reached", ""),
            Kind::WeeklyLimitReached => ("weekly_limit_reached", ""),
            Kind::Finished => ("finished", ""),
            Kind::Blocked => ("blocked", ""),
            Kind::DriveFilling => ("drive_full", "70"),
            Kind::DriveFull => ("drive_full", "90"),
            Kind::DriveHealth => ("drive_health", ""),
            Kind::Clipboard => ("clipboard", ""),
            Kind::ClipboardOff => ("clipboard_off", ""),
            Kind::Answer => ("answer", ""),
            Kind::HubLatched => ("hub_latched", ""),
            Kind::EngineStalled => ("engine_stalled", ""),
            Kind::EnginePaused => ("engine_paused", ""),
        }
    }

    pub fn press(self) -> Option<Press> {
        match self {
            _ if self.is_drive() => Some(Press::OpenStorage),
            Kind::ClipboardOff => Some(Press::OpenSettings),
            Kind::HubLatched => Some(Press::RetryHub),
            Kind::EngineStalled | Kind::EnginePaused => Some(Press::RestartEngine),
            _ => None,
        }
    }

    /// Whether the card is delivered while notifications are off and is never left out as a
    /// repeated toast: one the person asked to `preview`, or one about the app itself (its
    /// clipboard history, hub or engine).
    pub fn always_delivered(self, preview: bool) -> bool {
        preview
            || matches!(
                self,
                Kind::Clipboard
                    | Kind::ClipboardOff
                    | Kind::HubLatched
                    | Kind::EngineStalled
                    | Kind::EnginePaused
            )
    }

    /// Whether a press on the card's body goes to the session that finished. Only a Claude
    /// session's process is known.
    pub fn focuses_session(self, claude: bool, preview: bool) -> bool {
        self == Kind::Finished && claude && !preview
    }
}

/// A usage event as the card it becomes.
#[derive(Clone, Debug, PartialEq)]
pub enum Raised {
    /// A threshold crossing, shown as a [`Kind::Reset`] card with its own notice; `full` when
    /// the limit is spent.
    Crossed {
        full: bool,
        used: u32,
        label: String,
        resets_at: Option<u64>,
    },
    Reset {
        label: String,
        resets_at: Option<u64>,
    },
    /// `window` indexes the reading's meters.
    Limit { kind: Kind, window: usize },
}

/// What a raised event's card says; the host words it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Says {
    /// The kind's own words.
    Kind,
    /// A threshold was crossed; `full` when the limit is spent.
    Crossed { full: bool, used: u32 },
    /// The meter at `meter` in the reading is at its limit.
    Spent { meter: usize },
}

/// The card a raised event becomes.
#[derive(Clone, Debug, PartialEq)]
pub struct RaisedCard {
    pub kind: Kind,
    /// The label of the window the event is about.
    pub window: String,
    pub resets_at: Option<u64>,
    pub says: Says,
}

impl Raised {
    /// The card this becomes; `meters` are those of the reading the event came from. A crossed
    /// threshold is a [`Kind::Reset`] card with its own words.
    pub fn card(self, meters: &[Meter<'_>]) -> RaisedCard {
        match self {
            Raised::Crossed {
                full,
                used,
                label,
                resets_at,
            } => RaisedCard {
                kind: Kind::Reset,
                window: label,
                resets_at,
                says: Says::Crossed { full, used },
            },
            Raised::Reset { label, resets_at } => RaisedCard {
                kind: Kind::Reset,
                window: label,
                resets_at,
                says: Says::Kind,
            },
            Raised::Limit { kind, window } => {
                let meter = meters.get(window);
                RaisedCard {
                    kind,
                    window: meter.map_or_else(String::new, |meter| meter.label.to_string()),
                    resets_at: meter.and_then(|meter| meter.resets_at),
                    says: Says::Spent { meter: window },
                }
            }
        }
    }
}

/// The cards for a watcher's events. A reset the person did not ask to have announced has no card;
/// `sound` is played for it when both notifications and the reset sound are on.
pub fn raised(
    events: Vec<Event>,
    announce_reset: bool,
    on: impl Fn(SoundSwitch) -> bool,
    mut sound: impl FnMut(Chime),
) -> Vec<Raised> {
    let mut out = Vec::new();
    for event in events {
        match event {
            Event::Crossed {
                threshold,
                used,
                label,
                resets_at,
            } => out.push(Raised::Crossed {
                full: threshold >= crate::FULL_PERCENT,
                used,
                label,
                resets_at,
            }),
            Event::Reset { label, resets_at } => {
                if announce_reset {
                    out.push(Raised::Reset { label, resets_at });
                } else if on(SoundSwitch::Notifications) && on(SoundSwitch::UsageReset) {
                    sound(Kind::Reset.chime());
                }
            }
            Event::LimitReached { window, session } => out.push(Raised::Limit {
                kind: if session {
                    Kind::SessionLimitReached
                } else {
                    Kind::WeeklyLimitReached
                },
                window,
            }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_apps_own_notices_and_previews_outlast_the_switch() {
        for kind in [
            Kind::Clipboard,
            Kind::ClipboardOff,
            Kind::HubLatched,
            Kind::EngineStalled,
            Kind::EnginePaused,
        ] {
            assert!(kind.always_delivered(false));
        }
        assert!(!Kind::Reset.always_delivered(false));
        assert!(!Kind::Answer.always_delivered(false));
        assert!(Kind::Reset.always_delivered(true));
    }

    #[test]
    fn a_raised_event_names_its_window_and_what_to_say() {
        let meters = [Meter {
            key: "session",
            label: "5h limit",
            fraction: 1.0,
            resets_at: Some(9),
            weekly: false,
            counted: true,
        }];
        let crossed = Raised::Crossed {
            full: false,
            used: 80,
            label: "Week".to_string(),
            resets_at: None,
        }
        .card(&meters);
        assert_eq!(crossed.kind, Kind::Reset);
        assert_eq!(crossed.window, "Week");
        assert_eq!(
            crossed.says,
            Says::Crossed {
                full: false,
                used: 80
            }
        );
        let limit = Raised::Limit {
            kind: Kind::SessionLimitReached,
            window: 0,
        }
        .card(&meters);
        assert_eq!(limit.window, "5h limit");
        assert_eq!(limit.resets_at, Some(9));
        assert_eq!(limit.says, Says::Spent { meter: 0 });
    }

    #[test]
    fn a_shown_card_is_named_by_kind_and_level() {
        assert_eq!(Kind::DriveFilling.tree_mark(), ("drive_full", "70"));
        assert_eq!(Kind::DriveFull.tree_mark(), ("drive_full", "90"));
        assert_eq!(
            Kind::SessionLimitReached.tree_mark(),
            ("session_limit_reached", "")
        );
        assert!(Kind::Blocked.about_provider());
        assert!(!Kind::Answer.about_provider());
    }
}
