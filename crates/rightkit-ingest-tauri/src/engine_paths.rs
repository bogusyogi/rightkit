use crate::contract::app_data_root;
use tauri::Manager;

pub(crate) fn build_engine_paths(
    app: &tauri::AppHandle,
) -> Result<rightkit_ingest_protocol::EnginePaths, String> {
    let resource_dir = app
        .path()
        .resource_dir()
        .ok()
        .or_else(crate::runtime_paths::installed_resource_dir_from_current_exe);
    let app_data_dir = app_data_root();
    let runtime_dir = resource_dir.as_ref().map(|p| p.join("runtime"));
    let pdfium_path = runtime_dir
        .as_ref()
        .map(|p| p.join(crate::queue::pdfium_library_name()))
        .and_then(existing_path);
    let tls_client_path = runtime_dir
        .as_ref()
        .map(|p| {
            p.join("tls-client")
                .join(crate::runtime_paths::tls_client_library_name())
        })
        .and_then(existing_path);
    let bundled_ffmpeg = runtime_dir
        .as_ref()
        .map(|p| p.join(crate::runtime_paths::ffmpeg_binary_name()))
        .and_then(existing_path);
    let bundled_ytdlp = runtime_dir
        .as_ref()
        .map(|p| p.join(crate::runtime_paths::ytdlp_binary_name()))
        .and_then(existing_path);

    Ok(rightkit_ingest_protocol::EnginePaths {
        resource_dir: resource_dir
            .clone()
            .unwrap_or_else(|| {
                std::env::temp_dir()
                    .join(rightkit_ingest_protocol::host::host().data_folder)
                    .join("resources")
            })
            .to_string_lossy()
            .to_string(),
        app_data_dir: app_data_dir.to_string_lossy().to_string(),
        // The app holds no speech model: speech runs in the speech service. The wire fields stay
        // (engine-sidecar contract) and carry no path.
        model_path: String::new(),
        tdt_model_dir: None,
        ort_dylib_path: rightkit_onnx::configured_runtime()
            .map(|path| path.to_string_lossy().to_string())
            .or_else(|| {
                runtime_dir
                    .as_ref()
                    .map(|p| p.join(rightkit_onnx::runtime_filename()))
                    .and_then(existing_path)
            }),
        pdfium_path,
        tls_client_path,
        whisper_runtime_root: String::new(),
        // No system-PATH fallback: packaging gates the bundled LGPL ffmpeg
        // (Ensure-FfmpegLgpl), so a missing binary is a packaging defect, not a
        // reason to silently run an unknown (possibly GPL) system ffmpeg.
        ffmpeg: Some(bundled_ffmpeg.ok_or_else(|| missing_tool("ffmpeg"))?),
        ytdlp: Some(bundled_ytdlp.ok_or_else(|| missing_tool("yt-dlp"))?),
    })
}

fn existing_path(path: std::path::PathBuf) -> Option<String> {
    path.exists().then(|| path.to_string_lossy().to_string())
}

fn missing_tool(name: &str) -> String {
    format!("bundled {name} missing from resources/runtime: packaging defect")
}
