//! Decides when a provider's usage meters are worth telling someone about. The application words the events, and keeps
//! its own record of which limits it has already announced.

pub mod levels;
pub mod plugin_asks;
pub mod queue;
pub mod sessions;
pub mod toasts;

use std::collections::BTreeMap;

const WARN_PERCENT: u8 = 80;
const FULL_PERCENT: u8 = 100;

#[derive(Clone, Copy, Debug)]
pub struct Meter<'a> {
    pub key: &'a str,
    pub label: &'a str,
    pub fraction: f32,
    pub resets_at: Option<u64>,
    pub weekly: bool,
    /// False for a meter that is unknown or only a part of another one.
    pub counted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Crossed {
        threshold: u8,
        used: u32,
        label: String,
        resets_at: Option<u64>,
    },
    Reset {
        label: String,
        resets_at: Option<u64>,
    },
    LimitReached {
        /// Index into the meters given to `observe`.
        window: usize,
        session: bool,
    },
}

#[derive(Clone, Copy, Debug)]
struct ResetState {
    fraction: f32,
    resets_at: Option<u64>,
    peak: f32,
    last_alerted: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Tracked {
    seeded: bool,
    exhausted: bool,
    resets_at: Option<u64>,
}

/// What has been seen of one provider. The first sight of anything only records it.
#[derive(Default)]
pub struct Watcher {
    reset: Option<ResetState>,
    limits: BTreeMap<String, Tracked>,
    crossed: Option<u8>,
}

impl Watcher {
    /// Forgets everything, for a reading too old to compare against.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn observe(
        &mut self,
        headline: Option<Meter<'_>>,
        meters: &[Meter<'_>],
        now: u64,
        muted: bool,
    ) -> Vec<Event> {
        let mut out = Vec::new();
        if let Some(headline) = headline {
            self.threshold(headline, muted, &mut out);
            self.reset(headline, now, muted, &mut out);
        }
        let headline_key = headline.map(|meter| meter.key);
        for (window, meter) in meters.iter().enumerate().filter(|(_, meter)| meter.counted) {
            let session = Some(meter.key) == headline_key;
            if !session && !meter.weekly {
                continue;
            }
            let tracked = self.limits.entry(meter.key.to_string()).or_default();
            if step(tracked, meter, now, muted) {
                out.push(Event::LimitReached { window, session });
            }
        }
        out
    }

    fn threshold(&mut self, headline: Meter<'_>, muted: bool, out: &mut Vec<Event>) {
        let percent = headline.fraction * 100.0;
        let level = if percent >= f32::from(FULL_PERCENT) {
            FULL_PERCENT
        } else if percent >= f32::from(WARN_PERCENT) {
            WARN_PERCENT
        } else {
            0
        };
        let Some(previous) = self.crossed.replace(level) else {
            return;
        };
        if level <= previous || muted {
            return;
        }
        for threshold in [WARN_PERCENT, FULL_PERCENT] {
            if threshold > previous && threshold <= level {
                out.push(Event::Crossed {
                    threshold,
                    used: percent.round() as u32,
                    label: headline.label.to_string(),
                    resets_at: headline.resets_at,
                });
            }
        }
    }

    fn reset(&mut self, headline: Meter<'_>, now: u64, muted: bool, out: &mut Vec<Event>) {
        let fraction = headline.fraction;
        let Some(mut previous) = self.reset else {
            self.reset = Some(ResetState {
                fraction,
                resets_at: headline.resets_at,
                peak: fraction,
                last_alerted: headline.resets_at,
            });
            return;
        };
        let elapsed = previous.resets_at.is_some_and(|r| r <= now);
        let date_rolled = elapsed
            && match (headline.resets_at, previous.resets_at) {
                (Some(current), Some(before)) => {
                    current > before && previous.last_alerted.is_none_or(|last| current > last)
                }
                _ => false,
            };
        let dropped = fraction < previous.fraction
            && (previous.fraction - fraction >= 0.20
                || (previous.peak >= 0.30 && fraction <= 0.10));
        let had_usage = previous.peak >= 0.15;
        let inferred = dropped && (previous.resets_at.is_none() || elapsed);
        if (date_rolled || inferred) && had_usage && !muted {
            out.push(Event::Reset {
                label: headline.label.to_string(),
                resets_at: headline.resets_at,
            });
            previous.fraction = fraction;
            previous.peak = fraction;
            previous.last_alerted = headline.resets_at;
        } else {
            previous.fraction = fraction;
            previous.peak = previous.peak.max(fraction);
        }
        previous.resets_at = headline.resets_at;
        self.reset = Some(previous);
    }
}

fn rolled_over(previous: Option<u64>, current: Option<u64>, now: u64) -> bool {
    match (previous, current) {
        (Some(p), Some(c)) => p <= now && c > p,
        _ => false,
    }
}

fn step(tracked: &mut Tracked, meter: &Meter<'_>, now: u64, muted: bool) -> bool {
    let spent = meter.fraction >= 1.0;
    let rearmed = rolled_over(tracked.resets_at, meter.resets_at, now)
        || (meter.resets_at.is_none() && meter.fraction < 0.95);
    if rearmed {
        tracked.exhausted = false;
    }
    let mut fire = false;
    if !tracked.seeded {
        tracked.seeded = true;
        tracked.exhausted = spent;
    } else if spent && !tracked.exhausted && !muted {
        tracked.exhausted = true;
        fire = true;
    }
    tracked.resets_at = meter.resets_at;
    fire
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meter(fraction: f32) -> Meter<'static> {
        Meter {
            key: "session",
            label: "Session",
            fraction,
            resets_at: None,
            weekly: false,
            counted: true,
        }
    }

    #[test]
    fn first_sight_is_silent_and_a_later_full_meter_is_told_once() {
        let mut watcher = Watcher::default();
        assert!(
            watcher
                .observe(Some(meter(0.5)), &[meter(0.5)], 0, false)
                .is_empty()
        );
        let events = watcher.observe(Some(meter(1.0)), &[meter(1.0)], 0, false);
        assert_eq!(events.len(), 3);
        assert!(events.contains(&Event::LimitReached {
            window: 0,
            session: true
        }));
        assert!(
            watcher
                .observe(Some(meter(1.0)), &[meter(1.0)], 0, false)
                .is_empty()
        );
    }
}
