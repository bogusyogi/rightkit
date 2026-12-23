//! The user's diagnostics: what the archive holds, where it lives and what clearing removes.
//!
//! One test, in its own process: the app-data root is injected once per process.

use std::io::Read as _;
use std::path::Path;

use rightkit_crash::export::ReportAllowList;
use rightkit_dictation_telemetry::diagnostics::{Diagnostics, DiagnosticsSpec};
use rightkit_dictation_telemetry::{app_paths, telemetry};

const DIAGNOSTICS: Diagnostics = Diagnostics(DiagnosticsSpec {
    app_name: "Example",
    app_version: "1.2.3",
    data_file: app_paths::app_data_file,
    settings: || serde_json::json!({}),
    content_events: &[],
    report_allow: ReportAllowList {
        kinds: &[],
        process_kinds: &[],
        app_names: &[],
        versions: &[],
        threads: &[],
        source_files: &[],
        symbol_roots: &[],
    },
    redaction_note: "redacted",
    native_included_note: "included",
    native_excluded_note: "excluded",
    upload_url: "https://example.invalid",
    max_upload_bytes: 1,
});

fn members(archive: &Path) -> Vec<(String, String)> {
    let file = std::fs::File::open(archive).expect("archive");
    let mut zip = zip::ZipArchive::new(file).expect("zip");
    let mut found = Vec::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).expect("entry");
        let name = entry.name().expect("entry name").into_owned();
        let mut text = String::new();
        entry.read_to_string(&mut text).expect("entry text");
        found.push((name, text));
    }
    found
}

fn member<'a>(members: &'a [(String, String)], name: &str) -> &'a str {
    let wanted = format!("Example-diagnostics/{name}");
    members
        .iter()
        .find(|(found, _)| *found == wanted)
        .map(|(_, text)| text.as_str())
        .unwrap_or_else(|| panic!("ZIP missing {name}"))
}

#[test]
fn diagnostics_keep_every_log_in_one_stable_archive_and_clearing_removes_them() {
    let folder = tempfile_dir();
    assert!(rightkit_dictation_core::app_paths::set_app_data_root(
        folder.clone()
    ));
    let logs = [
        (
            "events.jsonl.1",
            r#"{"ts_ms":1,"level":"info","event":"old-retained-marker","message":"private old message"}"#,
        ),
        (
            "events.jsonl",
            r#"{"ts_ms":3,"level":"error","event":"new-retained-marker","transcript":"private app text"}"#,
        ),
        (
            "engine-events.jsonl.1",
            r#"{"ts_ms":2,"level":"info","event":"old-engine-marker","message":"private engine message"}"#,
        ),
        (
            "engine-events.jsonl",
            r#"{"ts_ms":4,"level":"info","event":"new-engine-marker","text":"private engine text"}"#,
        ),
    ];
    for (name, line) in logs {
        std::fs::write(folder.join(name), format!("{line}\n")).expect("write log");
    }

    // The readable bundle lists both logs and holds nothing the user said.
    let read = DIAGNOSTICS.read().expect("read diagnostics");
    let bundle: serde_json::Value = serde_json::from_str(&read).expect("structured JSON");
    assert_eq!(bundle["sources"][0]["file_name"], "events.jsonl");
    assert_eq!(bundle["sources"][1]["file_name"], "engine-events.jsonl");
    assert!(!read.contains("private"), "{read}");

    // The archive holds every generation.
    let first = DIAGNOSTICS.export(false).expect("first archive");
    let inside = members(&first);
    assert!(member(&inside, "events.jsonl.1").contains("old-retained-marker"));
    assert!(member(&inside, "events.jsonl").contains("new-retained-marker"));
    assert!(member(&inside, "engine-events.jsonl.1").contains("old-engine-marker"));
    assert!(member(&inside, "engine-events.jsonl").contains("new-engine-marker"));
    member(&inside, "manifest.json");
    member(&inside, "diagnostics-summary.json");
    for (name, text) in &inside {
        let name = name.to_ascii_lowercase();
        for private in ["recording", "transcript", "polish-payload"] {
            assert!(!name.contains(private), "private member {name}");
        }
        assert!(!text.contains("private app text"), "{name}");
        assert!(!text.contains("private engine text"), "{name}");
    }

    // One path: reused while unchanged, replaced when a log changes.
    let second = DIAGNOSTICS.export(false).expect("unchanged archive");
    assert_eq!(first, second);
    std::fs::write(
        folder.join("events.jsonl"),
        "{\"event\":\"changed-export\"}\n",
    )
    .expect("change log");
    let replaced = DIAGNOSTICS.export(false).expect("changed archive");
    assert_eq!(first, replaced, "archive path remains stable");
    assert!(member(&members(&replaced), "events.jsonl").contains("changed-export"));
    let zips = std::fs::read_dir(replaced.parent().expect("export folder"))
        .expect("list exports")
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "zip"))
        .count();
    assert_eq!(zips, 1, "exports must not accumulate");
    assert!(folder.join("events.jsonl").is_file(), "source logs remain");

    telemetry::clear_local_logs().expect("clear local logs");
    for (name, _) in logs {
        assert!(!folder.join(name).exists(), "{name} survived clearing");
    }
    let _ = std::fs::remove_dir_all(&folder);
}

fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rk-diagnostics-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}
