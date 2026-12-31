//! A parked Codex message's sender gets one final answer: `held` only when no wake line can have
//! been queued, `sent` (delivery unknown) after an unclear answer, and never a second wake line.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_app_host::AppHost;
use rightkit_chat_bridge_adapters::chat::deliver_codex::wake_parked;
use rightkit_chat_bridge_adapters::chat::store::{ReplyRoute, Store};
use rightkit_chat_bridge_adapters::chat::{codex_hook, local_identity};

const CHILD: &str = "RK_PARKED_LINE_CHILD";
const NAME: &str = "parked_codex::an_unclear_wake_line_does_not_also_tell_the_sender_held";

struct Host(PathBuf);

impl AppHost for Host {
    fn state_root(&self) -> Option<PathBuf> {
        Some(self.0.join("state"))
    }
    fn env_var(&self, key: &str) -> Option<OsString> {
        (key == "CODEX_HOME").then(|| self.0.join("codex").into_os_string())
    }
}

#[test]
fn an_unclear_wake_line_does_not_also_tell_the_sender_held() {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        parked_pass(&root);
        return;
    }
    for (case, script, mode) in [
        ("unclear", r#"echo line >> "$0.lines""#, 0o755),
        ("refused", "exit 1", 0o755),
        ("unstartable", "exit 0", 0o644),
    ] {
        let root = std::env::temp_dir().join(format!("rk-line-{case}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("codex")).expect("folder");
        let codex = root.join("codex-program");
        std::fs::write(&codex, format!("#!/bin/sh\n{script}\n")).expect("program");
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(mode)).expect("mode");
        let status = Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", NAME, "--nocapture"])
            .env(CHILD, &root)
            .env("RIGHTKIT_CODEX_BIN", &codex)
            .status()
            .expect("child");
        let lines = std::fs::read_to_string(root.join("codex-program.lines")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        assert!(status.success(), "{case}: {status}");
        if case == "unclear" {
            assert_eq!(lines.lines().count(), 1, "one wake line: {lines:?}");
        }
    }
}

fn parked_pass(root: &Path) {
    assert!(rightkit_app_host::install(Box::new(Host(
        root.to_path_buf()
    ))));
    let seen = root.join("state/chat/codex-hook-seen");
    std::fs::create_dir_all(&seen).expect("folder");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_secs();
    std::fs::write(seen.join("thread"), format!("{} StopEnded", now - 5)).expect("beat");
    let store = Store::open_default().expect("store");
    store
        .save_reply_route(&ReplyRoute {
            msg_id: "m-1".to_string(),
            from_device: local_identity(&store).expect("identity").alias,
            from_session: "sender".to_string(),
            to_session: "thread".to_string(),
            to_name: String::new(),
            created_ms: 0,
            mesh_device_id: None,
            payload_hash: String::new(),
            to_pid: None,
            to_start: None,
            to_cwd: None,
            notify: false,
        })
        .expect("route");
    codex_hook::enqueue("thread", "m-1", "a message").expect("enqueue");
    codex_hook::park("thread", "m-1");
    std::fs::File::options()
        .write(true)
        .open(root.join("state/chat/codex-inbox/thread/parked/m-1"))
        .expect("park record")
        .set_modified(SystemTime::now() - Duration::from_secs(3600))
        .expect("age");

    wake_parked();
    wake_parked();

    let answers: Vec<_> = store
        .receipts_after("sender", 0)
        .into_iter()
        .filter(|u| u.msg_id == "m-1")
        .collect();
    let unclear = root.ends_with(format!(
        "rk-line-unclear-{}",
        std::os::unix::process::parent_id()
    ));
    let states: Vec<&str> = answers.iter().map(|u| u.state.as_str()).collect();
    assert_eq!(states, [if unclear { "sent" } else { "held" }]);
    assert_eq!(
        answers[0].detail.contains("unknown"),
        unclear,
        "{answers:?}"
    );
    assert!(!codex_hook::take_parked("thread", "m-1"), "still parked");
}
