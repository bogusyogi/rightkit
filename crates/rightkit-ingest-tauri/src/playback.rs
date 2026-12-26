//! Thin shell side of compatibility playback (#26). The remux itself (media
//! kind, FFmpeg verification, the owned FFmpeg child, cancellation and the
//! derivative cache) runs in the engine; see `rightkit_ingest_engine::playback`.
//!
//! The shell keeps the policy only it can answer: the app cache scope passed to
//! the engine and the asset-protocol allowlist for the returned derivative.
use rightkit_ingest_protocol::{EngineRequest, PreparePlaybackResponse};
use std::path::PathBuf;
use tauri::Manager;

#[tauri::command]
pub async fn cancel_media_playback(
    request_id: String,
    queue: tauri::State<'_, crate::queue::Queue>,
) -> Result<(), String> {
    // Best effort: the engine answers cancel on its request loop, so it is never
    // queued behind the prepare call it is cancelling. Off the UI thread because
    // `call` waits for a restarting engine.
    let supervisor = queue.supervisor();
    let _ = tauri::async_runtime::spawn_blocking(move || {
        supervisor.call::<serde_json::Value>(EngineRequest::CancelPlayback { request_id })
    })
    .await;
    Ok(())
}

#[tauri::command]
pub async fn prepare_media_playback(
    id: String,
    request_id: String,
    app: tauri::AppHandle,
    queue: tauri::State<'_, crate::queue::Queue>,
) -> Result<String, String> {
    let cache_root = playback_cache_root(&app)?;
    let granted_root = cache_root.clone();
    let supervisor = queue.supervisor();
    let reply = tauri::async_runtime::spawn_blocking(move || {
        supervisor.call::<PreparePlaybackResponse>(EngineRequest::PreparePlayback {
            id,
            request_id,
            cache_root: cache_root.to_string_lossy().into_owned(),
        })
    })
    .await
    .map_err(|e| format!("PLAYBACK_PREPARE: {e}"))?
    .map_err(|e| e.message)?;
    let path = PathBuf::from(reply.path);
    let inside = std::fs::canonicalize(&granted_root)
        .ok()
        .zip(std::fs::canonicalize(&path).ok())
        .is_some_and(|(root, file)| file.starts_with(root));
    if !inside {
        return Err("PLAYBACK_SCOPE: the prepared file is not in the playback cache".to_string());
    }
    // Only this verified derivative is exposed, never the whole app cache.
    let scope = app.asset_protocol_scope();
    crate::asset_scope::ledger()
        .grant_file_once(&path, |file| scope.allow_file(file))
        .map_err(|e| format!("PLAYBACK_SCOPE: {e}"))?;
    Ok(path.to_string_lossy().into_owned())
}

fn playback_cache_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_cache_dir()
        .map(|path| path.join("playback-v1"))
        .map_err(|e| e.to_string())
}
