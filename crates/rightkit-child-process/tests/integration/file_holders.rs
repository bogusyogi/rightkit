//! Who holds a file, and ending only the holder that is meant.

use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rightkit_child_process::file_holders::{end_holders_of, holders_of};

/// What another program runs to hold `file` for itself alone, as WebView2 holds the lock of its profile.
fn holding(file: &Path) -> String {
    format!(
        "$f=[IO.File]::Open('{}','OpenOrCreate','ReadWrite','None'); Start-Sleep 120",
        file.display()
    )
}

fn powershell(script: &str) -> Child {
    Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn wait_until_held(file: &Path) {
    let until = Instant::now() + Duration::from_secs(60);
    while !held(file) {
        assert!(Instant::now() < until, "the file was never held");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn held(file: &Path) -> bool {
    file.exists()
        && std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(7)
            .open(file)
            .is_err()
}

fn holders(file: &Path) -> Vec<u32> {
    holders_of(file).unwrap().iter().map(|h| h.pid()).collect()
}

const WAIT: Duration = Duration::from_secs(10);

/// The installed app may run beside a tester that uses its profile: its processes are no leftovers.
#[test]
fn a_holder_whose_starter_lives_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lockfile");
    let mut child = powershell(&holding(&file));
    wait_until_held(&file);
    assert_eq!(holders(&file), [child.id()]);
    assert!(end_holders_of(&file, "powershell.exe", WAIT)
        .unwrap()
        .is_empty());
    assert!(held(&file), "a holder in use was ended");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn only_the_named_holder_that_was_left_behind_is_ended() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lockfile");
    // The starter ends at once and leaves the holder behind.
    let script = holding(&file).replace('\'', "''");
    let started = powershell(&format!(
        "Start-Process powershell.exe -WindowStyle Hidden -ArgumentList '-NoProfile','-NonInteractive','-Command','{script}'"
    ))
    .wait()
    .unwrap();
    assert!(started.success());
    wait_until_held(&file);
    let left = holders(&file);
    assert_eq!(left.len(), 1);

    assert!(end_holders_of(&file, "msedgewebview2.exe", WAIT)
        .unwrap()
        .is_empty());
    assert!(held(&file), "a holder of another name was ended");

    assert_eq!(end_holders_of(&file, "PowerShell.EXE", WAIT).unwrap(), left);
    assert!(!held(&file));
    assert!(holders(&file).is_empty());
}
