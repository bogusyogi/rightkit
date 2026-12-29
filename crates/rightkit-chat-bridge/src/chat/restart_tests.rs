
use super::*;

fn route(cwd: Option<&str>, name: &str) -> store::ReplyRoute {
    store::ReplyRoute {
        msg_id: "m1".to_string(),
        from_device: "dell".to_string(),
        from_session: "sender".to_string(),
        to_session: "old-session".to_string(),
        to_name: name.to_string(),
        created_ms: 0,
        mesh_device_id: None,
        payload_hash: String::new(),
        to_pid: Some(4242),
        to_start: Some("Thu Dec  4 10:00:00 2026".to_string()),
        to_cwd: cwd.map(str::to_string),
        notify: false,
    }
}

fn caller(detected: bool) -> Caller {
    Caller {
        id: "new-session".to_string(),
        name: "Pulsar".to_string(),
        reply_socket: None,
        detected,
    }
}

#[test]
fn restart_needs_a_detected_caller() {
    let dirs = [std::path::PathBuf::from("no-such-sessions-dir")];
    assert!(!route_restarted(
        &dirs,
        &caller(false),
        &route(Some("d:/work"), "Pulsar")
    ));
}

#[test]
fn restart_needs_the_recorded_folder_and_name() {
    let dirs = [std::path::PathBuf::from("no-such-sessions-dir")];
    assert!(!route_restarted(
        &dirs,
        &caller(true),
        &route(None, "Pulsar")
    ));
    assert!(!route_restarted(
        &dirs,
        &caller(true),
        &route(Some("d:/work"), "")
    ));
}

#[test]
fn restart_needs_a_recorded_process_start() {
    let dirs = [std::path::PathBuf::from("no-such-sessions-dir")];
    let mut old = route(Some("d:/work"), "Pulsar");
    old.to_start = None;
    assert!(!route_restarted(&dirs, &caller(true), &old));
}

#[test]
fn restart_needs_a_registry_file_naming_the_caller() {
    let dirs = [std::path::PathBuf::from("no-such-sessions-dir")];
    assert!(!route_restarted(
        &dirs,
        &caller(true),
        &route(Some("d:/work"), "Pulsar")
    ));
}
