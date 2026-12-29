// On-demand coverage lifecycle (pure state machine; no AppKit, no thread).

use super::*;

#[test]
fn lifecycle_starts_idle_and_first_arm_requests_the_thread() {
    let mut lifecycle = CoverageLifecycle::IDLE;
    assert!(!lifecycle.wanted && !lifecycle.is_ready());
    assert_eq!(lifecycle.arm(), ArmOutcome::Armed { spawn: true });
    assert!(lifecycle.wanted);
    assert_eq!(lifecycle.epoch, 1);
    // Armed but the first observer cycle has not completed: not ready.
    assert!(!lifecycle.is_ready());
}

#[test]
fn lifecycle_rearm_after_spawn_failure_requests_a_new_thread() {
    let mut lifecycle = CoverageLifecycle::IDLE;
    assert_eq!(lifecycle.arm(), ArmOutcome::Armed { spawn: true });
    // Spawn failed: the caller disarms and leaves `thread_spawned` false.
    lifecycle.disarm();
    assert_eq!(lifecycle.arm(), ArmOutcome::Armed { spawn: true });
}

#[test]
fn begin_wait_returns_false_without_blocking_when_coverage_was_never_wanted() {
    // `wait_for_focus_coverage` must not sleep through its timeout when no
    // session is armed (the lifecycle is idle in this process unless another
    // test armed it; arming needs AppKit, which pure unit tests avoid).
    if focus_coverage_wanted() {
        return;
    }
    let started = Instant::now();
    assert!(!wait_for_focus_coverage(Duration::from_secs(5)));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn start_focus_observer_shim_spawns_no_thread() {
    start_focus_observer();
    start_focus_observer();
    assert!(!focus_coverage_wanted());
    assert!(!lock_coverage().thread_spawned);
}
