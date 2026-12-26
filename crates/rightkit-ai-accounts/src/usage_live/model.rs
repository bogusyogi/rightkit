//! What a usage reading holds, and the rules read from it. Words are the host's ([`Wording`]).

use crate::usage_windows::{self as windows, CreditBalance, ResetCredits, WindowLabel};
use rightkit_launcher::json::Value;

/// The words and label readings of the host application.
pub trait Wording: Sync {
    fn window_label(&self, label: &WindowLabel) -> String;
    fn group_label(&self, group: &str) -> String;
    fn session_limit_reached(&self) -> String;
    fn limit_reached(&self, label: &str) -> String;
    fn daily_pace_label(&self) -> String;
    fn unlimited(&self) -> String;
    fn status_text(&self, status: Status) -> &'static str;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Codex,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Claude, Provider::Codex];

    /// The provider of a published account row's id, `claude` or `codex`.
    pub fn from_id(id: &str) -> Option<Provider> {
        match id {
            "claude" => Some(Provider::Claude),
            "codex" => Some(Provider::Codex),
            _ => None,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Provider::Claude => 0,
            Provider::Codex => 1,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Codex => "Codex",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Waiting,
    Ok,
    SignIn,
    Expired,
    RateLimited,
    Unavailable,
    Offline,
    AccessDenied,
    NoReading,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LimitWindow {
    pub key: String,
    pub group: Option<String>,
    pub label: String,
    pub fraction: f32,
    pub resets_at: Option<u64>,
    pub unknown: bool,
    pub length: Option<u64>,
}

pub const DAILY_PACE_KEY: &str = "daily_pace";

/// What a spent limit window is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitName<'a> {
    FiveHour,
    Session,
    Weekly,
    /// The window's own label.
    Label(&'a str),
}

impl LimitWindow {
    /// Whether an alert reads the window: the account's own, with a figure still known.
    pub fn is_counted(&self) -> bool {
        !self.unknown && self.group.is_none()
    }

    /// `session` says the session limit was reached, otherwise a longer one.
    pub fn limit_name(&self, session: bool) -> LimitName<'_> {
        match self.key.as_str() {
            _ if session && self.seconds() == Some(5 * 3600) => LimitName::FiveHour,
            _ if session => LimitName::Session,
            "weekly_all" | "secondary" => LimitName::Weekly,
            _ => LimitName::Label(&self.label),
        }
    }

    pub fn is_plan_window(&self) -> bool {
        self.group.is_none()
            && matches!(
                self.key.as_str(),
                "session" | "primary" | "secondary" | "weekly_all" | "credits"
            )
    }

    pub fn is_weekly(&self) -> bool {
        self.group.is_none()
            && self
                .seconds()
                .is_some_and(|seconds| (6 * 86_400..=8 * 86_400).contains(&seconds))
    }

    pub fn seconds(&self) -> Option<u64> {
        match self.key.as_str() {
            "session" => return Some(5 * 3600),
            key if key.starts_with("weekly") => return Some(7 * 24 * 3600),
            _ => {}
        }
        self.length
    }

    /// The used fraction; `None` for a window whose figure is not known.
    pub fn known_fraction(&self) -> Option<f32> {
        (!self.unknown).then_some(self.fraction)
    }

    /// [`Self::pace`] of a window whose figure is known.
    pub fn known_pace(&self, now: u64) -> Option<f64> {
        self.known_fraction().and_then(|_| self.pace(now))
    }

    pub fn pace(&self, now: u64) -> Option<f64> {
        let used = f64::from(self.fraction);
        if !used.is_finite() || used < 0.0 {
            return None;
        }
        let duration = self.seconds().filter(|&seconds| seconds > 0)? as f64;
        let resets_at = self.resets_at.filter(|&at| at > now)?;
        let remaining = ((resets_at - now) as f64 / duration).min(1.0);
        Some((used.min(1.0) - (1.0 - remaining)) * 100.0)
    }
}

pub fn daily_pace(wording: &dyn Wording, weekly: &LimitWindow, now: u64) -> Option<LimitWindow> {
    const DAY: u64 = 86_400;
    const DAYS: u64 = 7;
    let used = f64::from(weekly.fraction);
    if !used.is_finite() || used < 0.0 {
        return None;
    }
    let resets_at = weekly.resets_at?;
    let start = resets_at.checked_sub(DAYS * DAY)?;
    let elapsed = now.saturating_sub(start).min(DAYS * DAY);
    let day = (elapsed / DAY).min(DAYS - 1);
    let allowed = (day + 1) as f64 / DAYS as f64;
    let ends = if day == DAYS - 1 {
        resets_at
    } else {
        start + (day + 1) * DAY
    };
    Some(LimitWindow {
        key: DAILY_PACE_KEY.to_string(),
        group: None,
        label: wording.daily_pace_label(),
        fraction: (used / allowed) as f32,
        resets_at: Some(ends),
        unknown: false,
        length: None,
    })
}

/// A pace in percentage points, rounded for display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pace {
    Deficit(String),
    Reserved(String),
}

pub fn pace_figure(points: f64) -> Pace {
    let magnitude = points.abs();
    let rounded = (magnitude * 10.0).round() / 10.0;
    let text = format!("{rounded:.1}");
    let value = if rounded == 0.0 && magnitude > 0.0 {
        "<0.1"
    } else {
        text.strip_suffix(".0").unwrap_or(&text)
    }
    .to_string();
    if points > 0.0 {
        Pace::Deficit(value)
    } else {
        Pace::Reserved(value)
    }
}

/// How old a reading is, in the unit it is told in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Age {
    Moments,
    Minutes(u64),
    Hours(u64),
    Days(u64),
}

