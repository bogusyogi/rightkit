use rightkit_device::{DiagnosticHost, DiagnosticService, LogHost, LogService};
use rightkit_ingest_protocol::EngineRequest;
use rightkit_logs::{
    collect_diagnostics as collect_shared, tracing_log_sources, BundleMetadata, CollectionPolicy,
    DiagnosticsBundle, EventRecord, JsonlStore, Level, LogSource, RedactionPolicy,
    TracingFileConfig, DEFAULT_BATCH_CAP, LOGS_DROPPED_EVENT,
};
use serde_json::{json, Value};
use std::io;
use std::path::{Path, PathBuf};

use crate::logging;
use crate::queue::Queue;

/// Daily-file families a support bundle reads: (source name, file prefix). The shell and the
/// engine each write `<prefix>.YYYY-MM-DD.jsonl` under the logs folder.
fn log_families() -> [(&'static str, &'static str); 2] {
    [
        ("shell", crate::shell_config::config().log_family),
        ("engine", rightkit_ingest_protocol::host::host().engine_name),
    ]
}

/// Newest daily files per family that a support bundle reads.
const BUNDLE_FILES_PER_FAMILY: usize = 2;

/// The renderer writes one size-rotated JSONL file, not daily files.
const RENDERER_LOG_FILE: &str = "rightkit-renderer.events.jsonl";

const MAX_RENDERER_LOG_BYTES: u64 = 4 * 1024 * 1024;

/// Daily files of one family under `logs_dir`, oldest first, keeping at most `keep` (the newest).
/// With no files, or when the folder cannot be listed, this is the one expected today path, which
/// the collector reports as missing.
fn family_sources(logs_dir: &Path, name: &str, prefix: &str, keep: usize) -> Vec<LogSource> {
    let mut config = TracingFileConfig::new(logs_dir, prefix);
    config.max_files = keep;
    tracing_log_sources(&config, name)
}

pub fn collect_for_logs_dir(logs_dir: &Path) -> DiagnosticsBundle {
    let mut sources: Vec<LogSource> = log_families()
        .into_iter()
        .flat_map(|(name, prefix)| family_sources(logs_dir, name, prefix, BUNDLE_FILES_PER_FAMILY))
        .collect();
    sources.push(LogSource::new("renderer", logs_dir.join(RENDERER_LOG_FILE)));

    let mut policy = CollectionPolicy {
        include_rotated: false,
        ..CollectionPolicy::default()
    };
    for fragment in ["path", "dir", "root", "url", "query", "text", "output"] {
        policy
            .redaction
            .additional_key_fragments
            .insert(fragment.to_string());
    }
    collect_shared(
        &sources,
        BundleMetadata {
            app_name: rightkit_ingest_protocol::host::host().product.to_string(),
            app_version: rightkit_ingest_protocol::host::host()
                .app_version
                .to_string(),
            build: "release".to_string(),
            os: std::env::consts::OS.to_string(),
            settings: json!({}),
        },
        &policy,
    )
}

/// The renderer's size-rotated file, rotated generations included. A missing file is not an error.
fn clear_renderer_log(logs_dir: &Path) -> io::Result<()> {
    JsonlStore::new(logs_dir.join(RENDERER_LOG_FILE), MAX_RENDERER_LOG_BYTES).clear()
}

/// The shell family clears through the shell's own writer, which truncates the active daily file
/// and removes the inactive daily files of its family (`TracingGuard::clear`). Then the renderer file.
fn clear_shell_logs(logs_dir: &Path) -> io::Result<()> {
    logging::clear_file_log()?;
    clear_renderer_log(logs_dir)
}

/// The engine family clears through the engine's own writer: the engine answers `ClearLogs` by
/// calling `TracingGuard::clear` on the guard it holds.
fn clear_engine_logs(queue: &Queue) -> Result<(), String> {
    queue
        .supervisor()
        .call::<Value>(EngineRequest::ClearLogs)
        .map(|_| ())
        .map_err(|error| crate::queue::engine_error_text(&error))
}

