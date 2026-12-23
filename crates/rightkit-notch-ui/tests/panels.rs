//! Which panels to destroy, move and create as monitors and slots change, where a notch lands,
//! and how often the host samples.

use rightkit_notch_ui::layout::{Edge, body_size_for};
use rightkit_notch_ui::panels::{
    Bounds, HIDDEN_INTERVAL_MS, MonitorSpec, POSITION_MIDDLE, PanelAction, Placed, Placement,
    ReconcileGate, Retry, RetryReport, Slot, VISIBLE_INTERVAL_MS, desired_hidden, interval_ms,
    notch_bounds, plan_panels, plan_placements, sampling_interval_ms,
};

const M1: Bounds = Bounds {
    left: 0,
    top: 0,
    right: 1920,
    bottom: 1080,
};
const M2: Bounds = Bounds {
    left: 1920,
    top: 0,
    right: 3840,
    bottom: 1080,
};
const NEG: Bounds = Bounds {
    left: -1920,
    top: -200,
    right: 0,
    bottom: 880,
};

fn spec(id: &str, bounds: Bounds) -> MonitorSpec {
    MonitorSpec {
        id: id.into(),
        bounds,
    }
}

fn slot(along: u16) -> Slot {
    Slot {
        along,
        ..Slot::DEFAULT
    }
}

fn placed(id: &str, bounds: Bounds, along: u16) -> Placed {
    Placed {
        spec: spec(id, bounds),
        slot: slot(along),
    }
}

#[test]
fn unchanged_set_plans_nothing() {
    let set = [spec("A", M1), spec("B", M2)];
    assert!(plan_panels(&set, &set).is_empty());
}

#[test]
fn disconnect_destroys_only_missing_monitor() {
    let existing = [spec("A", M1), spec("B", M2)];
    let desired = [spec("A", M1)];
    assert_eq!(
        plan_panels(&existing, &desired),
        vec![PanelAction::Destroy("B".into())]
    );
}

#[test]
fn reconnect_creates_panel() {
    let existing = [spec("A", M1)];
    let desired = [spec("A", M1), spec("B", M2)];
    assert_eq!(
        plan_panels(&existing, &desired),
        vec![PanelAction::Create(spec("B", M2))]
    );
}

#[test]
fn all_monitors_gone_then_back() {
    let both = [spec("A", M1), spec("B", M2)];
    assert_eq!(
        plan_panels(&both, &[]),
        vec![
            PanelAction::Destroy("A".into()),
            PanelAction::Destroy("B".into())
        ]
    );
    assert_eq!(
        plan_panels(&[], &both),
        vec![
            PanelAction::Create(spec("A", M1)),
            PanelAction::Create(spec("B", M2))
        ]
    );
}

#[test]
fn rearranged_or_resized_monitor_moves_panel() {
    let bigger = Bounds {
        right: 2560,
        bottom: 1440,
        ..M1
    };
    let existing = [spec("A", M1)];
    let desired = [spec("A", bigger)];
    assert_eq!(
        plan_panels(&existing, &desired),
        vec![PanelAction::Move(spec("A", bigger))]
    );
}

#[test]
fn destroys_precede_creates_and_duplicate_ids_collapse() {
    let existing = [spec("OLD", M1)];
    let desired = [spec("NEW", M1), spec("NEW", M2)];
    assert_eq!(
        plan_panels(&existing, &desired),
        vec![
            PanelAction::Destroy("OLD".into()),
            PanelAction::Create(spec("NEW", M1))
        ]
    );
}

#[test]
fn cadence_slows_only_when_every_panel_hidden() {
    assert_eq!(sampling_interval_ms(2, 0), VISIBLE_INTERVAL_MS);
    assert_eq!(sampling_interval_ms(2, 1), VISIBLE_INTERVAL_MS);
    assert_eq!(sampling_interval_ms(2, 2), HIDDEN_INTERVAL_MS);
    assert_eq!(sampling_interval_ms(0, 0), HIDDEN_INTERVAL_MS);
}

#[test]
fn gate_coalesces_reentrant_requests() {
    let mut gate = ReconcileGate::new();
    assert!(gate.request());
    assert!(!gate.request());
    assert!(!gate.request());
    assert!(gate.finish());
    assert!(!gate.finish());
    assert!(gate.request());
}

#[test]
fn notch_is_flush_with_the_top_edge_and_centred_by_default() {
    let (w, h) = body_size_for(Edge::Top, 96);
    let b = notch_bounds(M1, slot(POSITION_MIDDLE));
    assert_eq!((b.top, b.width(), b.height()), (0, w, h));
    // Centred to within a pixel: an odd width rounds the half-pixel either way.
    assert!(
        (b.left - (1920 - w) / 2).abs() <= 1,
        "left {} for width {w}",
        b.left
    );
}

