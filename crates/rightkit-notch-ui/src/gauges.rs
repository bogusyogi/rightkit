//! Which reading goes on which ring of a cell, the text under it, and which gauge is past its
//! limit. The host supplies plain readings and switches; it keeps names and wording.

use crate::layout::{BAND_AMPLE, BAND_CRITICAL, BAND_WATCH, CellView};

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
    let session = usage.session.map(percent);
    let weekly = usage.weekly.map(percent);
    let daily = usage.daily.map(percent);
    let (main, inner) = match weekly {
        _ if daily.is_some() => (daily, session),
        Some(weekly) if style.weekly_headline => (Some(weekly), session),
        Some(weekly) => (session, Some(weekly)),
        None => (session, None),
    };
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