/// What a renderer batch becomes on disk: the records to append, newest kept. The owner's cap shape: at most
/// [`DEFAULT_BATCH_CAP`] records, the oldest dropped first, and when anything was dropped one leading
/// [`LOGS_DROPPED_EVENT`] warning whose `dropped` field counts them (the marker counts toward the cap).
///
/// The cap is applied to the raw values first, so redaction and parsing run only on events that are kept (the dropped ones are
/// never touched). A kept event that does not parse is dropped and counted in the same marker; it never fails the batch.
fn batch_records(events: Vec<Value>) -> Vec<EventRecord> {
    let total = events.len();
    let keep_from = if total > DEFAULT_BATCH_CAP {
        total - (DEFAULT_BATCH_CAP - 1)
    } else {
        0
    };
    let policy = RedactionPolicy::default();
    let mut records = Vec::with_capacity(total - keep_from);
    let mut malformed = 0usize;
    for mut event in events.into_iter().skip(keep_from) {
        policy.redact_value(&mut event);
        match serde_json::from_value::<EventRecord>(event) {
            Ok(record) => records.push(record),
            Err(_) => malformed += 1,
        }
    }
    let dropped = keep_from + malformed;
    if dropped == 0 {
        return records;
    }
    let ts_ms = records.first().map_or(0, |record| record.ts_ms);
    let marker = EventRecord::new(ts_ms, Level::Warn, LOGS_DROPPED_EVENT)
        .with_field("dropped", json!(dropped as u64));
    let mut out = Vec::with_capacity(records.len() + 1);
    out.push(marker);
    out.extend(records);
    out
}

pub fn write_for_path(path: &Path, events: Vec<Value>) -> Result<(), String> {
    let store = JsonlStore::new(path, MAX_RENDERER_LOG_BYTES);
    for record in batch_records(events) {
        store
            .append(&record)
            .map_err(|error| format!("write diagnostic log: {error}"))?;
    }
    Ok(())
}

fn shell_logs_dir() -> PathBuf {
    crate::contract::app_data_root().join("logs")
}

fn renderer_log_path() -> PathBuf {
    shell_logs_dir().join(RENDERER_LOG_FILE)
}

/// The shell's diagnostic store as one rightkit-device host. A batch of renderer events is one
/// entry; the bundle and the clear operation share the same folder.
struct ShellLogHost;

impl LogHost<Vec<Value>, DiagnosticsBundle> for ShellLogHost {
    fn write(&self, events: &Vec<Value>) -> Result<(), String> {
        write_for_path(&renderer_log_path(), events.clone())
    }

    fn collect(&self) -> Result<DiagnosticsBundle, String> {
        Ok(collect_for_logs_dir(&shell_logs_dir()))
    }

    fn clear(&self) -> Result<(), String> {
        clear_shell_logs(&shell_logs_dir()).map_err(|error| error.to_string())
    }
}

impl DiagnosticHost<DiagnosticsBundle> for ShellLogHost {
    fn collect(&self) -> Result<DiagnosticsBundle, String> {
        Ok(collect_for_logs_dir(&shell_logs_dir()))
    }

    fn clear(&self) -> Result<(), String> {
        clear_shell_logs(&shell_logs_dir()).map_err(|error| error.to_string())
    }
}

type ShellLogService<'a> = LogService<'a, ShellLogHost, Vec<Value>, DiagnosticsBundle>;
type ShellDiagnosticService<'a> = DiagnosticService<'a, ShellLogHost, DiagnosticsBundle>;

