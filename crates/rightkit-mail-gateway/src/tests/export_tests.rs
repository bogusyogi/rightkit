//! The export folder on its own: neutral names, the inert-extension list, confinement, caps and
//! the scan hook, with a scratch folder and stub scanners.
use super::TempDir;
use crate::export::{
    clear, has_room_for, scan_within, store_with, stored_extension, ExportError, ScanVerdict,
    Stored, DIR_CAP, DIR_FILES_MAX, FILE_CAP, MIN_CHARGE,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn clean(_: &Path) -> ScanVerdict {
    ScanVerdict::Clean
}

fn put_full(root: &Path, agent: &str, name: &str, bytes: &[u8]) -> Result<Stored, ExportError> {
    store_with(root, agent, name, bytes, &clean)
}

fn put(root: &Path, agent: &str, name: &str, bytes: &[u8]) -> Result<PathBuf, ExportError> {
    put_full(root, agent, name, bytes).map(|s| s.path)
}

fn file_name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
}

#[test]
fn only_inert_extensions_are_kept_and_the_rest_become_blocked() {
    let kept = [
        "pdf", "txt", "csv", "png", "jpg", "jpeg", "gif", "webp", "heic", "tif", "tiff", "bmp",
        "docx", "xlsx", "pptx", "odt", "ods", "odp", "rtf", "md", "json", "xml", "eml", "ics",
        "vcf", "zip", "mp3", "wav", "m4a", "mp4", "mov",
    ];
    for e in kept {
        assert_eq!(
            stored_extension(&format!("f.{e}")),
            (format!(".{e}"), false),
            "{e}"
        );
    }
    let run_code = [
        "exe", "lnk", "bat", "cmd", "js", "vbs", "scr", "hta", "ps1", "msi", "jar", "html", "svg",
        "docm", "dll", "com", "reg", "gz", "7z",
    ];
    for e in run_code {
        assert_eq!(
            stored_extension(&format!("f.{e}")),
            (".blocked".into(), true),
            "{e}"
        );
    }
    let cases = [
        ("report.pdf", ".pdf", false),
        ("REPORT.PDF", ".pdf", false),
        ("a.Pdf", ".pdf", false),
        ("a.ExE", ".blocked", true),
        ("A.EXE", ".blocked", true),
        ("a.pdf.exe", ".blocked", true),
        ("a.PDF.ExE", ".blocked", true),
        ("a.exe.pdf", ".pdf", false),
        ("a.exe.", ".blocked", true),
        ("a.exe ", ".blocked", true),
        ("a.exe::$DATA", ".blocked", true),
        ("a.pdf:evil.exe", ".blocked", true),
        ("a.p\u{200B}df", ".blocked", true),
        ("a.pd\u{0}f", ".blocked", true),
        ("a.\u{202E}fdp", ".blocked", true),
        ("..\\..\\x.txt", ".txt", false),
        ("noextension", "", false),
        ("CON", "", false),
        ("", "", false),
        ("   ", "", false),
    ];
    for (raw, ext, blocked) in cases {
        assert_eq!(stored_extension(raw), (ext.to_string(), blocked), "{raw:?}");
    }
}

#[test]
fn files_get_neutral_numbered_names_with_no_sender_text() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    let a = put_full(&root, "agent-1", "SECRET-invoice.pdf", b"one").unwrap();
    let b = put_full(&root, "agent-1", "SECRET-invoice.pdf", b"two").unwrap();
    let c = put_full(&root, "agent-1", "../../SECRET.PDF.ExE", b"three").unwrap();
    let d = put_full(&root, "agent-1", "CON", b"four").unwrap();
    assert_eq!(file_name(&a.path), "attachment-1.pdf");
    assert_eq!(file_name(&b.path), "attachment-2.pdf");
    assert_eq!(file_name(&c.path), "attachment-3.blocked");
    assert_eq!(file_name(&d.path), "attachment-4");
    assert_eq!(
        [
            a.extension_blocked,
            b.extension_blocked,
            c.extension_blocked,
            d.extension_blocked
        ],
        [false, false, true, false]
    );
    for s in [&a, &b, &c, &d] {
        assert_eq!(s.path.parent(), Some(root.join("agent-1").as_path()));
        assert!(!s.path.to_string_lossy().to_lowercase().contains("secret"));
    }
    assert_eq!(std::fs::read(&a.path).unwrap(), b"one");
    assert_eq!(std::fs::read(&b.path).unwrap(), b"two");
    assert_eq!(c.size, 5);
    // Another agent has its own folder and its own numbering.
    let e = put(&root, "agent-2", "x.txt", b"five").unwrap();
    assert_eq!(e.parent(), Some(root.join("agent-2").as_path()));
    assert_eq!(file_name(&e), "attachment-1.txt");
}

