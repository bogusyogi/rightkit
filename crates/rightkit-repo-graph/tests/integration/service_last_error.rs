//! A failing watcher explains itself (Pulse#555). A rebuild that fails leaves the service
//! degraded with `last_error` (code, message, time, run of failures) and a `restarts` count, and
//! the error survives the next healthy state.
//!
//! The service runs the production graph operation against a real watcher on a scratch folder.
//! The failure is real: a regular file sits where the repository's `.agent` state folder belongs,
//! so the refresh a change triggers cannot create its graph store. Removing that file lets the
//! replay at restart succeed.

use std::fs;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use rightkit_repo_graph::engine::native_blueprint_operation;
use rightkit_repo_graph::service::{NativeService, ServiceConfig, ServiceStatus};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-service-error-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    fs::write(dir.join("a.txt"), "one\n").expect("seed file");
    dir
}

#[test]
fn a_failed_rebuild_is_recorded_and_survives_the_next_healthy_start() {
    if !crate::alone(concat!(
        module_path!(),
        "::a_failed_rebuild_is_recorded_and_survives_the_next_healthy_start"
    )) {
        return;
    }
    let root = scratch("service");
    let blocked = root.join(".agent");
    fs::write(&blocked, "not a folder\n").expect("block the state folder");

    let service = NativeService::new(native_blueprint_operation(), ServiceConfig::new(&root));
    service.start().expect("start");
    let healthy = service.readiness();
    assert!(healthy.ready);
    assert!(healthy.last_error.is_none());
    assert_eq!(healthy.restarts, 0);

    fs::write(root.join("b.txt"), "two\n").expect("change the tree");
    let mut status = ServiceStatus::Running;
    for _ in 0..100 {
        status = service.supervise();
        if status == ServiceStatus::Degraded {
            break;
        }
        sleep(Duration::from_millis(100));
    }
    assert_eq!(status, ServiceStatus::Degraded);

    let degraded = service.readiness();
    let error = degraded.last_error.expect("the failure is recorded");
    assert!(!error.code.is_empty());
    assert!(!error.message.is_empty());
    assert_eq!(error.consecutive_failures, 1);
    assert!(error.at_unix_ms > 0);
    assert_eq!(degraded.consecutive_failures, 1);
    assert!(degraded
        .detail
        .as_deref()
        .is_some_and(|detail| detail.contains("rebuild callback failed")));

    assert!(service.start().is_err(), "the replay fails again");
    let restarted = service.readiness();
    assert_eq!(restarted.restarts, 1);
    assert_eq!(restarted.consecutive_failures, 2);
    assert_eq!(
        restarted
            .last_error
            .expect("still recorded")
            .consecutive_failures,
        2
    );

    fs::remove_file(&blocked).expect("unblock the state folder");
    assert_eq!(
        service.start().expect("the replay succeeds"),
        ServiceStatus::Running
    );
    let recovered = service.readiness();
    assert!(recovered.ready);
    assert_eq!(recovered.restarts, 2);
    assert_eq!(recovered.consecutive_failures, 0);
    assert_eq!(
        recovered
            .last_error
            .expect("the error survives the healthy state")
            .consecutive_failures,
        2
    );
}
