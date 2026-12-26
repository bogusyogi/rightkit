//! Tauri command surface (the invoke API), wired to the queue + history store.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::auth;
use crate::contract::*;
use crate::queue::{default_ytdlp_cmd, Queue};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use rightkit_media_fetch::detect::classify;
use tauri::Emitter;

fn settings_path() -> PathBuf {
    app_data_root().join("settings.json")
}

pub fn load_settings() -> Settings {
    // Shared read-only reader (rightkit-ingest-protocol): same decode, `.bak`
    // recovery and per-field repair as the engine, with this shell's
    // environment-derived defaults for whatever the file cannot supply.
    rightkit_ingest_protocol::read_persisted_settings(&settings_path(), &default_settings())
}

fn default_settings() -> Settings {
    let root = app_data_root();
    let ort_dylib_path =
        existing_path(root.join("runtime").join(rightkit_onnx::runtime_filename()));
    rightkit_ingest_protocol::default_settings(&root, ort_dylib_path)
}

/// Held for a whole `set_settings` (revision check, engine apply, file save, rollback).
static SETTINGS_SAVE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Prefix of the error a stale write returns; the settings page matches it to reload.
const SETTINGS_CONFLICT: &str = "settings_conflict";

fn settings_conflict(expected: u64, actual: u64) -> String {
    format!(
        "{SETTINGS_CONFLICT}: the settings changed since they were loaded (revision {actual}, expected {expected})"
    )
}

/// Committed revision of the settings file (0 when it does not exist), from the same flat
/// backend the save compare-and-swaps against: for a flat file a fingerprint of its bytes.
fn settings_revision_at(path: &Path) -> Result<u64, String> {
    let backend =
        rightkit_app_settings::FileBackend::new(path, rightkit_app_settings::FileFormat::Flat);
    rightkit_app_settings::SettingsBackend::revision(&backend)
        .map_err(|e| format!("read settings revision: {e}"))
}

fn save_settings(s: &Settings, expected_revision: u64) -> Result<u64, String> {
    save_settings_to(&settings_path(), s, expected_revision)
}

/// Path-parameterized so tests can exercise the write against a temp file
/// instead of the real `settings_path()`. The write is a compare-and-swap: it fails with
/// `settings_conflict` unless the committed revision still equals `expected_revision`.
fn save_settings_to(path: &Path, s: &Settings, expected_revision: u64) -> Result<u64, String> {
    let serde_json::Value::Object(values) =
        serde_json::to_value(s).map_err(|e| format!("serialize settings: {e}"))?
    else {
        return Err("serialize settings: not a JSON object".to_string());
    };
    // One transaction under the crate's cross-process lock: overlay every key of
    // `Settings` on the stored object (so unknown keys stay), and write only when
    // something differs. A missing file is
    // always created. Unchanged values keep their bytes in the flat file.
    let backend =
        rightkit_app_settings::FileBackend::new(path, rightkit_app_settings::FileFormat::Flat);
    rightkit_app_settings::SettingsBackend::patch(&backend, &mut |current| {
        let actual = current.map_or(0, |c| c.revision);
        if actual != expected_revision {
            return Err(rightkit_app_settings::Error::Conflict {
                expected: expected_revision,
                actual,
            });
        }
        let mut next = current.map(|c| c.values.clone()).unwrap_or_default();
        for (key, value) in &values {
            next.insert(key.clone(), value.clone());
        }
        if current.is_some_and(|c| !c.needs_rewrite && c.values == next) {
            return Ok(rightkit_app_settings::Edit::Keep);
        }
        Ok(rightkit_app_settings::Edit::Commit(
            rightkit_app_settings::Stored {
                version: None,
                namespace: None,
                values: next,
                revision: current.map_or(0, |c| c.revision),
                needs_rewrite: false,
            },
        ))
    })
    // The revision this write committed; `None` means storage was kept (nothing differed), so the
    // revision is still the one that was checked.
    .map(|committed| committed.unwrap_or(expected_revision))
    .map_err(|e| match e {
        rightkit_app_settings::Error::Conflict { expected, actual } => {
            settings_conflict(expected, actual)
        }
        other => format!("write settings: {other}"),
    })
}

fn now_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[path = "commands_auth.rs"]
pub mod commands_auth;
#[path = "commands_auth_helpers.rs"]
mod commands_auth_helpers;
#[path = "commands_files.rs"]
pub mod commands_files;
#[path = "commands_jobs.rs"]
pub mod commands_jobs;
#[path = "commands_models.rs"]
pub mod commands_models;
#[path = "commands_stream.rs"]
pub mod commands_stream;
#[path = "commands_sync.rs"]
pub mod commands_sync;