#[test]
fn the_number_follows_the_highest_one_present() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    let dir = root.join("a");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("attachment-7.txt"), b"x").unwrap();
    std::fs::write(dir.join("attachment-3.blocked"), b"x").unwrap();
    std::fs::write(dir.join("notes.txt"), b"x").unwrap();
    std::fs::write(dir.join("attachment-x.txt"), b"x").unwrap();
    assert_eq!(
        file_name(&put(&root, "a", "f.csv", b"y").unwrap()),
        "attachment-8.csv"
    );
}

#[test]
fn a_hostile_name_cannot_leave_the_folder() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    for raw in [
        "../../outside.txt",
        "..\\outside.txt",
        "/tmp/outside.txt",
        "C:\\outside.txt",
    ] {
        let p = put(&root, "agent-1", raw, b"x").unwrap();
        assert_eq!(p.parent(), Some(root.join("agent-1").as_path()), "{raw}");
        assert!(file_name(&p).starts_with("attachment-"), "{raw}");
    }
    assert!(!tmp.0.join("outside.txt").exists());
    assert!(!root.join("outside.txt").exists());
}

#[test]
fn agent_ids_that_are_not_one_plain_component_are_refused() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    let long = "a".repeat(65);
    for bad in [
        "",
        "..",
        ".",
        "a/b",
        "a\\b",
        "../x",
        "x y",
        "C:",
        long.as_str(),
    ] {
        assert_eq!(
            put(&root, bad, "f.txt", b"x"),
            Err(ExportError::Unsafe),
            "{bad:?}"
        );
    }
    assert!(!tmp.0.join("x").exists());
}

#[test]
fn a_file_over_the_per_file_cap_is_refused() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    let at_cap = vec![0u8; FILE_CAP as usize];
    assert!(put(&root, "a", "ok.bin", &at_cap).is_ok());
    let over = vec![0u8; FILE_CAP as usize + 1];
    assert_eq!(
        put(&root, "a", "big.bin", &over),
        Err(ExportError::TooLarge)
    );
}

#[test]
fn a_full_folder_refuses_and_nothing_is_deleted() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    put(&root, "a", "seed.txt", b"x").unwrap();
    let filler = root.join("a").join("filler.bin");
    std::fs::File::create(&filler)
        .unwrap()
        .set_len(DIR_CAP - 2 * MIN_CHARGE)
        .unwrap();
    // seed (charged 4 KiB) + filler + a small file (4 KiB) = exactly the cap.
    assert!(put(&root, "a", "fits.txt", &[7u8; 9]).is_ok());
    assert_eq!(put(&root, "a", "over.txt", b"y"), Err(ExportError::DirFull));
    assert!(filler.exists() && root.join("a").join("attachment-1.txt").exists());
    // The cap is per agent.
    assert!(put(&root, "b", "fine.txt", b"y").is_ok());
}

#[test]
fn a_tiny_file_is_charged_at_least_4_kib() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    put(&root, "a", "seed.txt", b"x").unwrap();
    let filler = root.join("a").join("filler.bin");
    std::fs::File::create(&filler)
        .unwrap()
        .set_len(DIR_CAP - MIN_CHARGE - 100)
        .unwrap();
    // 100 bytes of room by plain size, but a 1-byte file costs 4 KiB.
    assert!(!has_room_for(&root, "a", 1));
    assert_eq!(put(&root, "a", "tiny.txt", b"y"), Err(ExportError::DirFull));
}

