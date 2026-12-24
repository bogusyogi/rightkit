//! Which reading goes on which ring of a cell, the text under it, and which gauge is past its
//! limit. The host supplies plain readings and switches; it keeps names and wording.

use crate::layout::{BAND_AMPLE, BAND_CRITICAL, BAND_WATCH, Cell, CellView};

/// A share of a whole as the ring's whole percentage.
pub fn percent(fraction: f32) -> u8 {
    (fraction.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// A cell with a mark and nothing else.
pub fn plain(glyph: &'static str) -> CellView {
    CellView {
        glyph,
        main: None,
        inner: None,
        stale: false,
        problem: false,
        blocked: false,
        band: None,
        provider: false,
        reading: None,
        warn: false,
        burst: Vec::new(),
        badge: None,
        working: false,
        turn: 0,
        pressed_in: false,
    }
}

fn machine(glyph: &'static str, main: Option<f32>, inner: Option<f32>) -> CellView {
    CellView {
        main: main.map(percent),
        inner: inner.map(percent),
        stale: main.is_none(),
        ..plain(glyph)
    }
}

/// Memory over the processor, coloured by the memory's own `memory_band`; the processor alone
/// when memory is unknown.
pub fn processor_cell(
    glyph: &'static str,
    memory: Option<f32>,
    processor: Option<f32>,
    memory_band: Option<u32>,
) -> CellView {
    if memory.is_some() {
        CellView {
            band: memory_band,
            ..machine(glyph, memory, processor)
        }
    } else {
        machine(glyph, processor, None)
    }
}

/// The external disk over the startup disk; without one, the startup disk over `other`.
pub fn disk_cell(
    glyph: &'static str,
    startup: Option<f32>,
    external: Option<f32>,
    other: Option<f32>,
) -> CellView {
    match external {
        Some(_) => machine(glyph, external, startup),
        None => machine(glyph, startup, other),
    }
}

/// An account's usage as shares used.
#[derive(Clone, Copy, Debug, Default)]
pub struct UsageReading {
    pub session: Option<f32>,
    pub weekly: Option<f32>,
    /// The day's pace window, which takes the main ring when there is one.
    pub daily: Option<f32>,
    pub stale: bool,
    pub blocked: bool,
}

/// The host's switches for a usage cell.
#[derive(Clone, Copy, Debug, Default)]
pub struct UsageStyle {
    /// The weekly window takes the main ring.
    pub weekly_headline: bool,
    /// The text under the ring names both windows.
    pub pair: bool,
    /// There is text under the ring.
    pub readings: bool,
}

pub fn usage_cell(glyph: &'static str, usage: UsageReading, style: UsageStyle) -> CellView {
    let value = |role: Option<RingRole>| -> Option<u8> {
        match role? {
            RingRole::Session => usage.session,
            RingRole::Weekly => usage.weekly,
            RingRole::DailyPace => usage.daily,
            _ => None,
        }
        .map(percent)
    };
    let (main_role, inner_role) = usage_roles(usage, style.weekly_headline);
    let (main, inner) = (value(main_role), value(inner_role));
    let reading = style.readings.then(|| match (main, inner) {
        (None, _) => "\u{2014}".to_string(),
        (Some(main), Some(inner)) if style.pair => format!("{main}%/{inner}%"),
        (Some(main), _) => format!("{main}%"),
    });
    CellView {
        main,
        inner,
        stale: usage.stale || main.is_none(),
        blocked: usage.blocked,
        provider: true,
        reading,
        ..plain(glyph)
    }
}

/// A running transfer: its share while `active`, amber while `held`, green once `complete`.
pub fn transfer_cell(
    glyph: &'static str,
    fraction: Option<f32>,
    active: bool,
    problem: bool,
    held: bool,
    complete: bool,
) -> CellView {
    CellView {
        main: fraction.filter(|_| active).map(percent),
        problem,
        band: if held {
            Some(BAND_WATCH)
        } else {
            complete.then_some(BAND_AMPLE)
        },
        ..plain(glyph)
    }
}

/// The fullest of the named gauges that is past its limit, as `(name, percent)`: a spent limit
/// (100), a critical band, or without a band a share of at least `critical_fraction`. A stale
/// reading counts only when its limit is spent.
pub fn worst_past_limit<N>(
    gauges: impl IntoIterator<Item = (N, CellView)>,
    critical_fraction: f32,
) -> Option<(N, u8)> {
    let critical = (critical_fraction * 100.0).round() as u8;
    gauges
        .into_iter()
        .filter_map(|(name, view)| {
            let main = view.main?;
            if view.stale && !view.blocked {
                return None;
            }
            let past = view.blocked
                || match view.band {
                    Some(band) => band == BAND_CRITICAL,
                    None => main >= critical,
                };
            past.then_some((name, if view.blocked { 100 } else { main }))
        })
        .max_by_key(|(_, main)| *main)
}

const PROFILE_ID_START: u32 = 1_000;
const ACCOUNT_ID_START: u32 = 2_000;

/// Which gauge a cell is, and the id the notch knows it by. The mark and the section a click
/// opens are the host's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gauge {
    Cpu,
    Disk,
    Claude,
    Codex,
    /// A further profile, by its place in the list.
    Profile(u8),
    /// A further account ring, by its place in the list.
    Account(u8),
    Send,
    Tools,
}

impl Gauge {
    pub fn id(self) -> u32 {
        match self {
            Gauge::Cpu => 1,
            Gauge::Disk => 2,
            Gauge::Claude => 3,
            Gauge::Codex => 4,
            Gauge::Send => 5,
            Gauge::Tools => 6,
            Gauge::Profile(index) => PROFILE_ID_START + u32::from(index),
            Gauge::Account(index) => ACCOUNT_ID_START + u32::from(index),
        }
    }

    pub fn from_id(id: u32) -> Option<Self> {
        Some(match id {
            1 => Gauge::Cpu,
            2 => Gauge::Disk,
            3 => Gauge::Claude,
            4 => Gauge::Codex,
            5 => Gauge::Send,
            6 => Gauge::Tools,
            id @ PROFILE_ID_START..ACCOUNT_ID_START => {
                Gauge::Profile(u8::try_from(id - PROFILE_ID_START).ok()?)
            }
            id => Gauge::Account(u8::try_from(id.checked_sub(ACCOUNT_ID_START)?).ok()?),
        })
    }

    /// The notch's cell for this gauge, with the host's mark and section.
    pub fn notch_cell(self, glyph: &'static str, section: &'static str) -> Cell {
        Cell::new(self.id(), glyph, section)
    }

    pub fn from_notch_cell(cell: Cell) -> Option<Self> {
        Self::from_id(cell.id)
    }

    /// Whether the gauge shows an account's usage.
    pub fn shows_usage(self) -> bool {
        matches!(
            self,
            Gauge::Claude | Gauge::Codex | Gauge::Profile(_) | Gauge::Account(_)
        )
    }

    /// The place of the live provider (Claude 0, Codex 1) this gauge shows the activity of.
    pub fn provider_slot(self) -> Option<usize> {
        match self {
            Gauge::Claude => Some(0),
            Gauge::Codex => Some(1),
            _ => None,
        }
    }
}

/// What a ring shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingRole {
    Session,
    Weekly,
    DailyPace,
    Memory,
    Processor,
    DiskExternal,
    DiskStartup,
    DiskOther,
}

