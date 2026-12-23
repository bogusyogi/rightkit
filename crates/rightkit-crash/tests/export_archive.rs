//! What an export admits from the crash directory, and what an upload reads back.
#![cfg(feature = "support-bundle")]

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rightkit_crash::export::{
    export_archive, read_archive_bounded, BoundedReadError, ExportLimits, ExportMode, ExportNames,
    ExportRequest, ReportAllowList,
};
use rightkit_logs::RedactionPolicy;
use serde_json::{json, Map, Value};

static SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rk-crash-export-{label}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// A crash directory with one dump, one sample and three files that are never admitted: a leftover
/// raw sample, a stray log and an unrelated file.
fn crash_dir(label: &str) -> PathBuf {
    let dir = temp_dir(label);
    let files: [(&str, &str); 5] = [
        ("dump_panic_1_2.dmp", "minidump bytes"),
        ("sample_panic_1_2.txt", "stack sample text"),
        (".sample_raw_panic_3_4.raw", "/Users/someone/private"),
        ("stray.log", "stray"),
        ("notes.txt", "notes"),
    ];
    for (name, contents) in files {
        std::fs::write(dir.join(name), contents).expect("crash file");
    }
    dir
}

fn names() -> ExportNames {
    ExportNames {
        staging_dir: "Example-diagnostics".into(),
        archive: "Example-diagnostics.zip".into(),
        fingerprint: ".Example-diagnostics.sha256".into(),
        upload_archive_prefix: "Example-diagnostics-upload-".into(),
    }
}

fn export(root: &Path, crash: Option<&Path>, mode: ExportMode, include_native: bool) -> PathBuf {
    const MIB: u64 = 1024 * 1024;
    let names = names();
    let redaction = RedactionPolicy::default();
    let summary = json!({});
    let manifest_fields = Map::new();
    let allow = ReportAllowList::default();
    export_archive(&ExportRequest {
        root,
        names: &names,
        limits: ExportLimits {
            log_tail_bytes: MIB,
            max_staged_bytes: 8 * MIB,
            max_archive_bytes: 8 * MIB,
            max_native_file_bytes: MIB,
            max_native_files: 4,
            max_report_bytes: 256 * 1024,
            max_reports: 32,
            max_report_total_bytes: 4 * MIB,
        },
        mode,
        logs: &[],
        content_events: &[],
        sanitize: &|_: &mut Value| {},
        redaction: &redaction,
        summary_name: "diagnostics.json",
        summary: &summary,
        crash_dir: crash,
        report_allow: &allow,
        include_native_dumps: include_native,
        manifest_fields: &manifest_fields,
        exported_at_ms: 1,
    })
    .expect("export")
}

/// The archive's native members (file name and bytes), sorted by name.
fn native_members(archive: &Path) -> Vec<(String, Vec<u8>)> {
    let file = std::fs::File::open(archive).expect("archive");
    let mut zip = zip::ZipArchive::new(file).expect("zip");
    let mut found = Vec::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).expect("entry");
        let name = entry.name().expect("entry name").into_owned();
        let Some((_, member)) = name.split_once("/crash/") else {
            continue;
        };
        if member.is_empty() {
            continue;
        }
        let member = member.to_string();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).expect("entry bytes");
        found.push((member, bytes));
    }
    found.sort();
    found
}

#[test]
fn the_default_archive_omits_native_artifacts() {
    let crash = crash_dir("default");
    let root = temp_dir("default-root");

    let archive = export(&root, Some(&crash), ExportMode::Local, false);

    assert_eq!(native_members(&archive), Vec::new());
    let _ = std::fs::remove_dir_all(&crash);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_opted_in_archive_includes_only_the_allowed_native_artifacts() {
    let crash = crash_dir("optin");
    let root = temp_dir("optin-root");

    let archive = export(&root, Some(&crash), ExportMode::Local, true);

    let members = native_members(&archive);
    assert_eq!(members.len(), 2, "{members:?}");
    let dumps: Vec<&Vec<u8>> = members
        .iter()
        .filter(|(name, _)| name.ends_with(".dmp"))
        .map(|(_, bytes)| bytes)
        .collect();
    assert_eq!(dumps, vec![&b"minidump bytes".to_vec()]);
    assert_eq!(
        members
            .iter()
            .filter(|(name, _)| name.ends_with(".txt"))
            .count(),
        1
    );
    let _ = std::fs::remove_dir_all(&crash);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_checked_size_and_the_sent_body_are_the_same_bytes() {
    let dir = temp_dir("upload-ok");
    let path = dir.join("archive.zip");
    std::fs::write(&path, [7u8; 64]).expect("write");

    assert_eq!(read_archive_bounded(&path, 64), Ok(vec![7u8; 64]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_archive_over_the_limit_is_refused_after_reading_at_most_one_byte_past_it() {
    let dir = temp_dir("upload-big");
    let path = dir.join("archive.zip");
    std::fs::write(&path, [1u8; 65]).expect("write");

    assert_eq!(
        read_archive_bounded(&path, 64),
        Err(BoundedReadError::TooLarge)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_upload_archive_never_shares_a_file_with_an_export_or_another_upload() {
    let root = temp_dir("upload-names");

    let local = export(&root, None, ExportMode::Local, false);
    let first = export(&root, None, ExportMode::Upload, false);
    let second = export(&root, None, ExportMode::Upload, false);

    assert_ne!(first, local);
    assert_ne!(first, second, "two uploads never share an archive path");
    assert!(first
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("Example-diagnostics-upload-")));
    let _ = std::fs::remove_dir_all(&root);
}
