//! End-to-end tests for `publish_download` on the real file system (and, on Windows, the real
//! scanner).
#![cfg(feature = "fs")]

#[cfg(windows)]
use rightkit_fs::PublishDownloadError;
use rightkit_fs::{publish_download, NameOptions};
use std::path::{Path, PathBuf};
use std::sync::Barrier;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rk-download-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn entries(d: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn save(d: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    publish_download(d, name, bytes, &NameOptions::default()).unwrap()
}

#[test]
fn a_taken_name_is_numbered_and_never_overwritten() {
    let d = dir("taken");
    std::fs::write(d.join("a.txt"), b"mine").unwrap();
    std::fs::create_dir(d.join("a (1).txt")).unwrap();
    let path = save(&d, "a.txt", b"new");
    assert_eq!(path, d.join("a (2).txt"));
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    assert_eq!(std::fs::read(d.join("a.txt")).unwrap(), b"mine");
    assert_eq!(entries(&d), ["a (1).txt", "a (2).txt", "a.txt"]);
    let _ = std::fs::remove_dir_all(&d);
}

/// Many writers race for one name, so some meet a taken name only at the publish step.
#[test]
fn concurrent_saves_of_one_name_never_overwrite_each_other() {
    const WRITERS: usize = 8;
    for round in 0..20 {
        let d = dir("race");
        let barrier = Barrier::new(WRITERS);
        let saved: Vec<(PathBuf, String)> = std::thread::scope(|scope| {
            let writers: Vec<_> = (0..WRITERS)
                .map(|i| {
                    let (d, barrier) = (&d, &barrier);
                    scope.spawn(move || {
                        let body = format!("writer {i}");
                        barrier.wait();
                        (save(d, "a.txt", body.as_bytes()), body)
                    })
                })
                .collect();
            writers.into_iter().map(|w| w.join().unwrap()).collect()
        });
        for (path, body) in &saved {
            assert_eq!(
                std::fs::read_to_string(path).unwrap(),
                *body,
                "round {round}"
            );
        }
        let mut paths: Vec<_> = saved.iter().map(|(path, _)| path).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), WRITERS, "round {round}: {saved:?}");
        let names = entries(&d);
        assert_eq!(names.len(), WRITERS, "round {round}: {names:?}");
        assert!(!names.iter().any(|n| n.contains(".rktmp-")), "{names:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn a_hostile_name_stays_inside_the_folder() {
    let d = dir("hostile");
    let options = NameOptions {
        fallback: "attachment",
        ..NameOptions::default()
    };
    let path = publish_download(&d, "../../x.txt", b"1", &options).unwrap();
    assert_eq!(path, d.join("x.txt"));
    let path = publish_download(&d, "..", b"2", &options).unwrap();
    assert_eq!(path, d.join("attachment"));
    assert_eq!(entries(&d), ["attachment", "x.txt"]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_missing_folder_is_an_error_and_is_not_created() {
    let d = dir("missing");
    let target = d.join("gone");
    assert!(publish_download(&target, "a.txt", b"1", &NameOptions::default()).is_err());
    assert!(entries(&d).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}

/// The standard antivirus test string, in two halves so this source file is not flagged. Needs
/// Microsoft Defender to be on; it raises a threat notice. If real-time protection stops the write
/// before the scan, this fails with another error: the scan block is then unproven on that machine.
#[cfg(windows)]
#[test]
fn a_threat_is_not_saved_and_leaves_nothing() {
    let d = dir("threat");
    let eicar = [
        r"X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR-STANDARD-",
        "ANTIVIRUS-TEST-FILE!$H+H*",
    ]
    .concat();
    let saved = publish_download(&d, "eicar.com", eicar.as_bytes(), &NameOptions::default());
    assert!(
        matches!(saved, Err(PublishDownloadError::Blocked)),
        "{saved:?}"
    );
    assert!(entries(&d).is_empty());
    let _ = std::fs::remove_dir_all(&d);
}
