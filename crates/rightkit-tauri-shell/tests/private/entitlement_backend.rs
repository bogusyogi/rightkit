use super::*;

fn effective(raw: &str, entitled: bool) -> String {
    if raw == "paid" && !entitled {
        "free".to_string()
    } else {
        raw.to_string()
    }
}

#[test]
fn first_unentitled_observation_restarts_a_paid_backend() {
    let tracker = BackendRestartTracker::new();
    assert!(tracker.observe("paid", false, effective));
    assert!(!tracker.observe("paid", false, effective));
    assert!(tracker.observe("paid", true, effective));
}

#[test]
fn first_entitled_observation_restarts_nothing() {
    let tracker = BackendRestartTracker::new();
    assert!(!tracker.observe("paid", true, effective));
    assert!(!tracker.observe("free", false, effective));
}

#[test]
fn a_lapse_restarts_a_paid_backend_and_renewal_restores_it() {
    let tracker = BackendRestartTracker::new();
    assert!(!tracker.observe("paid", true, effective));
    assert!(!tracker.observe("paid", true, effective));
    assert!(tracker.observe("paid", false, effective));
    assert!(!tracker.observe("paid", false, effective));
    assert!(tracker.observe("paid", true, effective));
}

#[test]
fn a_free_backend_never_restarts_on_an_entitlement_change() {
    let tracker = BackendRestartTracker::new();
    for entitled in [true, false, true, false] {
        assert!(!tracker.observe("free", entitled, effective), "{entitled}");
    }
    assert!(!needs_restart(None, "free", false, &effective));
}
