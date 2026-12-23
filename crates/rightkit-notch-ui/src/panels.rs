#[cfg(windows)]
use windows::Win32::Foundation::RECT;

pub const VISIBLE_INTERVAL_MS: u32 = 2_000;
pub const HIDDEN_INTERVAL_MS: u32 = 10_000;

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
            &[spec("kept", 1), spec("moved", 2), spec("new", 3), spec("new", 4)],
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
}
