//! When content reconciliation runs (Blueprint work order 02.9).
//!
//! The pack makes file events and hooks hints, and the content snapshot a backstop that runs on
//! start, on watcher overflow, on resume from sleep and on a branch switch, instead of on a fixed
//! clock. Work order 02.9 is conditional on 00.2 showing the snapshot's cost; that measurement has
//! not been taken, so this module only decides *when*, and the watcher keeps its configured
//! intervals (`SnapshotConfig::{snapshot_interval_ms, healthy_snapshot_interval_ms}`) until the
//! caller opts in by asking [`decide`] instead of reading a clock. It is pure: no I/O, no clock.

use std::time::Duration;

/// Why a reconciliation is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The watcher started and has not reconciled yet.
    Start,
    /// The event queue overflowed or the platform reported a gap: events were dropped.
    Overflow,
    /// The machine slept: the gap between ticks far exceeds the tick interval.
    Resume,
    /// HEAD changed: a branch switch rewrites many files at once.
    BranchSwitch,
    /// The long backstop interval elapsed with no other trigger.
    Backstop,
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Overflow => "overflow",
            Self::Resume => "resume",
            Self::BranchSwitch => "branch_switch",
            Self::Backstop => "backstop",
        }
    }
}

/// What the watcher knows at one tick.
#[derive(Debug, Clone)]
pub struct Observation {
    /// A reconciliation has already run since the watcher started.
    pub reconciled_since_start: bool,
    /// The native event queue overflowed or reported a gap since the last reconciliation.
    pub event_gap: bool,
    /// HEAD at the last reconciliation and now, when Git named one.
    pub head_at_last_reconcile: Option<String>,
    pub head_now: Option<String>,
    /// Wall-clock time since the previous tick.
    pub since_last_tick: Duration,
    /// How often ticks are expected.
    pub tick_interval: Duration,
    /// Time since the last reconciliation.
    pub since_last_reconcile: Duration,
}

/// Gap between ticks, in multiples of the tick interval, that reads as the machine having slept.
pub const SLEEP_GAP_FACTOR: u32 = 10;
/// Backstop interval while events are healthy. A proposal; 00.2 sets the real value.
pub const BACKSTOP: Duration = Duration::from_secs(15 * 60);

/// The trigger that makes a reconciliation due now, or `None` when events can be trusted.
/// Checked in order of how much was possibly missed.
pub fn decide(observation: &Observation) -> Option<Trigger> {
    if !observation.reconciled_since_start {
        return Some(Trigger::Start);
    }
    if observation.event_gap {
        return Some(Trigger::Overflow);
    }
    if observation.since_last_tick
        > observation
            .tick_interval
            .saturating_mul(SLEEP_GAP_FACTOR.max(2))
    {
        return Some(Trigger::Resume);
    }
    if observation.head_now.is_some() && observation.head_now != observation.head_at_last_reconcile
    {
        return Some(Trigger::BranchSwitch);
    }
    if observation.since_last_reconcile >= BACKSTOP {
        return Some(Trigger::Backstop);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet() -> Observation {
        Observation {
            reconciled_since_start: true,
            event_gap: false,
            head_at_last_reconcile: Some("a".into()),
            head_now: Some("a".into()),
            since_last_tick: Duration::from_secs(5),
            tick_interval: Duration::from_secs(5),
            since_last_reconcile: Duration::from_secs(60),
        }
    }

    #[test]
    fn a_quiet_healthy_watcher_does_not_reconcile() {
        assert_eq!(decide(&quiet()), None);
    }

    #[test]
    fn each_trigger_fires_alone() {
        let mut start = quiet();
        start.reconciled_since_start = false;
        assert_eq!(decide(&start), Some(Trigger::Start));
        let mut gap = quiet();
        gap.event_gap = true;
        assert_eq!(decide(&gap), Some(Trigger::Overflow));
        let mut slept = quiet();
        slept.since_last_tick = Duration::from_secs(3600);
        assert_eq!(decide(&slept), Some(Trigger::Resume));
        let mut moved = quiet();
        moved.head_now = Some("b".into());
        assert_eq!(decide(&moved), Some(Trigger::BranchSwitch));
        let mut old = quiet();
        old.since_last_reconcile = BACKSTOP;
        assert_eq!(decide(&old), Some(Trigger::Backstop));
    }
}
