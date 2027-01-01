//! Who holds a file, and ending only the holder that is meant.
#![cfg(windows)]

use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rightkit_child_process::file_holders::{end_holders_of, holders_of};

/// Another program that holds `file` for itself alone, as WebView2 holds the lock of its profile.
fn hold(file: &Path) -> Child {
    let script = format!(
        "$f=[IO.File]::Open('{}','OpenOrCreate','ReadWrite','None'); Start-Sleep 120",
        file.display()
    );
    let child = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    while !held(file) {
        assert!(Instant::now() < until, "the file was never held");
        std::thread::sleep(Duration::from_millis(100));
    }
    child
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

#[test]
fn only_the_named_holder_of_a_file_is_ended() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lockfile");
    let mut child = hold(&file);

    let pids: Vec<u32> = holders_of(&file).unwrap().iter().map(|h| h.pid()).collect();
    assert_eq!(pids, [child.id()]);

    let wait = Duration::from_secs(10);
    assert!(end_holders_of(&file, "msedgewebview2.exe", wait)
        .unwrap()
        .is_empty());
    assert!(held(&file), "a holder of another name was ended");

    assert_eq!(
        end_holders_of(&file, "PowerShell.EXE", wait).unwrap(),
        [child.id()]
    );
    child.wait().unwrap();
    assert!(!held(&file));
    assert!(holders_of(&file).unwrap().is_empty());
}
