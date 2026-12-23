//! Windows `PATH` discovery of vendor CLIs: entries with spaces and empty
//! segments, `PATHEXT` precedence, and a missing CLI. Its own test binary
//! because it replaces the process `PATH`.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rightkit_agents::discovery::find_binary;

static ENV: Mutex<()> = Mutex::new(());

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-path-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch directory");
    dir
}

/// `find_binary` with `PATH` holding only `dir` between empty segments.
fn find_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let _env = ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let previous = (std::env::var_os("PATH"), std::env::var_os("PATHEXT"));
    std::env::set_var("PATH", format!(";;{};", dir.display()));
    std::env::set_var("PATHEXT", ".COM;.EXE;.BAT;.CMD");
    let found = find_binary(name);
    for (key, value) in [("PATH", previous.0), ("PATHEXT", previous.1)] {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
    found
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .expect("file name")
        .to_string_lossy()
        .to_ascii_lowercase()
}

#[test]
fn a_cli_in_a_folder_with_spaces_is_found_and_exe_wins_over_cmd() {
    let dir = scratch("vendor cli with spaces");
    std::fs::write(dir.join("claude.cmd"), b"@echo off\r\n").unwrap();
    let cmd_only = find_in(&dir, "claude").expect(".cmd shim is found");
    assert_eq!(file_name(&cmd_only), "claude.cmd");
    assert_eq!(cmd_only.parent(), Some(dir.as_path()));

    std::fs::write(dir.join("claude.exe"), b"discovery-only fixture").unwrap();
    let both = find_in(&dir, "claude").expect(".exe is found");
    assert_eq!(file_name(&both), "claude.exe");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_cli_is_not_matched_by_unrelated_files() {
    let dir = scratch("unrelated binaries");
    std::fs::write(dir.join("other_tool.exe"), b"other").unwrap();
    std::fs::write(dir.join("not_claude.cmd"), b"other").unwrap();
    assert_eq!(find_in(&dir, "claude"), None);
    let _ = std::fs::remove_dir_all(&dir);
}