pub fn age(seconds: u64) -> Age {
    match seconds {
        0..=119 => Age::Moments,
        120..=7199 => Age::Minutes(seconds / 60),
        7200..=172_799 => Age::Hours(seconds / 3600),
        _ => Age::Days(seconds / 86_400),
    }
}

/// What a reading's one-line summary says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Summary<'a> {
    LastDesktopReading,
    NoReadingFor(&'a str),
    Status(Status),
}

/// What a short line about a reading can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineState {
    NotConnected,
    NoReading,
    /// The figures, which are current.
    Current,
    /// Nothing to show, and the status says why.
    Failed,
    /// The figures of an earlier reading, with when it was taken if that is known.
    Last(Option<u64>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    pub credits: Option<String>,
    pub plan_until: Option<u64>,
    pub resets: Option<ResetCredits>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub reason: String,
    pub resets_at: Option<u64>,
}

impl Block {
    /// The reset time, while it is still ahead of `now`.
    pub fn until(&self, now: u64) -> Option<u64> {
        self.resets_at.filter(|reset| *reset > now)
    }
}

impl Extras {
    /// The unused resets, when there are any: how many, and the next expiry still ahead of `now`.
    pub fn unused_resets(&self, now: u64) -> Option<(u32, Option<u64>)> {
        let resets = self.resets.as_ref().filter(|resets| resets.available > 0)?;
        Some((
            resets.available,
            resets.next_expiry.filter(|expiry| *expiry > now),
        ))
    }
}