pub use commands_auth::{
    auth_status, clear_auth, complete_sign_in, import_auth_cookies, import_auth_from_browser,
    open_auth_url_in_browser, release_auth_browser, sign_in, test_auth,
};
pub use commands_auth_helpers::auth_state_snapshot;
pub use commands_files::{open_file, open_source_url, reveal_in_folder, save_transcript_as};
pub use commands_jobs::{add_jobs, add_pasted_image, add_pasted_image_with_submit};

use commands_auth_helpers::{
    auth_subdir, build_auth_status, canonical_platform_name, command_output_detail,
    cookie_header_from_netscape_file, has_instagram_session_cookie, instagram_rows_only,
    normalize_instagram_cookies, push_auth_snapshot_to_engine, resolve_browser_executable,
    validate_auth_url,
};

/// Cancel an in-flight job. The error from the engine flows through to the UI
/// rather than being swallowed, so the user can see when a cancel failed
/// (e.g. the engine is mid-restart). S-6 queue-error-propagation.
#[tauri::command]
pub async fn cancel_job(id: String, queue: tauri::State<'_, Queue>) -> Result<(), String> {
    run_blocking(&queue, move |queue| queue.cancel(id)).await
}

#[tauri::command]
pub async fn get_jobs(queue: tauri::State<'_, Queue>) -> Result<Vec<JobInfo>, String> {
    run_blocking(&queue, |queue| Ok(queue.snapshot())).await
}

/// Cursor-paged history in `sort` order (newest first by default). Pass the
/// returned `next_cursor` back as `cursor` to load the next page; `limit`
/// defaults to 100. The first page reports `total` for an unfiltered list.
#[tauri::command]
pub async fn get_history_page(
    query: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
    sort: Option<rightkit_ingest_protocol::HistorySort>,
    queue: tauri::State<'_, Queue>,
) -> Result<rightkit_ingest_protocol::HistoryPage, String> {
    run_blocking(&queue, move |queue| {
        queue.get_history_page(query, cursor, limit, sort)
    })
    .await
}

#[tauri::command]
pub async fn get_transcript(
    id: String,
    queue: tauri::State<'_, Queue>,
) -> Result<TranscriptDetail, String> {
    run_blocking(&queue, move |queue| queue.get_transcript(id)).await
}

#[tauri::command]
pub async fn get_transcript_variant(
    id: String,
    kind: rightkit_ingest_protocol::TranscriptVariantKind,
    queue: tauri::State<'_, Queue>,
) -> Result<rightkit_ingest_protocol::TranscriptVariant, String> {
    run_blocking(&queue, move |queue| queue.transcript_variant(id, kind)).await
}

#[tauri::command]
pub async fn delete_transcript(id: String, queue: tauri::State<'_, Queue>) -> Result<(), String> {
    run_blocking(&queue, move |queue| queue.delete_transcript(id)).await
}

/// Drop a job from the capture queue (left column). Does not touch saved
/// transcript files — for that, use `delete_transcript` from the library.
/// Errors from the engine surface to the UI (S-6 queue-error-propagation).
#[tauri::command]
pub async fn remove_job(id: String, queue: tauri::State<'_, Queue>) -> Result<(), String> {
    run_blocking(&queue, move |queue| queue.remove(id)).await
}

/// Run blocking work (an engine RPC that can wait up to the RPC timeout, or
/// disk and process IO) on the blocking pool instead of the main thread.
/// Tauri runs a sync command on the main thread, so a slow call froze the
/// window (#158). `Queue` is a thin handle over the shared supervisor, so the
/// closure gets its own handle rather than borrowing the managed state.
pub(crate) async fn run_blocking<T, E, F>(queue: &Queue, work: F) -> Result<T, E>
where
    T: Send + 'static,
    E: From<String> + Send + 'static,
    F: FnOnce(&Queue) -> Result<T, E> + Send + 'static,
{
    let owned = Queue::from_sidecar(queue.supervisor());
    tauri::async_runtime::spawn_blocking(move || work(&owned))
        .await
        .map_err(|e| E::from(format!("background task failed: {e}")))?
}

/// `run_blocking` for work that needs no engine handle.
pub(crate) async fn run_blocking_free<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| format!("background task failed: {e}"))?
}

