//! The Tauri commands behind `@rightkit/video-ui`'s player, media grants and reveal, and the
//! host of `rightkit-playback`'s compatibility copies. Register the commands in the app's
//! handler and call [`install`] during setup.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use rightkit_child_process::reveal::{reveal, PathScope};
use rightkit_playback::tauri_commands::{PlaybackHost, PlaybackState};
use rightkit_playback::{PlaybackError, PlaybackSource, SourceId, SourceRegistry};
use rightkit_video_project::MediaTools;
use serde_json::Value;
use tauri::ipc::Response;
use tauri::{AppHandle, Manager, Runtime, State};

use crate::error::{internal, PreviewError};
use crate::preview::{OpenRequest, Preview, PreviewConfig};

/// Manages the player state, the media grants and `rightkit-playback`'s `PlaybackState`.
pub fn install<R: Runtime>(app: &AppHandle<R>, config: PreviewConfig) -> Result<(), PreviewError> {
    let cache_root = config.playback_cache_dir.clone();
    let resource_dir = config.bundle_resource_dir.clone();
    let preview = Preview::new(config)?;
    let playback = PlaybackState::new(Arc::new(Host {
        app: app.clone(),
        cache_root,
        resource_dir,
        sources: Arc::new(Mutex::new(SourceRegistry::new())),
    }));
    set_playback_roots(&playback, preview.grants().roots());
    app.manage(playback);
    app.manage(Arc::new(preview));
    Ok(())
}

/// RightKit canonicalises directory grants on every use, including Windows verbatim paths.
/// Exact-file grants are matched as they are.
fn set_playback_roots(playback: &PlaybackState, roots: Vec<PathBuf>) {
    let (files, directories): (Vec<_>, Vec<_>) = roots.into_iter().partition(|p| p.is_file());
    if files.is_empty() {
        playback.allow_roots(directories);
    } else {
        let allowed = rightkit_playback::allowed_roots(directories);
        playback.set_authoriser(move |path| allowed(path) || files.iter().any(|file| file == path));
    }
}

/// Shows `path` (or its parent folder when it is not a file) in the system file manager.
#[tauri::command]
pub fn reveal_path(path: String, preview: State<'_, Arc<Preview>>) -> Result<(), PreviewError> {
    let target = PathBuf::from(&path);
    if !target.exists() {
        return Err(PreviewError {
            code: "not_found".to_string(),
            message: format!("{path} does not exist"),
        });
    }
    let roots = preview.grants().roots();
    let scope = PathScope::new(roots.iter().filter(|root| root.exists())).map_err(internal)?;
    reveal(&target, &scope).map_err(internal)
}

/// Extends the asset-protocol scope at runtime so previews can read media that lives outside
/// the static scope (project folders and files the person picked). Every path is checked by
/// [`MediaGrants::admit`](crate::MediaGrants::admit), which may ask the person; the admitted
/// ones are granted even when others are refused.
#[tauri::command]
pub async fn media_scope_allow<R: Runtime>(
    app: AppHandle<R>,
    preview: State<'_, Arc<Preview>>,
    paths: Vec<String>,
    recursive: Option<bool>,
) -> Result<(), PreviewError> {
    let preview = Arc::clone(&preview);
    tauri::async_runtime::spawn_blocking(move || {
        let scope = app.asset_protocol_scope();
        let requests: Vec<(&Path, bool)> = paths
            .iter()
            .map(|p| (Path::new(p), scope.is_allowed(p)))
            .collect();
        let admitted = preview.grants().admit(&requests);
        let mut refused = Vec::new();
        for ((path, _), admitted) in requests.into_iter().zip(admitted) {
            if !admitted {
                refused.push(path.display().to_string());
                continue;
            }
            let result = if recursive.unwrap_or(false) || path.is_dir() {
                scope.allow_directory(path, true)
            } else {
                scope.allow_file(path)
            };
            result.map_err(internal)?;
            if let Some(roots) = preview.grants().add_root(path) {
                set_playback_roots(&app.state::<PlaybackState>(), roots);
            }
        }
        if refused.is_empty() {
            Ok(())
        } else {
            Err(PreviewError::refused(&refused.join(", ")))
        }
    })
    .await
    .map_err(internal)?
}

#[tauri::command]
pub async fn playback_open<R: Runtime>(
    app: AppHandle<R>,
    preview: State<'_, Arc<Preview>>,
    params: OpenRequest,
) -> Result<Value, PreviewError> {
    let preview = Arc::clone(&preview);
    tauri::async_runtime::spawn_blocking(move || {
        preview.open(params, |path| app.asset_protocol_scope().is_allowed(path))
    })
    .await
    .map_err(internal)?
}

