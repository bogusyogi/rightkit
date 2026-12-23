use std::path::{Path, PathBuf};

use crate::runtime_checks::command_available_ytdlp;
#[cfg(not(target_os = "macos"))]
use crate::runtime_checks::dylib_exists;
use rightkit_ingest_protocol::{
    DoctorReport, EnginePaths, Settings, WhisperRuntimeStatus, DOCTOR_CAPABILITY_NAMES,
    DOCTOR_CAPABILITY_VERSION, DOCTOR_CLI_CONTRACT_VERSION,
};

/// Native library paths the engine verified inside its install bundle (set once per Init from the
/// shell's resource paths). They live in process memory, not in the environment: no environment
/// variable names a library any build loads.
static BUNDLED_PDFIUM: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
static BUNDLED_TLS_CLIENT: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Record (or clear) the verified PDFium library path.
pub fn set_bundled_pdfium(path: Option<PathBuf>) {
    *BUNDLED_PDFIUM.lock().unwrap_or_else(|e| e.into_inner()) = path;
}

/// The verified PDFium library path, when the shell supplied one inside the bundle.
pub fn bundled_pdfium() -> Option<PathBuf> {
    BUNDLED_PDFIUM
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Record (or clear) the verified tls-client library path.
pub fn set_bundled_tls_client(path: Option<PathBuf>) {
    *BUNDLED_TLS_CLIENT.lock().unwrap_or_else(|e| e.into_inner()) = path;
}

/// The verified tls-client library path, when the shell supplied one inside the bundle.
pub fn bundled_tls_client() -> Option<PathBuf> {
    BUNDLED_TLS_CLIENT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn app_version() -> String {
    rightkit_ingest_protocol::host::host()
        .app_version
        .to_string()
}

/// EnginePaths for headless use (`<engine> transcribe`, `doctor`).
/// Resolves the same bundled runtime the desktop shell passes in: tools and
/// libraries from `<resource>/runtime`, where `<resource>` is derived from the
/// installed engine executable. No environment variable overrides a path.
pub fn build_cli_paths() -> EnginePaths {
    let data_dir = installed_data_root();

    let resource_dir = resource_dir_for_cli();
    let runtime_dir = resource_dir.join("runtime");
    let bundled = |rel: &str| {
        let path = runtime_dir.join(rel);
        // Keep an absolute installed path even when packaging omitted an
        // asset, so downstream invocation fails explicitly instead of
        // falling through to PATH.
        Some(path.to_string_lossy().to_string())
    };
    let tls_client = select_tls_client_library(
        &runtime_dir.join("tls-client"),
        rightkit_ingest_protocol::tls_client_library_name(),
    )
    .map(|p| p.to_string_lossy().to_string());

    EnginePaths {
        resource_dir: resource_dir.to_string_lossy().to_string(),
        app_data_dir: data_dir.to_string_lossy().to_string(),
        // The app holds no speech model: speech runs in HeardRight. The wire fields stay
        // (engine-sidecar contract) and carry no path.
        model_path: String::new(),
        tdt_model_dir: None,
        ort_dylib_path: rightkit_onnx::configured_runtime()
            .map(|path| path.to_string_lossy().to_string())
            .or_else(|| bundled(rightkit_onnx::runtime_filename())),
        pdfium_path: bundled(rightkit_ingest_protocol::pdfium_library_name()),
        tls_client_path: tls_client,
        whisper_runtime_root: String::new(),
        ffmpeg: bundled(rightkit_ingest_protocol::ffmpeg_binary_name()),
        ytdlp: bundled(rightkit_ingest_protocol::ytdlp_binary_name()),
    }
}

fn resource_dir_for_cli() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| rightkit_onnx::installed_resource_dir(&exe))
        .unwrap_or_else(|| {
            // Keep this absolute even when current_exe is unavailable. The
            // installed path is never inferred from the process cwd.
            absolute_temp_root()
                .join(rightkit_ingest_protocol::host::host().data_folder)
                .join("resources")
        })
}

fn absolute_temp_root() -> PathBuf {
    let temp = std::env::temp_dir();
    if temp.is_absolute() {
        return temp;
    }
    #[cfg(target_os = "windows")]
    {
        PathBuf::from(r"C:\Windows\Temp")
    }
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from("/tmp")
    }
}

