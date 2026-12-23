#![cfg(unix)]
use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn repo_local_fake_tool_on_path_is_never_resolved_or_executed() {
    crate::test_path::set();
    static PATH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("legion-fake-gh-{}", std::process::id()));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let marker = root.join("EXECUTED");
    for name in ["gh", "legionfaketool"] {
        let script = bin.join(name);
        std::fs::write(
            &script,
            format!("#!/bin/sh\n/usr/bin/touch '{}'\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let saved = std::env::var_os("PATH");
    let mut entries = vec![bin.clone(), PathBuf::from("bin"), PathBuf::from(".")];
    if let Some(saved) = &saved {
        entries.extend(std::env::split_paths(saved));
    }
    let poisoned = std::env::join_paths(entries).unwrap();
    let gh = trusted_tool_path_in(&root, "gh", Some(poisoned.clone()));
    let fake = trusted_tool_path_in(&root, "legionfaketool", Some(poisoned));
    assert!(gh.is_none_or(|path| !path.starts_with(&root)));
    assert!(fake.is_none(), "repo-local tool must not resolve");
    assert!(trusted_tool_path(&root, "../gh").is_none());
    assert!(!marker.exists());
    let _ = std::fs::remove_dir_all(&root);
}