#[tauri::command]
pub async fn playback_refresh_finishing<R: Runtime>(
    app: AppHandle<R>,
    preview: State<'_, Arc<Preview>>,
    dir: String,
) -> Result<Value, PreviewError> {
    let preview = Arc::clone(&preview);
    tauri::async_runtime::spawn_blocking(move || {
        let dir = Path::new(&dir);
        preview.refresh(dir, app.asset_protocol_scope().is_allowed(dir))
    })
    .await
    .map_err(internal)?
}

// Close joins the render and decode threads, and status and control wait for the session that
// `playback_frame` holds while it composes: none of them may run on the main thread.

#[tauri::command]
pub async fn playback_close(preview: State<'_, Arc<Preview>>) -> Result<(), PreviewError> {
    let preview = Arc::clone(&preview);
    tauri::async_runtime::spawn_blocking(move || preview.playback().close())
        .await
        .map_err(internal)?
}

#[tauri::command]
pub async fn playback_status(preview: State<'_, Arc<Preview>>) -> Result<Value, PreviewError> {
    let preview = Arc::clone(&preview);
    tauri::async_runtime::spawn_blocking(move || preview.playback().status())
        .await
        .map_err(internal)?
}

#[tauri::command]
pub async fn playback_control(
    preview: State<'_, Arc<Preview>>,
    cmd: String,
    value: Option<f64>,
    value2: Option<f64>,
) -> Result<Value, PreviewError> {
    let preview = Arc::clone(&preview);
    tauri::async_runtime::spawn_blocking(move || {
        preview
            .playback()
            .control(&cmd, value.unwrap_or(0.0), value2.unwrap_or(0.0))
    })
    .await
    .map_err(internal)?
}

/// See [`crate::set_gain`].
#[tauri::command]
pub fn playback_set_gain(value: f64) -> Result<f64, PreviewError> {
    Ok(crate::set_gain(value))
}

/// Renders the frame due now and returns it as binary:
/// `[u32 w][u32 h][u32 frame][u32 total][f64 pts_seconds]` + RGBA8.
#[tauri::command]
pub async fn playback_frame(preview: State<'_, Arc<Preview>>) -> Result<Response, PreviewError> {
    let preview = Arc::clone(&preview);
    tauri::async_runtime::spawn_blocking(move || Ok(Response::new(preview.playback().frame()?)))
        .await
        .map_err(internal)?
}

/// Media the webview cannot decode is remuxed to a playable derivative on demand. The webview
/// never names a raw path for this: a grant admits a file before RightKit issues its
/// scope-bound [`SourceId`].
struct Host<R: Runtime> {
    app: AppHandle<R>,
    cache_root: PathBuf,
    resource_dir: Option<PathBuf>,
    sources: Arc<Mutex<SourceRegistry>>,
}

impl<R: Runtime> Host<R> {
    fn registry(&self) -> MutexGuard<'_, SourceRegistry> {
        self.sources.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl<R: Runtime> PlaybackHost for Host<R> {
    fn registry(&self) -> Option<Arc<Mutex<SourceRegistry>>> {
        Some(Arc::clone(&self.sources))
    }

    fn source(&self, id: &str) -> Result<PlaybackSource, String> {
        // Only registry-issued ids are accepted; a path string is refused as an invalid request.
        let id = SourceId::parse(id).ok_or_else(|| PlaybackError::InvalidRequest.to_string())?;
        let registry = self.registry();
        let path = registry.resolve(&id).map_err(|e| e.to_string())?;
        Ok(PlaybackSource::new(path.to_path_buf()))
    }

    fn cache_dir(&self) -> Result<PathBuf, String> {
        Ok(self.cache_root.clone())
    }

    fn ffmpeg(&self) -> Result<PathBuf, String> {
        // The bundled runtime only; no environment override and no checkout resources.
        MediaTools::resolve(self.resource_dir.as_deref())
            .map(|tools| tools.ffmpeg)
            .map_err(|e| e.to_string())
    }

    fn allow_asset(&self, path: &Path) -> Result<(), String> {
        // The derivative becomes readable through the asset protocol; the source file is never
        // exposed by this call.
        self.app
            .asset_protocol_scope()
            .allow_file(path)
            .map_err(|e| e.to_string())
    }
}
