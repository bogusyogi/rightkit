//! Of several installed Codex programs the one that can queue into a thread is used, not simply
//! the first found. The search path is read only with `test-overrides`.
#![cfg(all(unix, feature = "test-overrides"))]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use rightkit_chat_bridge_core::chat::deliver_codex::codex_capability;

const CHILD: &str = "RK_CODEX_CHILD";

/// Runs in a process of its own, where the search path is set from the start.
#[test]
fn child_choice() {
    let Some(wanted) = std::env::var_os(CHILD).map(PathBuf::from) else {
        return;
    };
    let chosen = codex_capability();
    assert_eq!(
        chosen.path.as_deref(),
        wanted.to_str(),
        "the wrong Codex was chosen"
    );
    assert!(chosen.queue_supported);
}

fn codex(dir: &Path, queue_help: &str) -> PathBuf {
    std::fs::create_dir_all(dir).expect("folder");
    let path = dir.join("codex");
    std::fs::write(&path, format!("#!/bin/sh\necho '{queue_help}'\n")).expect("script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).expect("mode");
    path
}

#[test]
fn a_stale_codex_found_first_is_not_used() {
    let dir = std::env::temp_dir().join(format!("rk-codex-choice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    codex(&dir.join("stale"), "usage: codex queue [OPTIONS]");
    let current = codex(
        &dir.join("current"),
        "codex queue --thread <ID> --message <TEXT>",
    );
    let path = std::env::join_paths([dir.join("stale"), dir.join("current")]).expect("path");
    let done = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "child_choice", "--nocapture", "--test-threads=1"])
        .env(CHILD, &current)
        .env("PATH", path)
        .env("HOME", &dir)
        .output()
        .expect("run child");
    assert!(
        done.status.success(),
        "{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
