use super::*;

#[test]
fn only_the_first_exit_request_runs_the_cleanup() {
    let host = DaemonHost::new(DaemonHostSpec {
        daemon: || AppDaemon::new(None, 1, "test"),
        command: |_| Err("not started".to_string()),
        connected: |_, _| {},
        presence_kind: "app",
        presence_label: "test",
    });
    assert!(host.claim_exit_cleanup());
    assert!(!host.claim_exit_cleanup());
}
#[test]
fn a_connection_asked_for_before_the_daemon_is_up_is_refused_with_the_reason_given() {
    let host = DaemonHost::new(DaemonHostSpec {
        daemon: || AppDaemon::new(None, 1, "test"),
        command: |_| Err("not started".to_string()),
        connected: |_, _| {},
        presence_kind: "app",
        presence_label: "test",
    });
    assert_eq!(
        host.require_connection("the daemon is not running")
            .map(|info| info.url),
        Err("the daemon is not running".to_string())
    );
}
