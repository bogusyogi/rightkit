//! A message parked for a busy Codex chat whose rollout can no longer be read must not wait for
//! ever, and a chat known to be busy is not steered.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_app_host::AppHost;
use rightkit_chat_bridge_core::chat::codex_hook;
use rightkit_chat_bridge_core::chat::deliver_codex::{
    ChatState, PARKED_FOR, ParkedStep, chat_state_of, parked_step,
};

const CHILD: &str = "RK_PARKED_CHILD";

struct Host(PathBuf);

impl AppHost for Host {
    fn state_root(&self) -> Option<PathBuf> {
        Some(self.0.join("state"))
    }
    fn env_var(&self, key: &str) -> Option<OsString> {
        (key == "CODEX_HOME").then(|| self.0.join("codex").into_os_string())
    }
}

fn heartbeat(root: &Path, thread: &str, age_secs: u64) {
    let seen = root.join("state/chat/codex-hook-seen");
    std::fs::create_dir_all(&seen).expect("folder");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_secs();
    std::fs::write(seen.join(thread), format!("{} PostToolUse", now - age_secs)).expect("beat");
}

fn park(root: &Path, thread: &str, id: &str, waited_secs: u64) {
    codex_hook::enqueue(thread, id, "a message").expect("enqueue");
    codex_hook::park(thread, id);
    let record = root
        .join("state/chat/codex-inbox")
        .join(thread)
        .join("parked")
        .join(id);
    std::fs::File::options()
        .write(true)
        .open(record)
        .expect("park record")
        .set_modified(SystemTime::now() - Duration::from_secs(waited_secs))
        .expect("age");
}

fn in_child(name: &str, run: fn(&Path)) {
    if let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) {
        assert!(rightkit_app_host::install(Box::new(Host(root.clone()))));
        run(&root);
        return;
    }
    let root = std::env::temp_dir().join(format!("rk-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("codex")).expect("folder");
    let test = format!("parked_codex::{name}");
    let status = Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", &test, "--nocapture"])
        .env(CHILD, &root)
        .status()
        .expect("child");
    let _ = std::fs::remove_dir_all(&root);
    assert!(status.success(), "{status}");
}

#[test]
fn a_parked_message_does_not_wait_for_ever_on_an_unreadable_chat() {
    in_child(
        "a_parked_message_does_not_wait_for_ever_on_an_unreadable_chat",
        unreadable_chat,
    );
}

fn unreadable_chat(root: &Path) {
    let long = 24 * 3600;
    heartbeat(root, "quiet", long);
    heartbeat(root, "busy", 5);
    heartbeat(root, "fresh", 3600);
    park(root, "quiet", "m-quiet", long);
    park(root, "unknown", "m-unknown", long);
    park(root, "busy", "m-busy", long);
    park(root, "fresh", "m-fresh", 60);

    let step = |thread: &str| parked_step(chat_state_of(thread, true), true);
    assert_eq!(chat_state_of("busy", true), ChatState::Busy);
    assert_eq!(step("busy"), ParkedStep::Wait, "a busy chat is not steered");
    assert_eq!(step("fresh"), ParkedStep::Wait, "the wait has only begun");

    for (thread, id) in [("quiet", "m-quiet"), ("unknown", "m-unknown")] {
        assert!(
            codex_hook::parked(PARKED_FOR)
                .iter()
                .any(|p| p.thread == thread && p.id == id)
        );
        assert_eq!(step(thread), ParkedStep::Queue, "{thread} waits for ever");
        assert!(codex_hook::take_parked(thread, id));
        assert!(!codex_hook::take_parked(thread, id), "a second wake line");
        assert!(codex_hook::parked(PARKED_FOR).iter().all(|p| p.id != id));
    }
}