#[test]
fn the_folder_holds_at_most_500_files() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    let dir = root.join("a");
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..DIR_FILES_MAX - 1 {
        std::fs::write(dir.join(format!("old{i}.txt")), b"").unwrap();
    }
    assert!(has_room_for(&root, "a", 1));
    assert!(put(&root, "a", "last.txt", b"y").is_ok());
    assert!(!has_room_for(&root, "a", 1));
    assert_eq!(put(&root, "a", "more.txt", b"y"), Err(ExportError::DirFull));
    assert_eq!(entries(&dir), DIR_FILES_MAX);
    assert!(put(&root, "b", "fine.txt", b"y").is_ok());
}

#[test]
fn a_flagged_file_is_removed_and_reported() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    let r = store_with(&root, "a", "bad.exe", b"x", &|_| ScanVerdict::Threat);
    assert_eq!(r, Err(ExportError::Blocked));
    assert_eq!(entries(&root.join("a")), 0);
}

#[test]
fn an_unfinished_scan_removes_the_file_and_is_reported() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    let r = store_with(&root, "a", "f.pdf", b"x", &|_| ScanVerdict::Incomplete);
    assert_eq!(r, Err(ExportError::ScanIncomplete));
    assert_eq!(entries(&root.join("a")), 0);
    // A scanner that outlives its wait gives the same answer, in time.
    let started = Instant::now();
    let slow = |p: &Path| {
        scan_within(Duration::from_millis(50), p.to_path_buf(), |_| {
            std::thread::sleep(Duration::from_secs(3));
            ScanVerdict::Clean
        })
    };
    let r = store_with(&root, "a", "f.pdf", b"x", &slow);
    assert_eq!(r, Err(ExportError::ScanIncomplete));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(entries(&root.join("a")), 0);
}

#[test]
fn scan_within_returns_the_verdict_a_panic_and_a_zero_wait() {
    let p = PathBuf::from("x");
    let wait = Duration::from_secs(5);
    assert_eq!(
        scan_within(wait, p.clone(), |_| ScanVerdict::Threat),
        ScanVerdict::Threat
    );
    assert_eq!(
        scan_within(wait, p.clone(), |_| ScanVerdict::Clean),
        ScanVerdict::Clean
    );
    let panicked = scan_within(wait, p.clone(), |_| panic!("scanner failed"));
    assert_eq!(panicked, ScanVerdict::Incomplete);
    let zero = scan_within(Duration::ZERO, p, |_| ScanVerdict::Clean);
    assert_eq!(zero, ScanVerdict::Incomplete);
}

#[cfg(unix)]
#[test]
fn a_link_in_place_of_the_agent_folder_is_refused() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    let elsewhere = tmp.0.join("elsewhere");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join("agent-1")).unwrap();
    assert_eq!(
        put(&root, "agent-1", "f.txt", b"x"),
        Err(ExportError::Unsafe)
    );
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn a_planted_link_with_the_target_name_is_not_followed() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    let victim = tmp.0.join("victim.txt");
    std::fs::write(&victim, b"keep").unwrap();
    std::fs::create_dir_all(root.join("agent-1")).unwrap();
    std::os::unix::fs::symlink(&victim, root.join("agent-1").join("attachment-1.txt")).unwrap();
    let p = put(&root, "agent-1", "f.txt", b"new").unwrap();
    assert_eq!(file_name(&p), "attachment-2.txt");
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
}

#[test]
fn clear_removes_files_of_every_agent_and_nothing_outside() {
    let tmp = TempDir::new("exp");
    let root = tmp.0.join("exports");
    put(&root, "a", "1.txt", b"x").unwrap();
    put(&root, "a", "2.txt", b"x").unwrap();
    put(&root, "b", "3.txt", b"x").unwrap();
    let outside = tmp.0.join("keep.txt");
    std::fs::write(&outside, b"keep").unwrap();
    assert_eq!(clear(&root), Ok(3));
    assert_eq!(entries(&root.join("a")) + entries(&root.join("b")), 0);
    assert!(outside.exists());
    // Idempotent, and a missing root is fine.
    assert_eq!(clear(&root), Ok(0));
    assert_eq!(clear(&tmp.0.join("never-made")), Ok(0));
    // The folder works again afterwards.
    assert!(put(&root, "a", "1.txt", b"y").is_ok());
}
