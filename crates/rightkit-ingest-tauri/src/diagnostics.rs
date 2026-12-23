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