#[test]
fn notch_on_negative_origin_monitor_stays_inside() {
    let (w, _) = body_size_for(Edge::Top, 96);
    let far_left = notch_bounds(NEG, slot(0));
    assert_eq!((far_left.left, far_left.top), (NEG.left, NEG.top));
    let far_right = notch_bounds(NEG, slot(1000));
    assert_eq!(far_right.right, NEG.right);
    assert_eq!(far_right.left, NEG.right - w);
}

#[test]
fn notch_never_leaves_origin_on_tiny_monitor() {
    let tiny = Bounds {
        left: 100,
        top: 50,
        right: 150,
        bottom: 90,
    };
    for along in [0, 500, 1000] {
        let b = notch_bounds(tiny, slot(along));
        assert_eq!((b.left, b.top), (tiny.left, tiny.top));
    }
}

#[test]
fn startup_creates_with_stored_slot() {
    let desired = [placed("A", M1, 800)];
    assert_eq!(
        plan_placements(&[], &desired),
        vec![Placement::Create(placed("A", M1, 800))]
    );
}

#[test]
fn unchanged_placement_plans_nothing() {
    let set = [placed("A", M1, 500)];
    assert!(plan_placements(&set, &set).is_empty());
}

#[test]
fn slot_change_on_same_bounds_moves() {
    let existing = [placed("A", M1, 500)];
    let desired = [placed("A", M1, 900)];
    assert_eq!(
        plan_placements(&existing, &desired),
        vec![Placement::Move(placed("A", M1, 900))]
    );
    let dpi_change = [Placed {
        slot: Slot {
            along: 500,
            dpi: 144,
            ..Slot::DEFAULT
        },
        ..placed("A", M1, 500)
    }];
    assert_eq!(plan_placements(&existing, &dpi_change).len(), 1);
}

#[test]
fn bounds_and_slot_change_yields_single_move() {
    let big = Bounds {
        right: 2560,
        bottom: 1440,
        ..M1
    };
    let existing = [placed("A", M1, 500)];
    let desired = [placed("A", big, 100)];
    assert_eq!(
        plan_placements(&existing, &desired),
        vec![Placement::Move(placed("A", big, 100))]
    );
}

#[test]
fn disabled_or_unplugged_monitor_is_destroyed_and_reconnect_recreates() {
    let existing = [placed("A", M1, 500), placed("B", NEG, 200)];
    let desired = [placed("A", M1, 500)];
    assert_eq!(
        plan_placements(&existing, &desired),
        vec![Placement::Destroy("B".into())]
    );
    assert_eq!(
        plan_placements(&desired, &existing),
        vec![Placement::Create(placed("B", NEG, 200))]
    );
}

#[test]
fn failed_move_is_replanned_until_applied() {
    // Panel keeps its old recorded placement while SetWindowPos fails: same plan again.
    let existing = [placed("A", M1, 500)];
    let desired = [placed("A", M1, 100)];
    assert_eq!(
        plan_placements(&existing, &desired),
        plan_placements(&existing, &desired)
    );
    assert_eq!(plan_placements(&existing, &desired).len(), 1);
    // After success the recorded placement matches and the plan is empty.
    assert!(plan_placements(&desired, &desired).is_empty());
}

#[test]
fn retry_stays_pending_until_success_and_reports_edges() {
    let mut state = Retry::new(true); // created hidden
    assert!(!state.needs(true));
    assert!(state.needs(false));
    assert_eq!(state.record(false, false), RetryReport::Failed);
    assert!(state.applied() && state.needs(false), "still retried");
    assert_eq!(state.record(false, false), RetryReport::StillFailing(2));
    assert_eq!(state.record(false, false), RetryReport::StillFailing(3));
    assert_eq!(state.record(false, true), RetryReport::Recovered(3));
    assert!(!state.applied() && !state.needs(false));
    assert_eq!(state.record(true, true), RetryReport::Applied);
    assert!(state.applied());
    // The recovery cleared the failure count: the next failure is a first one again.
    assert_eq!(state.record(false, false), RetryReport::Failed);
}

#[test]
fn retry_target_can_change_between_attempts() {
    let mut state = Retry::new(true);
    state.record(false, false); // show failed
    assert!(
        !state.needs(true),
        "fullscreen app arrived: already hidden, nothing to do"
    );
}

#[test]
fn hidden_policy() {
    assert!(!desired_hidden(true, false));
    assert!(desired_hidden(true, true));
    assert!(desired_hidden(false, false));
    assert!(desired_hidden(false, true));
}

#[test]
fn cadence_uses_setting_only_while_a_panel_is_visible() {
    assert_eq!(interval_ms(2, 2, 1), VISIBLE_INTERVAL_MS);
    assert_eq!(interval_ms(5, 2, 1), 5_000);
    assert_eq!(interval_ms(10, 1, 0), 10_000);
    assert_eq!(interval_ms(5, 2, 2), HIDDEN_INTERVAL_MS);
    assert_eq!(interval_ms(5, 0, 0), HIDDEN_INTERVAL_MS);
}
