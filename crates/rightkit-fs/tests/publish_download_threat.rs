//! `publish_download` with the real Windows scanner and a file it knows as a threat.
#![cfg(all(windows, feature = "fs"))]

use rightkit_fs::{publish_download, NameOptions, PublishDownloadError};
use std::path::Path;
use std::process::Command;

/// Stops the test unless Microsoft Defender says that it scans `dir`. It only asks: no setting
/// changes. In an excluded folder Defender finds nothing, so the block cannot be proven there.
fn needs_a_scanned_folder(dir: &Path) {
    let asked = Command::new(r"C:\Program Files\Windows Defender\MpCmdRun.exe")
        .args(["-CheckExclusion", "-Path"])
        .arg(dir)
        .output();
    match asked.as_ref().map(|answer| answer.status.code()) {
        Ok(Some(1)) => {}
        Ok(Some(0)) => panic!(
            "BLOCKED: Defender excludes {}; set TEMP to a folder that it scans",
            dir.display()
        ),
        _ => panic!(
            "BLOCKED: Defender does not say whether it scans {}: {asked:?}",
            dir.display()
        ),
    }
}

/// The standard antivirus test string, in two halves so this source file is not flagged. If
/// real-time protection stops the write before the scan, this fails with another error: the scan
/// block is then unproven on that machine.
#[test]
#[ignore = "raises a Microsoft Defender threat notice; needs Defender on and TEMP in a folder it scans"]
fn a_threat_is_not_saved_and_leaves_nothing() {
    let d = std::env::temp_dir().join(format!("rk-download-threat-{}", std::process::id()));
    needs_a_scanned_folder(&std::env::temp_dir());
    std::fs::create_dir_all(&d).unwrap();
    let eicar = [
        r"X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR-STANDARD-",
        "ANTIVIRUS-TEST-FILE!$H+H*",
    ]
    .concat();
    let saved = publish_download(&d, "eicar.com", eicar.as_bytes(), &NameOptions::default());
    let left: Vec<_> = std::fs::read_dir(&d)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    let _ = std::fs::remove_dir_all(&d);
    assert!(
        matches!(saved, Err(PublishDownloadError::Blocked)),
        "{saved:?}"
    );
    assert!(left.is_empty(), "{left:?}");
}
