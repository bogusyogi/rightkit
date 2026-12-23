//! The kill switch is process-global, so it lives in its own test binary.
//! The control-plane and launch halves of the deleted test are kept here; the
//! act/snapshot halves ran against the removed simulated desktop and are left out.

use rightkit_automation::control::admission::{
    CancelToken, EffectGate, EffectKind as GateKind, EffectRequest as GateRequest, SettleOutcome,
    KILL_SWITCH_REASON,
};
use rightkit_automation::offscreen::{launch_offscreen, LaunchSpec, OffscreenError};
use rightkit_automation::policy::{kill, killed, reset_kill};
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn kill_switch_fails_closed_for_the_control_plane_and_launch_and_resets() {
    kill();
    assert!(killed());

    // The control plane obeys the same switch: nothing is approved, nothing executes, and
    // no process is started.
    let gate = EffectGate::allow_all();
    let ran = AtomicBool::new(false);
    let denied = gate.admit(
        GateRequest::new(GateKind::Input, "click", "pid:1"),
        &CancelToken::new(),
        |_| {
            ran.store(true, Ordering::SeqCst);
            Ok(())
        },
    );
    assert_eq!(denied.settlement.outcome, SettleOutcome::Denied);
    assert!(!denied.settlement.executed);
    assert_eq!(
        denied.settlement.reason.as_deref(),
        Some(KILL_SWITCH_REASON)
    );
    assert!(!ran.load(Ordering::SeqCst));
    assert_eq!(
        launch_offscreen(&LaunchSpec::new("rightkit-never-started")).err(),
        Some(OffscreenError::KillSwitch)
    );

    reset_kill();
    assert!(!killed());
    assert!(gate
        .admit(
            GateRequest::new(GateKind::Input, "click", "pid:1"),
            &CancelToken::new(),
            |_| Ok(())
        )
        .is_ok());
}
