use crate::layout::{self, Edge};
#[cfg(windows)]
use windows::Win32::Foundation::RECT;

pub const VISIBLE_INTERVAL_MS: u32 = 2_000;
pub const HIDDEN_INTERVAL_MS: u32 = 10_000;
pub const POSITION_MIDDLE: u16 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[cfg(windows)]
impl From<RECT> for Bounds {
    fn from(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

#[cfg(windows)]
impl From<Bounds> for RECT {
    fn from(b: Bounds) -> Self {
        RECT {
            left: b.left,
            top: b.top,
            right: b.right,
            bottom: b.bottom,
        }
    }
}

impl Bounds {
    pub fn width(self) -> i32 {
        self.right - self.left
    }
    pub fn height(self) -> i32 {
        self.bottom - self.top
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorSpec {
    pub id: String,
    pub bounds: Bounds,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelAction {
    Destroy(String),
    Move(MonitorSpec),
    Create(MonitorSpec),
}

pub fn plan_panels(existing: &[MonitorSpec], desired: &[MonitorSpec]) -> Vec<PanelAction> {
    let mut unique: Vec<&MonitorSpec> = Vec::new();
    for spec in desired {
        if !unique.iter().any(|u| u.id == spec.id) {
            unique.push(spec);
        }
    }
    let mut actions = Vec::new();
    for old in existing {
        if !unique.iter().any(|u| u.id == old.id) {
            actions.push(PanelAction::Destroy(old.id.clone()));
        }
    }
    for want in unique {
        match existing.iter().find(|e| e.id == want.id) {
            None => actions.push(PanelAction::Create(want.clone())),
            Some(old) if old.bounds != want.bounds => actions.push(PanelAction::Move(want.clone())),
            Some(_) => {}
        }
    }
    actions
}

pub fn sampling_interval_ms(total_panels: usize, hidden_panels: usize) -> u32 {
    if total_panels == 0 || hidden_panels >= total_panels {
        HIDDEN_INTERVAL_MS
    } else {
        VISIBLE_INTERVAL_MS
    }
}

#[derive(Default)]
pub struct ReconcileGate {
    running: bool,
    rerun: bool,
}

impl ReconcileGate {
    pub const fn new() -> Self {
        Self {
            running: false,
            rerun: false,
        }
    }
    pub fn request(&mut self) -> bool {
        if self.running {
            self.rerun = true;
            false
        } else {
            self.running = true;
            self.rerun = false;
            true
        }
    }
    pub fn finish(&mut self) -> bool {
        if self.rerun {
            self.rerun = false;
            true
        } else {
            self.running = false;
            false
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub edge: Edge,
    pub along: u16,
    pub folded: bool,
    pub dpi: u32,
}

impl Slot {
    pub const DEFAULT: Self = Self {
        edge: Edge::Top,
        along: POSITION_MIDDLE,
        folded: false,
        dpi: 96,
    };
}

pub fn notch_bounds(monitor: Bounds, slot: Slot) -> Bounds {
    let (width, height) = layout::panel_size(slot.edge, slot.folded, slot.dpi);
    let (left, top) = layout::origin_for(
        slot.edge,
        (monitor.left, monitor.top, monitor.right, monitor.bottom),
        (width, height),
        slot.along,
    );
    Bounds {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub spec: MonitorSpec,
    pub slot: Slot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placement {
    Destroy(String),
    Move(Placed),
    Create(Placed),
}

pub fn plan_placements(existing: &[Placed], desired: &[Placed]) -> Vec<Placement> {
    let existing_specs: Vec<MonitorSpec> = existing.iter().map(|p| p.spec.clone()).collect();
    let desired_specs: Vec<MonitorSpec> = desired.iter().map(|p| p.spec.clone()).collect();
    let slot_for = |id: &str| {
        desired
            .iter()
            .find(|p| p.spec.id == id)
            .map(|p| p.slot)
            .unwrap_or(Slot::DEFAULT)
    };
    let mut plan: Vec<Placement> = plan_panels(&existing_specs, &desired_specs)
        .into_iter()
        .map(|action| match action {
            PanelAction::Destroy(id) => Placement::Destroy(id),
            PanelAction::Move(spec) => {
                let slot = slot_for(&spec.id);
                Placement::Move(Placed { spec, slot })
            }
            PanelAction::Create(spec) => {
                let slot = slot_for(&spec.id);
                Placement::Create(Placed { spec, slot })
            }
        })
        .collect();
    for old in existing {
        let wanted = slot_for(&old.spec.id);
        let present = desired.iter().any(|d| d.spec.id == old.spec.id);
        let already = plan.iter().any(|p| match p {
            Placement::Move(m) => m.spec.id == old.spec.id,
            Placement::Destroy(id) => *id == old.spec.id,
            Placement::Create(_) => false,
        });
        if present && !already && wanted != old.slot {
            let spec = desired
                .iter()
                .find(|d| d.spec.id == old.spec.id)
                .map(|d| d.spec.clone())
                .unwrap_or_else(|| old.spec.clone());
            plan.push(Placement::Move(Placed { spec, slot: wanted }));
        }
    }
    plan
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retry<T: Copy + PartialEq> {
    applied: T,
    failures: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetryReport {
    Applied,
    Recovered(u32),
    Failed,
    StillFailing(u32),
}

impl<T: Copy + PartialEq> Retry<T> {
    pub const fn new(applied: T) -> Self {
        Self {
            applied,
            failures: 0,
        }
    }
    pub fn applied(&self) -> T {
        self.applied
    }
    pub fn needs(&self, desired: T) -> bool {
        self.applied != desired
    }
    pub fn record(&mut self, desired: T, ok: bool) -> RetryReport {
        if ok {
            self.applied = desired;
            let earlier = std::mem::take(&mut self.failures);
            if earlier > 0 {
                RetryReport::Recovered(earlier)
            } else {
                RetryReport::Applied
            }
        } else {
            self.failures = self.failures.saturating_add(1);
            if self.failures == 1 {
                RetryReport::Failed
            } else {
                RetryReport::StillFailing(self.failures)
            }
        }
    }
}

pub fn desired_hidden(settings_visible: bool, suppressed: bool) -> bool {
    !settings_visible || suppressed
}

pub fn interval_ms(cadence_seconds: u32, total_panels: usize, hidden_panels: usize) -> u32 {
    let base = sampling_interval_ms(total_panels, hidden_panels);
    if base == HIDDEN_INTERVAL_MS {
        HIDDEN_INTERVAL_MS
    } else {
        cadence_seconds * 1000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(id: &str, right: i32) -> MonitorSpec {
        MonitorSpec {
            id: id.into(),
            bounds: Bounds {
                left: 0,
                top: 0,
                right,
                bottom: 1080,
            },
        }
    }

    #[test]
    fn plan_destroys_first_then_moves_and_creates_once() {
        let plan = plan_panels(
            &[spec("gone", 1), spec("kept", 1), spec("moved", 1)],
            &[
                spec("kept", 1),
                spec("moved", 2),
                spec("new", 3),
                spec("new", 4),
            ],
        );
        assert_eq!(
            plan,
            vec![
                PanelAction::Destroy("gone".into()),
                PanelAction::Move(spec("moved", 2)),
                PanelAction::Create(spec("new", 3)),
            ]
        );
    }

    #[test]
    fn sampling_slows_when_nothing_is_visible() {
        assert_eq!(sampling_interval_ms(0, 0), HIDDEN_INTERVAL_MS);
        assert_eq!(sampling_interval_ms(2, 2), HIDDEN_INTERVAL_MS);
        assert_eq!(sampling_interval_ms(2, 1), VISIBLE_INTERVAL_MS);
    }

    #[test]
    fn gate_runs_once_more_for_requests_during_a_run() {
        let mut gate = ReconcileGate::new();
        assert!(gate.request());
        assert!(!gate.request());
        assert!(!gate.request());
        assert!(gate.finish());
        assert!(!gate.finish());
        assert!(gate.request());
    }

    #[test]
    fn interval_keeps_the_hidden_pace_over_the_cadence() {
        assert_eq!(interval_ms(3, 1, 1), HIDDEN_INTERVAL_MS);
        assert_eq!(interval_ms(3, 1, 0), 3_000);
    }

    #[test]
    fn a_slot_change_alone_moves_the_panel() {
        let old = Placed {
            spec: spec("a", 1),
            slot: Slot::DEFAULT,
        };
        let new = Placed {
            spec: spec("a", 1),
            slot: Slot {
                folded: true,
                ..Slot::DEFAULT
            },
        };
        assert_eq!(
            plan_placements(&[old], std::slice::from_ref(&new)),
            vec![Placement::Move(new)]
        );
    }

    #[test]
    fn a_retry_reports_the_first_failure_and_the_recovery() {
        let mut retry = Retry::new(true);
        assert_eq!(retry.record(false, false), RetryReport::Failed);
        assert_eq!(retry.record(false, false), RetryReport::StillFailing(2));
        assert_eq!(retry.record(false, true), RetryReport::Recovered(2));
        assert!(!retry.applied());
    }
}