#[tauri::command]
pub async fn get_settings() -> Result<Settings, String> {
    run_blocking_free(|| Ok(load_settings())).await
}

/// The settings and the revision they were read at. Both come from ONE owner read
/// (`SettingsBackend::load`, the read `Document::get` is built on; `Document` itself only opens
/// the versioned envelope and this file is flat), so the token always names exactly these values.
///
/// The revision is an opaque decimal string on the wire: a `u64` does not survive a JSON number
/// in JavaScript (53 bits), so the page stores and returns the string and never parses it.
#[derive(serde::Serialize)]
pub struct SettingsSnapshot {
    settings: Settings,
    revision: String,
}

fn read_settings_snapshot(path: &Path) -> Result<SettingsSnapshot, String> {
    let backend =
        rightkit_app_settings::FileBackend::new(path, rightkit_app_settings::FileFormat::Flat);
    let stored = rightkit_app_settings::SettingsBackend::load(&backend)
        .map_err(|e| format!("read settings: {e}"))?;
    let defaults = default_settings();
    Ok(match stored {
        Some(stored) => SettingsSnapshot {
            settings: rightkit_ingest_protocol::settings_from_values(&stored.values, &defaults),
            revision: stored.revision.to_string(),
        },
        None => SettingsSnapshot {
            settings: defaults,
            revision: 0.to_string(),
        },
    })
}

#[tauri::command]
pub async fn get_settings_snapshot() -> Result<SettingsSnapshot, String> {
    run_blocking_free(|| read_settings_snapshot(&settings_path())).await
}

/// Save `settings` if the file is still at `expected_revision`; returns the revision this save
/// committed.
/// A stale revision fails with `settings_conflict` and nothing changes.
#[tauri::command]
pub async fn set_settings(
    settings: Settings,
    expected_revision: String,
    queue: tauri::State<'_, Queue>,
    app: tauri::AppHandle,
) -> Result<String, String> {
    let expected_revision: u64 = expected_revision
        .parse()
        .map_err(|_| "settings revision is not a decimal number".to_string())?;
    run_blocking(&queue, move |queue| {
        set_settings_blocking(settings, expected_revision, queue, app)
            .map(|revision| revision.to_string())
    })
    .await
}

/// Put the engine (and the supervisor's replay cache, which `set_settings` overwrites before the
/// engine answers) back on `previous`, and say so when that fails too.
fn restore_engine_settings(queue: &Queue, previous: Settings, error: String) -> String {
    match queue.set_settings(previous) {
        Ok(()) => error,
        Err(rollback) => rightkit_ingest_protocol::host::host()
            .text
            .engine
            .settings_not_restored
            .replace("{error}", &error)
            .replace("{rollback}", &rollback.to_string()),
    }
}

