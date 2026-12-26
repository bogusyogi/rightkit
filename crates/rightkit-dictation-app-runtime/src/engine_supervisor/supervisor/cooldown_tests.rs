#![cfg(unix)]

use super::*;

/// A stub engine that says hello, lives 0.3 s and dies, spawned through the production
/// `EngineSupervisor::with_parts`.
fn dying_stub(
    spawns: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> impl Fn() -> std::io::Result<rightkit_job_queue::OwnedCommand> + Send + Sync + 'static {
    let counter = spawns.clone();
    move || {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut command = rightkit_job_queue::OwnedCommand::new("/bin/sh");
        command.env_allowlist(["PATH"]);
        command.command_mut().arg("-c").arg(
                r#"printf '%s\n' '{"type":"hello","engine":"t","version":"t/1","contract_version":1,"instance":"i"}'; sleep 0.3; exit 1"#,
            );
        Ok(command)
    }
}

/// engine-runtime#m2, engine-runtime#2, XF-07. A spent restart budget used to be permanent: RightKit
/// holds `Terminal::Failed` until `start()` runs again, and only `shutdown()` allowed that, so
/// dictation stayed down until a settings change or a relaunch. Once the cooldown has passed the
/// next `start()` is a new run with a fresh budget.
#[test]
fn a_spent_restart_budget_recovers_after_the_cooldown() {
    use rightkit_job_queue::{RestartMode, RestartPolicy};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    crate::test_support::data_root();
    let spawns = Arc::new(AtomicUsize::new(0));
    let policy = RestartPolicy::new(
        RestartMode::OnDemand,
        2,
        Duration::from_secs(10),
        Duration::from_millis(1),
        Duration::from_millis(5),
    )
    .unwrap();
    let (mut supervisor, _events) = EngineSupervisor::with_parts(
        policy,
        Arc::new(Mutex::new(None)),
        false,
        dying_stub(&spawns),
    );
    supervisor.abandon_cooldown = Duration::from_millis(500);
    assert!(
        supervisor.start().is_ok(),
        "the first start is the explicit new run"
    );
    let mut last = Ok(String::new());
    for _ in 0..8 {
        let deadline = Instant::now() + Duration::from_secs(5);
        while supervisor.is_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        last = supervisor.start();
    }
    assert_eq!(
        spawns.load(Ordering::SeqCst),
        3,
        "1 run + 2 granted restarts"
    );
    assert!(last.is_err(), "the spent budget is reported: {last:?}");
    let spent_generation = supervisor.generation();

    // Inside the cooldown the engine stays down and nothing is spawned.
    assert!(supervisor.start().is_err());
    assert_eq!(spawns.load(Ordering::SeqCst), 3);

    // After the cooldown the next demand is a new run.
    std::thread::sleep(Duration::from_millis(650));
    assert!(
        supervisor.start().is_ok(),
        "a demand after the cooldown starts a fresh run"
    );
    assert_eq!(spawns.load(Ordering::SeqCst), 4);
    assert!(supervisor.generation() > spent_generation);
    supervisor.shutdown();
}
