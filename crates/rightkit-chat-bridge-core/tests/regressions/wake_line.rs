//! A late wake line says "nothing is waiting" only when the hook has its own record that the
//! message was handed over or refused. An empty inbox proves neither.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use rightkit_chat_bridge_core::chat::codex_hook;
use rightkit_chat_bridge_core::chat::envelope::wake_line_from;

const CHILD: &str = "RK_WAKE_CHILD";

struct Host;

impl rightkit_app_host::AppHost for Host {
    fn state_root(&self) -> Option<PathBuf> {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("state"))
    }
}

/// The child side of [`hook`]; does nothing when run as an ordinary test.
#[test]
fn child_hook() {
    if std::env::var_os(CHILD).is_some() {
        assert!(rightkit_app_host::install(Box::new(Host)));
        assert_eq!(codex_hook::run_hook(), 0);
    }
}

/// What the Codex hook prints for a wake line naming `id`.
fn hook(home: &Path, id: &str) -> String {
    let event = serde_json::json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": "thread-1",
        "prompt": wake_line_from("a chat", id),
    });
    let mut child = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "wake_line::child_hook",
            "--nocapture",
            "--test-threads=1",
        ])
        .env_clear()
        .env(CHILD, "1")
        .env("HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(event.to_string().as_bytes())
        .expect("write the event");
    let done = child.wait_with_output().expect("hook ends");
    assert!(done.status.success());
    String::from_utf8_lossy(&done.stdout).into_owned()
}

#[test]
fn an_empty_inbox_alone_does_not_say_nothing_is_waiting() {
    let home = std::env::temp_dir().join(format!("rk-wake-line-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let claimed = home.join("state/chat/codex-inbox/thread-1/claimed");
    std::fs::create_dir_all(&claimed).expect("inbox");

    let unknown = hook(&home, "m-unknown");
    assert!(
        !unknown.contains("nothing new is waiting"),
        "told the chat nothing is waiting on no record: {unknown}"
    );
    // With the hook's own record the chat is told.
    std::fs::write(claimed.join("m-refused.refused"), "too large").expect("record");
    let known = hook(&home, "m-refused");
    assert!(known.contains("nothing new is waiting"), "{known}");
    let _ = std::fs::remove_dir_all(&home);
}