fn set_settings_blocking(
    settings: Settings,
    expected_revision: u64,
    queue: &Queue,
    app: tauri::AppHandle,
) -> Result<u64, String> {
    // Threat-model whitelist for `set_settings`:
    //
    // The `Settings` struct (in `crates/protocol/src/types.rs`) is a strict
    // allow-list of fields the shell is willing to act on. It deliberately
    // does NOT include `tools.ytdlp_cmd` (or any other subprocess executable
    // path) — those are resolved server-side via `crate::queue::default_ytdlp_cmd`
    // and friends. Tauri's IPC deserializes the incoming payload into this
    // struct before we see it, so any unknown fields (`tools.ytdlp_cmd`,
    // arbitrary `tools.*` overrides, etc.) are silently dropped at the serde
    // layer and never reach the subprocess spawn site at
    // `crates/audio/src/lib.rs:251` (`Command::new(exe)`).
    //
    // If a future maintainer adds a field to `Settings` that influences a
    // subprocess invocation, they must (a) gate it on a per-platform allow-list
    // here, and (b) add the field name to the comment below so the threat
    // model stays explicit. Currently the accepted fields are:
    //   model_dir, output_dir, downloads_dir,
    //   cookies_path, ort_dylib_path, keep_media, article_fit_copy.
    validate_output_dir_for_asset_scope(Path::new(&settings.output_dir))?;
    if let Some(dir) = settings.downloads_dir.as_deref() {
        validate_output_dir_for_asset_scope(Path::new(dir))?;
    }
    // One save at a time, check through rollback: a concurrent save must not see the engine
    // half-changed, and a loser's rollback must not undo the winner's change.
    let _one_save = SETTINGS_SAVE.lock().unwrap_or_else(|e| e.into_inner());
    // Refuse a stale save before any effect, then let the engine take the change first: a
    // refused folder change (its library could not be carried over) must not reach the file.
    let actual = settings_revision_at(&settings_path())?;
    if actual != expected_revision {
        return Err(settings_conflict(expected_revision, actual));
    }
    let previous = load_settings();
    if let Err(error) = queue.set_settings(settings.clone()) {
        // The supervisor recorded the rejected snapshot for replay before the engine refused it:
        // record the saved one again so a restarted engine does not boot on it.
        return Err(restore_engine_settings(queue, previous, error));
    }
    let committed = match save_settings(&settings, expected_revision) {
        Ok(revision) => revision,
        // The file was not written: put the engine back on what the file holds.
        Err(error) => return Err(restore_engine_settings(queue, previous, error)),
    };
    // Keep the asset: scope in sync so transcript artifacts and carousel slide
    // subdirectories load from a newly-chosen output directory without restart.
    // The path is rejected above if it would expose auth/runtime/app metadata.
    use tauri::Manager;
    // Granted once per directory (a repeat save adds no duplicate scope entry). A failed
    // grant does not fail the settings change, but `grant_directory_once` logs it with
    // the path, so a 403 on artifact loads is traceable to this step.
    let scope = app.asset_protocol_scope();
    let _ = crate::asset_scope::ledger()
        .grant_directory_once(Path::new(&settings.output_dir), |dir| {
            scope.allow_directory(dir, true)
        });
    // The built-in player streams saved media through asset: too — a custom
    // downloads dir needs the same grant (validated above).
    if let Some(dir) = settings.downloads_dir.as_deref() {
        let _ = crate::asset_scope::ledger()
            .grant_directory_once(Path::new(dir), |dir| scope.allow_directory(dir, true));
    }
    Ok(committed)
}

fn validate_output_dir_for_asset_scope(path: &Path) -> Result<(), String> {
    if crate::contract::output_dir_exposes_sensitive_data(path) {
        return Err(rightkit_ingest_protocol::host::host()
            .text
            .files
            .output_in_app_data
            .replace("{folder}", &path.display().to_string()));
    }
    Ok(())
}

#[tauri::command]
pub async fn doctor(queue: tauri::State<'_, Queue>) -> Result<DoctorReport, String> {
    run_blocking(&queue, |queue| Ok(doctor_report(queue))).await
}

fn doctor_report(queue: &Queue) -> DoctorReport {
    let text = &rightkit_ingest_protocol::host::host().text.engine;
    queue.doctor().unwrap_or_else(|e| DoctorReport {
        app_version: rightkit_ingest_protocol::host::host()
            .app_version
            .to_string(),
        cli_contract_version: rightkit_ingest_protocol::DOCTOR_CLI_CONTRACT_VERSION,
        capability_version: rightkit_ingest_protocol::DOCTOR_CAPABILITY_VERSION,
        capabilities: Vec::new(),
        directml: false,
        model_ok: false,
        ort_dylib_ok: false,
        ytdlp: false,
        ffmpeg: false,
        cookies_present: false,
        notes: vec![text.doctor_failed.replace("{error}", &e.to_string())],
        asr_engine: "heardright".to_string(),
        active_asr_backend: None,
        asr_timings_supported: false,
        tdt_model_ok: false,
        article_backends: vec![],
        ocr_available: false,
        supported_modalities: vec![],
        routing_note: Some(text.doctor_unavailable.replace("{error}", &e.to_string())),
    })
}

#[tauri::command]
pub async fn whisper_runtime_status(
    queue: tauri::State<'_, Queue>,
) -> Result<WhisperRuntimeStatus, String> {
    run_blocking(&queue, |queue| Ok(whisper_status_or_fallback(queue))).await
}

fn whisper_status_or_fallback(queue: &Queue) -> WhisperRuntimeStatus {
    queue.whisper_runtime_status().unwrap_or_else(|e| {
        eprintln!(
            "[{}] whisper runtime status fallback: {e}",
            crate::shell_config::config().log_family
        );
        WhisperRuntimeStatus {
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            gpu_names: Vec::new(),
            preferred_backends: Vec::new(),
            installed_backend: None,
            cli_path: None,
            runtime_root: String::new(),
            model_ok: false,
            model_path: String::new(),
            tdt_model_ok: false,
            tdt_model_path: None,
            tdt_has_timing: false,
        }
    })
}