fn installed_data_root() -> PathBuf {
    let data = rightkit_ingest_protocol::app_data_root_for(None);
    if data.is_absolute() {
        data
    } else {
        absolute_temp_root().join(data)
    }
}

/// Load Settings for headless use: prefers persisted settings.json under
/// app data, then sensible seeded defaults. Mirrors shell behavior
/// without depending on Tauri.
pub fn build_standalone_settings() -> Settings {
    let data = installed_data_root();
    // The installed seeded defaults (the shell builds the same set); persisted
    // user settings above remain authoritative.
    let defaults = rightkit_ingest_protocol::default_settings(&data, None);
    // Persisted settings stay authoritative; the shared reader fills only what
    // the file cannot supply from these standalone defaults.
    rightkit_ingest_protocol::read_persisted_settings(&data.join("settings.json"), &defaults)
}

/// Runtime status for speech. The `WhisperRuntimeStatus` wire type and name are historical: speech
/// runs only in HeardRight, so there is no local runtime, model or add-on to report.
///
/// - `tdt_model_ok` is true while a HeardRight speech service is running on this machine.
/// - `tdt_has_timing` is true: HeardRight returns word timings, which become the timed exports.
/// - every other field is empty (`installed_backend` and `cli_path` absent, `model_ok` false).
pub fn build_whisper_runtime_status() -> WhisperRuntimeStatus {
    WhisperRuntimeStatus {
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        gpu_names: Vec::new(),
        preferred_backends: Vec::new(),
        installed_backend: None,
        cli_path: None,
        runtime_root: String::new(),
        model_ok: false,
        model_path: String::new(),
        tdt_model_ok: crate::speech::service_running(),
        tdt_model_path: None,
        tdt_has_timing: true,
    }
}

pub fn build_doctor_report(settings: &Settings, paths: &EnginePaths) -> DoctorReport {
    let exists = |p: &str| Path::new(p).exists();

    // Speech runs only in HeardRight for every tier. `model_ok` (and `tdt_model_ok`) report
    // whether a HeardRight speech service is running right now, checked on every doctor call.
    let (model_ok, ocr_ok, directml_ok, ort_dylib_ok, ytdlp_ok, ffmpeg_ok) =
        run_doctor_probes(settings, paths);
    let asr_choice = "heardright".to_string();
    let (active_backend, timings, routing_note) = (
        Some("heardright".to_string()),
        // HeardRight returns word timings, which become the timed exports.
        true,
        Some(if model_ok {
            "speech runs only in HeardRight; the service is running".to_string()
        } else {
            "speech runs only in HeardRight; no speech service is running".to_string()
        }),
    );

    let article_backends = vec![
        "http".to_string(),
        "browser-header".to_string(),
        "tls-fingerprint".to_string(),
        "browser".to_string(),
        "fit-filter".to_string(), // pruning + TF fit .md (additive)
    ];

    // OCR (Vision / Windows.Media.Ocr) is probed in `run_doctor_probes`; on
    // Windows, false means no OCR language pack is installed.
    DoctorReport {
        app_version: app_version(),
        cli_contract_version: DOCTOR_CLI_CONTRACT_VERSION,
        capability_version: DOCTOR_CAPABILITY_VERSION,
        capabilities: DOCTOR_CAPABILITY_NAMES
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
        directml: directml_ok,
        model_ok,
        ort_dylib_ok,
        ytdlp: ytdlp_ok,
        ffmpeg: ffmpeg_ok,
        cookies_present: settings
            .cookies_path
            .as_deref()
            .map(exists)
            .unwrap_or(false),
        notes: Vec::new(),
        asr_engine: asr_choice,
        active_asr_backend: active_backend,
        asr_timings_supported: timings,
        tdt_model_ok: model_ok,
        article_backends,
        ocr_available: ocr_ok,
        supported_modalities: vec![
            "youtube".into(),
            "instagram_reel".into(),
            "instagram_carousel".into(),
            "article".into(),
            "image_ocr".into(),
            "pdf".into(),
            "threads".into(),
            "x".into(),
            "tiktok".into(),
        ],
        routing_note,
    }
}

