//! A subagent's tool call is not the chat's own turn: the hook must not record it as the chat
//! being busy. The hook runs as the harness runs it, in its own process with the event on stdin.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use rightkit_chat_bridge_core::chat::codex_hook;

const CHILD: &str = "RK_HOOK_CHILD";

/// The host app's one answer the hook needs: where its state folder is.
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
        assert_eq!(codex_hook::run_claude_hook(), 0);
    }
}

fn hook(home: &Path, event: &str) {
    let mut child = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "subagent_hook::child_hook",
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
        .write_all(event.as_bytes())
        .expect("write the event");
    let done = child.wait_with_output().expect("hook ends");
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
}

/// Files named for `session` anywhere under `dir`, inside a `claude-hook-seen` folder.
fn heartbeats(dir: &Path, session: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(heartbeats(&path, session));
        } else if path.to_string_lossy().contains("claude-hook-seen")
            && entry.file_name().to_string_lossy().contains(session)
        {
            found.push(path);
        }
    }
    found
}

#[test]
fn a_subagent_tool_call_does_not_mark_the_parent_chat_busy() {
    let home = std::env::temp_dir().join(format!("rk-subagent-hook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).expect("home");
    let event = |session: &str, agent: &str| {
        format!(
            r#"{{"hook_event_name":"PostToolUse","session_id":"{session}","tool_name":"Bash"{agent}}}"#
        )
    };

    hook(&home, &event("own-turn-1", ""));
    assert!(
        !heartbeats(&home, "own-turn-1").is_empty(),
        "the chat's own tool call records a heartbeat"
    );
    hook(&home, &event("subagent-1", r#","agent_id":"a1""#));
    assert_eq!(
        heartbeats(&home, "subagent-1"),
        Vec::<PathBuf>::new(),
        "a subagent's tool call marked the parent chat busy"
    );
    let _ = std::fs::remove_dir_all(&home);
}