/// The main ring's and the second ring's roles.
pub type RingRoles = (Option<RingRole>, Option<RingRole>);

/// The roles of a usage cell's rings: the day's pace takes the main ring when there is one, else
/// the weekly window does when `weekly_headline`.
pub fn usage_roles(usage: UsageReading, weekly_headline: bool) -> RingRoles {
    let session = usage.session.map(|_| RingRole::Session);
    let weekly = usage.weekly.map(|_| RingRole::Weekly);
    match weekly {
        _ if usage.daily.is_some() => (Some(RingRole::DailyPace), session),
        Some(_) if weekly_headline => (weekly, session),
        Some(_) => (session, weekly),
        None => (session, None),
    }
}

/// The roles of [`processor_cell`]'s rings.
pub fn processor_roles(memory_known: bool) -> RingRoles {
    if memory_known {
        (Some(RingRole::Memory), Some(RingRole::Processor))
    } else {
        (Some(RingRole::Processor), None)
    }
}

/// The roles of [`disk_cell`]'s rings.
pub fn disk_roles(external: bool) -> RingRoles {
    if external {
        (Some(RingRole::DiskExternal), Some(RingRole::DiskStartup))
    } else {
        (Some(RingRole::DiskStartup), Some(RingRole::DiskOther))
    }
}

/// The band of a memory pressure level (`critical`, `warning`, else ample).
pub fn pressure_band(pressure: &str) -> u32 {
    match pressure {
        "critical" => BAND_CRITICAL,
        "warning" => BAND_WATCH,
        _ => BAND_AMPLE,
    }
}

/// How near a limit a ring is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Ample,
    Watch,
    Critical,
}

/// The severity of one of a cell's rings: a spent limit is critical, the main ring takes the
/// cell's own band when it has one, else the share is held against the two limits (in
/// thousandths).
pub fn ring_severity(
    view: &CellView,
    percent: u8,
    main: bool,
    watch_milli: u16,
    critical_milli: u16,
) -> Severity {
    if view.blocked {
        return Severity::Critical;
    }
    if main && let Some(band) = view.band {
        return match band {
            BAND_CRITICAL => Severity::Critical,
            BAND_WATCH => Severity::Watch,
            _ => Severity::Ample,
        };
    }
    let milli = u16::from(percent) * 10;
    if milli >= critical_milli {
        Severity::Critical
    } else if milli >= watch_milli {
        Severity::Watch
    } else {
        Severity::Ample
    }
}

/// Where the transfer gauge stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferState {
    Problem,
    Held,
    Complete,
    Active,
    Idle,
}

/// The state [`transfer_cell`]'s switches amount to, a problem first.
pub fn transfer_state(problem: bool, held: bool, complete: bool, active: bool) -> TransferState {
    if problem {
        TransferState::Problem
    } else if held {
        TransferState::Held
    } else if complete {
        TransferState::Complete
    } else if active {
        TransferState::Active
    } else {
        TransferState::Idle
    }
}

/// The severity of the transfer gauge, from its cell's band and whether there is a problem.
pub fn transfer_severity(band: Option<u32>, problem: bool) -> Option<Severity> {
    match band {
        Some(BAND_WATCH) => Some(Severity::Watch),
        Some(_) => Some(Severity::Ample),
        None if problem => Some(Severity::Watch),
        None => None,
    }
}

#[cfg(test)]
mod usage_gauge_tests {
    use super::Gauge;

    #[test]
    fn only_account_gauges_show_usage() {
        for gauge in [
            Gauge::Claude,
            Gauge::Codex,
            Gauge::Profile(0),
            Gauge::Account(0),
        ] {
            assert!(gauge.shows_usage(), "{gauge:?}");
        }
        for gauge in [Gauge::Cpu, Gauge::Disk, Gauge::Send, Gauge::Tools] {
            assert!(!gauge.shows_usage(), "{gauge:?}");
        }
    }
}
