//! `sweep_owned_temps`: only a dead writer of this computer loses its temp.
#![cfg(all(unix, feature = "fs"))]

use rightkit_fs::{sweep_owned_temps, sweep_owned_temps_in_local_only_dir, OwnedTemp};
use std::path::{Path, PathBuf};

const OWNER: &str = "test:owned-sweep";

fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

/// Whether the temp's record names this computer and its machine id, which removal requires. A
/// Linux container without a machine id records none.
fn identified(temp: &Path) -> bool {
    let mut record = temp.to_path_buf().into_os_string();
    record.push(".rkowner");
    let text = std::fs::read_to_string(record).unwrap();
    text.contains("\nhost=") && text.contains("\nmachine=")
}

/// A temp as a killed writer leaves it, with each record line passed through `edit`.
fn leftover(target: &Path, edit: impl Fn(&str) -> Option<String>) -> PathBuf {
    let reserved = OwnedTemp::create(target, OWNER).unwrap();
    let temp = reserved.path().to_path_buf();
    std::mem::forget(reserved);
    let mut record = temp.clone().into_os_string();
    record.push(".rkowner");
    let text = std::fs::read_to_string(&record).unwrap();
    let edited: String = text
        .lines()
        .filter_map(|line| edit(line).map(|line| line + "\n"))
        .collect();
    std::fs::write(&record, edited).unwrap();
    temp
}

#[test]
fn another_computers_temp_is_never_removed() {
    let dir = tempfile::tempdir().unwrap();
    let dead = dead_pid();
    let die = |line: &str| {
        if line.starts_with("pid=") {
            format!("pid={dead}")
        } else {
            line.to_string()
        }
    };
    let local = leftover(&dir.path().join("local.mp4"), |line| Some(die(line)));
    let foreign = leftover(&dir.path().join("foreign.mp4"), |line| {
        Some(if line.starts_with("host=") {
            "host=another-computer.invalid".to_string()
        } else {
            die(line)
        })
    });
    let unnamed = leftover(&dir.path().join("unnamed.mp4"), |line| {
        (!line.starts_with("host=")).then(|| die(line))
    });

    // Same name, another computer.
    let namesake = leftover(&dir.path().join("namesake.mp4"), |line| {
        Some(if line.starts_with("machine=") {
            format!("machine={}", "0".repeat(64))
        } else {
            die(line)
        })
    });
    // No identity on record, as an older record has none.
    let unidentified = leftover(&dir.path().join("unidentified.mp4"), |line| {
        (!line.starts_with("machine=")).then(|| die(line))
    });

    let removable = identified(&local);
    let report = sweep_owned_temps(dir.path(), OWNER).unwrap();

    assert_eq!(report.removed, usize::from(removable));
    assert_eq!(report.retained_unknown, if removable { 4 } else { 5 });
    assert_eq!(local.exists(), !removable);
    assert!(foreign.exists());
    assert!(unnamed.exists());
    assert!(namesake.exists());
    assert!(unidentified.exists());
}

#[test]
fn only_the_local_folder_sweep_removes_a_temp_from_before_a_reboot() {
    let dir = tempfile::tempdir().unwrap();
    let dead = dead_pid();
    let die = |line: &str| {
        if line.starts_with("pid=") {
            format!("pid={dead}")
        } else {
            line.to_string()
        }
    };
    let rebooted = leftover(&dir.path().join("rebooted.mp4"), |line| {
        Some(if line.starts_with("boot=") {
            format!("boot={}", "0".repeat(64))
        } else {
            die(line)
        })
    });
    let foreign = leftover(&dir.path().join("foreign.mp4"), |line| {
        Some(if line.starts_with("machine=") {
            format!("machine={}", "0".repeat(64))
        } else {
            die(line)
        })
    });
    let removable = identified(&rebooted);

    let report = sweep_owned_temps(dir.path(), OWNER).unwrap();

    assert_eq!(report.removed, 0);
    assert!(rebooted.exists());

    let report = sweep_owned_temps_in_local_only_dir(dir.path(), OWNER).unwrap();

    assert_eq!(report.removed, usize::from(removable));
    assert_eq!(rebooted.exists(), !removable);
    assert!(foreign.exists());
}