/// Every Doctor probe, run side by side (#236). The report waits for the
/// slowest probe instead of the sum of all of them, so one cold external tool
/// cannot push the others back. Returns, in order: HeardRight speech service,
/// OCR, DirectML, ORT dylib, yt-dlp, ffmpeg.
fn run_doctor_probes(
    settings: &Settings,
    paths: &EnginePaths,
) -> (bool, bool, bool, bool, bool, bool) {
    std::thread::scope(|scope| {
        let speech = scope.spawn(crate::speech::service_running);
        let ocr = scope.spawn(crate::ocr::is_available);
        let ort = scope.spawn(|| ort_probes(settings, paths));
        let ytdlp = scope.spawn(|| command_available_ytdlp(paths));
        let ffmpeg = scope.spawn(|| ffmpeg_available(paths));
        let (directml_ok, ort_dylib_ok) = join_probe(ort);
        (
            join_probe(speech),
            join_probe(ocr),
            directml_ok,
            ort_dylib_ok,
            join_probe(ytdlp),
            join_probe(ffmpeg),
        )
    })
}

fn join_probe<T>(handle: std::thread::ScopedJoinHandle<'_, T>) -> T {
    handle
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// ORT serves only the Windows PP-OCRv6 fallback (DirectML). macOS OCR is
/// Vision, so no ORT dylib ships there — report the checks as vacuously
/// healthy rather than flagging a missing dylib.
#[cfg(target_os = "macos")]
fn ort_probes(_settings: &Settings, _paths: &EnginePaths) -> (bool, bool) {
    (true, true)
}

#[cfg(not(target_os = "macos"))]
fn ort_probes(settings: &Settings, paths: &EnginePaths) -> (bool, bool) {
    (dylib_exists(paths), ort_dylib_available(settings, paths))
}

/// The ffmpeg at a path must be the verified build the extraction path runs (catalog
/// digest, then the `-version` build probe), so Doctor and extraction agree.
fn ffmpeg_available(paths: &EnginePaths) -> bool {
    // Extraction only runs a verified build (`verify_ffmpeg_path`), never a bare `ffmpeg` found on
    // PATH, so no configured path means not available in every build.
    paths
        .ffmpeg
        .as_deref()
        .map(|path| rightkit_media_fetch::verify_ffmpeg_path(Path::new(path)).is_ok())
        .unwrap_or(false)
}

#[cfg(not(target_os = "macos"))]
fn ort_dylib_available(_settings: &Settings, paths: &EnginePaths) -> bool {
    let path = paths.ort_dylib_path.as_deref();

    // Keep the Doctor's selected-path check distinct from the wider runtime
    // search used for `directml`, without loading ORT or mutating configuration.
    path.map(PathBuf::from)
        .or_else(rightkit_onnx::configured_runtime)
        .is_some_and(|path| {
            rightkit_onnx::resolve_runtime([rightkit_onnx::RuntimeCandidate::new(
                path,
                rightkit_onnx::CandidateSource::Explicit,
            )])
            .is_ok()
        })
}

/// The bundled tls-client library for THIS target. The file name is chosen by
/// architecture (`tls_client_library_name`), never by directory order: a bundle that
/// ships both the arm64 and amd64 dylib must not dlopen the wrong one (#272).
fn select_tls_client_library(dir: &Path, expected_name: &str) -> Option<PathBuf> {
    let path = dir.join(expected_name);
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::select_tls_client_library;

    #[test]
    fn selection_returns_the_expected_file_not_a_sibling_architecture() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("tls-client-darwin-amd64-1.15.1.dylib"),
            b"x",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("tls-client-darwin-arm64-1.15.1.dylib"),
            b"x",
        )
        .unwrap();
        let picked = select_tls_client_library(dir.path(), "tls-client-darwin-arm64-1.15.1.dylib");
        assert_eq!(
            picked,
            Some(dir.path().join("tls-client-darwin-arm64-1.15.1.dylib"))
        );
        let missing = select_tls_client_library(dir.path(), "tls-client-darwin-x64-9.dylib");
        assert_eq!(missing, None);
    }
}
