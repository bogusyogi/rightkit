use super::*;

#[test]
fn a_restart_wait_rechecks_the_deadline_after_an_early_wake() {
    let began = Instant::now();
    let elapsed = std::cell::Cell::new(Duration::ZERO);
    let mut wakes = 0;
    sleep_until(
        began + Duration::from_millis(60),
        || began + elapsed.get(),
        |left| {
            wakes += 1;
            // Deterministic early wakes, including a final sub-clock-tick remainder.
            elapsed.set(elapsed.get() + (left / 3).max(Duration::from_nanos(1)));
        },
    );
    assert!(elapsed.get() >= Duration::from_millis(60));
    assert!(wakes > 1);
}

#[test]
fn a_passed_restart_deadline_does_not_sleep() {
    let now = Instant::now();
    sleep_until(now, || now, |_| panic!("a passed deadline must not sleep"));
}

#[test]
fn a_boot_is_refused_while_too_many_engines_are_unreaped() {
    let cfg = SupervisorConfig::new("gate", || -> io::Result<OwnedCommand> {
        panic!("the gate must refuse before the spawn closure runs")
    })
    .with_max_unreaped_children(1)
    .with_restart(
        RestartPolicy::new(
            RestartMode::Disabled,
            0,
            Duration::from_secs(1),
            Duration::from_millis(1),
            Duration::from_millis(1),
        )
        .unwrap(),
    );
    let s = EngineSupervisor::new(cfg);
    // Two engines that were killed but not yet confirmed gone (one more than the cap).
    let held = [LiveChild::new(&s.sh), LiveChild::new(&s.sh)];
    assert_eq!(s.unreaped_children(), 2);
    let err = s.start().unwrap_err();
    assert_eq!(err.code, "unreaped_children");
    drop(held);
    assert_eq!(s.unreaped_children(), 0);
}

#[test]
fn the_cap_is_inclusive_so_a_single_unreaped_engine_still_allows_a_boot_attempt() {
    let cfg = SupervisorConfig::new("gate", || -> io::Result<OwnedCommand> {
        Err(io::Error::new(io::ErrorKind::NotFound, "no engine here"))
    })
    .with_max_unreaped_children(1)
    .with_initial_failure(InitialFailure::Terminal);
    let s = EngineSupervisor::new(cfg);
    let _held = LiveChild::new(&s.sh);
    // One unreaped child is within the cap: the gate passes and the spawn closure's own error
    // is what comes back.
    assert_eq!(s.start().unwrap_err().code, "spawn_failed");
}