pub(super) fn block_of(wording: &dyn Wording, windows: &[LimitWindow]) -> Option<Block> {
    let own = |w: &&LimitWindow| w.is_plan_window() && w.fraction >= 1.0;
    windows.iter().find(own).map(|w| Block {
        reason: if w.key == "session" || w.key == "primary" {
            wording.session_limit_reached()
        } else {
            wording.limit_reached(&w.label)
        },
        resets_at: w.resets_at,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    pub status: Status,
    pub plan: Option<String>,
    pub windows: Vec<LimitWindow>,
    pub updated: Option<u64>,
    pub block: Option<Block>,
    pub account: Option<String>,
    pub extras: Extras,
    pub source: &'static str,
}

impl Usage {
    /// The first three plain readings (no group, known) as labels with whole percentages.
    pub fn brief(&self) -> Vec<(&str, i32)> {
        self.windows
            .iter()
            .filter(|window| window.group.is_none() && !window.unknown)
            .take(3)
            .map(|window| {
                let percent = (window.fraction * 100.0).round() as i32;
                (window.label.as_str(), percent)
            })
            .collect()
    }

    pub fn line_state(&self) -> LineState {
        let empty = self.brief().is_empty();
        match self.status {
            Status::SignIn => LineState::NotConnected,
            Status::Ok | Status::Waiting if empty => LineState::NoReading,
            Status::Ok => LineState::Current,
            _ if empty => LineState::Failed,
            _ => LineState::Last(self.updated),
        }
    }

    pub const fn waiting() -> Self {
        Self {
            status: Status::Waiting,
            plan: None,
            windows: Vec::new(),
            updated: None,
            block: None,
            account: None,
            extras: Extras {
                credits: None,
                plan_until: None,
                resets: None,
            },
            source: "",
        }
    }

    /// The seconds since the windows shown were read; `None` without windows or a reading.
    pub fn reading_age(&self, now: u64) -> Option<u64> {
        self.updated
            .filter(|_| !self.windows.is_empty())
            .map(|updated| now.saturating_sub(updated))
    }

    /// Whether a reading of this `age` should say how old it is: the last poll did not succeed,
    /// or it is older than `busy_poll_seconds`, for a source polled that often while busy.
    pub fn age_matters(&self, age: u64, busy_poll_seconds: Option<u64>) -> bool {
        self.status != Status::Ok || busy_poll_seconds.is_some_and(|poll| age > poll)
    }

    /// What the summary says, and the age to add when the figures are not current.
    pub fn summary_parts(&self, now: u64) -> (Summary<'_>, Option<u64>) {
        let summary = match (&self.account, self.status) {
            (_, Status::NoReading) if !self.windows.is_empty() => Summary::LastDesktopReading,
            (Some(name), Status::NoReading) => Summary::NoReadingFor(name),
            (_, status) => Summary::Status(status),
        };
        let age = match self.updated {
            Some(updated) if !self.windows.is_empty() => {
                let age = now.saturating_sub(updated);
                (self.status != Status::Ok || age >= 120).then_some(age)
            }
            _ => None,
        };
        (summary, age)
    }

    pub fn headline(&self) -> Option<&LimitWindow> {
        self.windows.iter().find(|w| {
            !w.unknown && (w.key == "session" || w.key == "primary" || w.key == "credits")
        })
    }

    pub fn weekly(&self) -> Option<&LimitWindow> {
        self.windows
            .iter()
            .find(|w| !w.unknown && (w.key == "weekly_all" || w.key == "secondary"))
    }

    pub fn is_stale(&self) -> bool {
        self.status != Status::Ok && !self.windows.is_empty()
    }

    /// The day's pace window, when there is one.
    pub fn daily_pace(&self) -> Option<&LimitWindow> {
        self.windows.iter().find(|w| w.key == DAILY_PACE_KEY)
    }
}

/// The length an English limit label stands for, in seconds: `Weekly limit`, `Monthly limit` or
/// `<count>m|h|d limit`. Readings saved without a length, and labels held as text, carry it only
/// there.
pub(super) fn english_length(label: &str) -> Option<u64> {
    match label {
        "Weekly limit" => return Some(7 * 86_400),
        "Monthly limit" => return Some(30 * 86_400),
        _ => {}
    }
    let body = label.strip_suffix(" limit")?;
    let (count, unit) = body.split_at(body.find(|c: char| !c.is_ascii_digit())?);
    let count: u64 = count.parse().ok()?;
    match unit {
        "m" => Some(count * 60),
        "h" => Some(count * 3600),
        "d" => Some(count * 86_400),
        _ => None,
    }
}

fn label_length(label: &WindowLabel) -> Option<u64> {
    match label {
        WindowLabel::Minutes(count) => Some(count * 60),
        WindowLabel::Hours(count) => Some(count * 3600),
        WindowLabel::Days(count) => Some(count * 86_400),
        WindowLabel::WeeklyLimit => Some(7 * 86_400),
        WindowLabel::MonthlyLimit => Some(30 * 86_400),
        WindowLabel::Other(text) => english_length(text),
        _ => None,
    }
}

pub(super) fn worded(wording: &dyn Wording, found: Vec<windows::LimitWindow>) -> Vec<LimitWindow> {
    found
        .into_iter()
        .map(|window| LimitWindow {
            length: label_length(&window.label),
            key: window.key,
            group: window.group.map(|group| wording.group_label(&group)),
            label: wording.window_label(&window.label),
            fraction: window.fraction,
            resets_at: window.resets_at,
            unknown: window.unknown,
        })
        .collect()
}

pub fn claude_windows(wording: &dyn Wording, root: &Value) -> Vec<LimitWindow> {
    worded(wording, windows::claude_windows(root))
}

pub fn codex_windows(wording: &dyn Wording, root: &Value, now: u64) -> Vec<LimitWindow> {
    worded(wording, windows::codex_windows(root, now))
}

pub fn codex_credits_text(wording: &dyn Wording, root: &Value) -> Option<String> {
    windows::codex_credits(root).map(|credits| match credits {
        CreditBalance::Unlimited => wording.unlimited(),
        CreditBalance::Amount(text) => text,
    })
}

pub fn unknown_past_reset(mut windows: Vec<LimitWindow>, now: u64) -> Vec<LimitWindow> {
    for window in windows
        .iter_mut()
        .filter(|w| w.resets_at.is_some_and(|reset| reset <= now))
    {
        window.fraction = 0.0;
        window.resets_at = None;
        window.unknown = true;
    }
    windows
}

#[cfg(test)]
mod line_tests {
    use super::*;

    fn window(unknown: bool) -> LimitWindow {
        LimitWindow {
            key: "session".to_string(),
            group: None,
            label: "Session".to_string(),
            fraction: 0.5,
            resets_at: Some(3_600),
            unknown,
            length: None,
        }
    }

    #[test]
    fn an_unknown_window_has_no_figure_and_no_pace() {
        assert_eq!(window(true).known_fraction(), None);
        assert_eq!(window(true).known_pace(0), None);
        assert_eq!(window(false).known_fraction(), Some(0.5));
        assert!(window(false).known_pace(0).is_some());
    }

    #[test]
    fn a_line_shows_old_figures_as_old() {
        let mut usage = Usage::waiting();
        assert_eq!(usage.line_state(), LineState::NoReading);
        usage.status = Status::Offline;
        assert_eq!(usage.line_state(), LineState::Failed);
        usage.windows.push(window(false));
        usage.updated = Some(7);
        assert_eq!(usage.line_state(), LineState::Last(Some(7)));
        usage.status = Status::Ok;
        assert_eq!(usage.line_state(), LineState::Current);
    }
}
