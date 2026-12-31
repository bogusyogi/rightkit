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

fn unnamed_successor(case: &str, cwd: &str, old_pid: u32, old_start: &str) -> bool {
    let dir = std::env::temp_dir().join(format!("restart-unnamed-{case}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temp folder");
    let registry = serde_json::json!({
        "pid": 4243,
        "sessionId": "new-session",
        "cwd": cwd,
        "entrypoint": "cli",
    });
    std::fs::write(dir.join("4243.json"), registry.to_string()).expect("a registry file");
    let mut old = route(Some("d:/projects/atlas"), "atlas");
    old.to_pid = Some(old_pid);
    old.to_start = Some(old_start.to_string());
    let accepted = route_restarted(std::slice::from_ref(&dir), &caller(true), &old);
    let _ = std::fs::remove_dir_all(&dir);
    accepted
}

const GONE_PID: u32 = u32::MAX - 1;

#[test]
fn an_unnamed_chat_that_restarted_is_its_successor() {
    assert!(unnamed_successor(
        "same",
        "d:/projects/atlas",
        GONE_PID,
        "1"
    ));
}

#[test]
fn an_unnamed_chat_in_another_folder_is_not_the_successor() {
    assert!(!unnamed_successor(
        "other",
        "d:/elsewhere/atlas",
        GONE_PID,
        "1"
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn an_unnamed_chat_whose_original_still_runs_is_not_replaced() {
    let pid = std::process::id();
    let start = roster::process_start_ticks(pid).expect("own start");
    assert!(!unnamed_successor(
        "running",
        "d:/projects/atlas",
        pid,
        &start.to_string()
    ));
}
