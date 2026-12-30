//! Of several installed Codex programs the one that can queue into a thread is used, not simply
//! the first found. The two programs are named here, so one installed on this computer changes nothing.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use rightkit_chat_bridge_core::chat::deliver_codex::capability_among;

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
    let stale = codex(&dir.join("stale"), "usage: codex queue [OPTIONS]");
    let current = codex(
        &dir.join("current"),
        "codex queue --thread <ID> --message <TEXT>",
    );
    let chosen = capability_among(&[stale.clone(), current.clone()]);
    assert_eq!(
        chosen.path.as_deref(),
        current.to_str(),
        "the wrong Codex was chosen"
    );
    assert!(chosen.queue_supported);
    let only = capability_among(std::slice::from_ref(&stale));
    assert_eq!(only.path.as_deref(), stale.to_str());
    assert!(!only.queue_supported);
    let _ = std::fs::remove_dir_all(&dir);
}