#[tauri::command]
pub fn rightkit_logs_write(events: Vec<Value>) -> Result<(), String> {
    ShellLogService::new(&ShellLogHost)
        .write(&events)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn rightkit_logs_collect() -> DiagnosticsBundle {
    collect_for_logs_dir(&shell_logs_dir())
}

/// Both halves run even when one fails, so a shell error does not leave the engine family behind.
#[tauri::command]
pub async fn rightkit_logs_clear(queue: tauri::State<'_, Queue>) -> Result<(), String> {
    let shell = ShellLogService::new(&ShellLogHost)
        .clear()
        .map_err(|error| error.to_string());
    shell.and(clear_engine_logs(&queue))
}

#[tauri::command]
pub fn collect_diagnostics() -> DiagnosticsBundle {
    rightkit_logs_collect()
}

#[tauri::command]
pub async fn clear_diagnostic_logs(queue: tauri::State<'_, Queue>) -> Result<(), String> {
    let shell = ShellDiagnosticService::new(&ShellLogHost)
        .clear()
        .map_err(|error| error.to_string());
    shell.and(clear_engine_logs(&queue))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_config::config;
    use crate::test_support::install_for_tests;
    use std::fs;
    use tracing_subscriber::Registry;

    fn temp_logs_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ingest-diagnostics-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp logs dir");
        dir
    }

    fn write_line(path: &Path, event: &str) {
        let line = json!({"schema_version": 1, "ts_ms": 1, "level": "info", "event": event});
        fs::write(path, format!("{line}\n")).expect("write fixture");
    }

    #[test]
    fn bundle_reads_the_newest_two_daily_files_per_family_and_the_renderer_log() {
        install_for_tests();
        let dir = temp_logs_dir("bundle");
        let shell = config().log_family;
        let engine = rightkit_ingest_protocol::host::host().engine_name;
        write_line(&dir.join(format!("{shell}.2026-10-13.jsonl")), "old");
        write_line(&dir.join(format!("{shell}.2026-10-14.jsonl")), "mid");
        write_line(&dir.join(format!("{shell}.2026-10-15.jsonl")), "new");
        write_line(&dir.join(format!("{engine}.2026-10-15.jsonl")), "engine");
        write_line(&dir.join(RENDERER_LOG_FILE), "renderer");

        let bundle = collect_for_logs_dir(&dir);
        let names: Vec<&str> = bundle.sources.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["shell-0", "shell-1", "engine-0", "renderer"]);
        assert_eq!(
            bundle.sources[1].file_name,
            format!("{shell}.2026-10-15.jsonl"),
            "the newest shell file is last"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_writer_clear_removes_inactive_shell_days_and_leaves_the_engine_family_alone() {
        let dir = temp_logs_dir("clear");
        write_line(&dir.join("ingest-clear.2026-10-13.jsonl"), "a");
        write_line(&dir.join("ingest-clear.2026-10-14.jsonl"), "b");
        write_line(&dir.join("ingest-clear-engine.2026-10-15.jsonl"), "d");
        fs::write(dir.join("keep-me.txt"), b"x").expect("write unrelated file");

        let config = TracingFileConfig::new(dir.clone(), "ingest-clear");
        let (_layer, guard) =
            rightkit_logs::tracing_layer_checked::<Registry>(config).expect("file layer");
        guard.clear().expect("clear succeeds");

        assert!(!dir.join("ingest-clear.2026-10-13.jsonl").exists());
        assert!(!dir.join("ingest-clear.2026-10-14.jsonl").exists());
        assert!(dir.join("ingest-clear-engine.2026-10-15.jsonl").exists());
        assert!(dir.join("keep-me.txt").exists());
        drop(guard);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn renderer_clear_removes_the_renderer_log_and_keeps_other_files() {
        let dir = temp_logs_dir("renderer");
        write_line(&dir.join(RENDERER_LOG_FILE), "e");
        fs::write(dir.join("keep-me.txt"), b"x").expect("write unrelated file");

        clear_renderer_log(&dir).expect("clear succeeds");

        assert!(!dir.join(RENDERER_LOG_FILE).exists());
        assert!(dir.join("keep-me.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn renderer_clear_on_a_missing_folder_is_not_an_error() {
        let dir =
            std::env::temp_dir().join(format!("ingest-diagnostics-missing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(clear_renderer_log(&dir).is_ok());
    }

    #[test]
    fn a_batch_over_the_cap_writes_a_drop_marker_then_the_newest_events() {
        let dir = temp_logs_dir("batch");
        let path = dir.join(RENDERER_LOG_FILE);
        let events: Vec<Value> = (0..DEFAULT_BATCH_CAP + 3)
            .map(|i| json!({"schema_version": 1, "ts_ms": i, "level": "info", "event": format!("e{i}")}))
            .collect();
        write_for_path(&path, events).expect("batch writes");

        let text = fs::read_to_string(&path).expect("log readable");
        let lines: Vec<&str> = text.lines().collect();
        // The cap counts its drop marker toward the limit, so the newest
        // `DEFAULT_BATCH_CAP - 1` events follow it (3 + 1 oldest are dropped).
        assert_eq!(lines.len(), DEFAULT_BATCH_CAP);
        assert!(lines[0].contains(LOGS_DROPPED_EVENT), "{}", lines[0]);
        assert!(lines[1].contains("\"e4\""), "{}", lines[1]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_malformed_event_is_dropped_and_counted_and_the_batch_still_writes() {
        let dir = temp_logs_dir("malformed");
        let path = dir.join(RENDERER_LOG_FILE);
        let good = |i: i64| json!({"schema_version": 1, "ts_ms": i, "level": "info", "event": format!("g{i}")});
        let events = vec![good(1), json!({"not": "an event"}), json!(42), good(2)];
        write_for_path(&path, events).expect("a bad event does not fail the batch");
        let text = fs::read_to_string(&path).expect("log readable");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(
            lines[0].contains(LOGS_DROPPED_EVENT) && lines[0].contains("\"dropped\":2"),
            "{}",
            lines[0]
        );
        assert!(
            lines[1].contains("\"g1\"") && lines[2].contains("\"g2\""),
            "{text}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn events_dropped_by_the_cap_are_never_parsed_or_redacted() {
        // The oldest events are not even valid: they would fail a parse-everything
        // pass, but they fall to the cap untouched.
        let mut events: Vec<Value> = (0..3).map(|i| json!({"junk": i})).collect();
        events.extend((0..DEFAULT_BATCH_CAP - 1).map(|i| {
            json!({"schema_version": 1, "ts_ms": i as i64, "level": "info", "event": format!("k{i}")})
        }));
        let records = batch_records(events);
        assert_eq!(records.len(), DEFAULT_BATCH_CAP);
        assert_eq!(records[0].event, LOGS_DROPPED_EVENT);
        assert_eq!(
            records[0].fields.get("dropped").and_then(Value::as_u64),
            Some(3)
        );
        assert_eq!(records[1].event, "k0");
    }

    #[test]
    fn dropped_by_the_cap_and_malformed_share_one_marker_within_the_cap() {
        let mut events: Vec<Value> = (0..DEFAULT_BATCH_CAP + 5)
            .map(|i| json!({"schema_version": 1, "ts_ms": i as i64, "level": "info", "event": format!("m{i}")}))
            .collect();
        // One malformed event among the newest kept ones.
        let last = events.len() - 1;
        events[last] = json!("not an object");
        let records = batch_records(events);
        assert!(
            records.len() <= DEFAULT_BATCH_CAP,
            "the marker counts toward the cap: {}",
            records.len()
        );
        assert_eq!(records[0].event, LOGS_DROPPED_EVENT);
        // Dropped by the cap: total - (cap - 1) = 6, plus the one malformed kept event.
        assert_eq!(
            records[0].fields.get("dropped").and_then(Value::as_u64),
            Some(7)
        );
    }

    #[test]
    fn on_an_all_valid_batch_the_output_is_identical_to_the_owners_cap_batch() {
        use rightkit_logs::cap_batch;
        // The raw-first cap is only an ordering change: for valid events it must emit
        // exactly what the owner's cap_batch emits.
        for count in [
            0usize,
            1,
            DEFAULT_BATCH_CAP - 1,
            DEFAULT_BATCH_CAP,
            DEFAULT_BATCH_CAP + 1,
            DEFAULT_BATCH_CAP * 2 + 7,
        ] {
            let parsed: Vec<EventRecord> = (0..count)
                .map(|n| {
                    EventRecord::new(n as i64, Level::Info, format!("e{n}"))
                        .with_field("n", json!(n as u64))
                })
                .collect();
            let raw: Vec<Value> = parsed
                .iter()
                .map(|record| serde_json::to_value(record).unwrap())
                .collect();
            assert_eq!(
                batch_records(raw),
                cap_batch(parsed, DEFAULT_BATCH_CAP),
                "count {count}"
            );
        }
    }

    #[test]
    fn a_clean_batch_has_no_marker() {
        let events: Vec<Value> = (0..3)
            .map(|i| json!({"schema_version": 1, "ts_ms": i, "level": "info", "event": "ok"}))
            .collect();
        let records = batch_records(events);
        assert_eq!(records.len(), 3);
        assert!(records.iter().all(|record| record.event == "ok"));
    }

    #[test]
    fn a_batch_event_with_a_secret_key_is_redacted_before_it_is_written() {
        let dir = temp_logs_dir("redact");
        let path = dir.join(RENDERER_LOG_FILE);
        let event = json!({
            "schema_version": 1, "ts_ms": 1, "level": "warn", "event": "login",
            "password": "hunter2-not-for-disk"
        });
        write_for_path(&path, vec![event]).expect("batch writes");
        let text = fs::read_to_string(&path).expect("log readable");
        assert!(!text.contains("hunter2-not-for-disk"), "{text}");
        let _ = fs::remove_dir_all(&dir);
    }
}
