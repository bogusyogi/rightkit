//! The Tauri commands behind `@rightkit/video-ui`'s player, media grants and reveal, and the
//! host of `rightkit-playback`'s compatibility copies. Register the commands in the app's
//! handler and call [`install`] during setup.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use rightkit_child_process::reveal::{reveal, PathScope};
use rightkit_compose::native::OutputSpec;
use rightkit_playback::tauri_commands::{PlaybackHost, PlaybackState};
use rightkit_playback::{PlaybackError, PlaybackSource, SourceId, SourceRegistry};
use rightkit_video_project::tools::bundled_title_font;
use rightkit_video_project::MediaTools;
use serde_json::Value;
use tauri::ipc::Response;
use tauri::{AppHandle, Manager, Runtime, State};

use crate::error::{bad, internal, PreviewError};
use crate::finishing::{parse_finishing, Finishing};
use crate::grants::MediaGrants;
use crate::playback::Playback;
use crate::session::{open_file, open_project_with};

/// The app's `colour.chain` reply for a project folder.
pub type ColourChains = Box<dyn Fn(&Path) -> Result<Value, String> + Send + Sync>;

pub struct PreviewConfig {
    /// The bundle's resource folder (`runtime/ffmpeg` and `runtime/fonts` live under it).
    pub bundle_resource_dir: Option<PathBuf>,
    /// A development checkout's staged runtime, used by the player when the bundle carries none.
    pub development_resource_dir: Option<PathBuf>,
    /// Folder for compatibility copies.
    pub playback_cache_dir: PathBuf,
    /// File in an existing app data folder where given project folders are remembered.
    pub access_record: PathBuf,
    /// Folders every run may reveal and play.
    pub app_roots: Vec<PathBuf>,
    pub colour_chains: ColourChains,
    /// Receives the reason when a preview falls back to ungraded.
    pub log: fn(&str),
}

pub struct Preview {
    playback: Playback,
    grants: MediaGrants,
    bundle_resource_dir: Option<PathBuf>,
    development_resource_dir: Option<PathBuf>,
    colour_chains: ColourChains,
    log: fn(&str),
}

impl Preview {
    /// The tools in the staged runtime (bundled, or else the development one) and its title font.
    fn tools(&self) -> Result<(MediaTools, Option<PathBuf>), PreviewError> {
        let resource_dir = [&self.bundle_resource_dir, &self.development_resource_dir]
            .into_iter()
            .flatten()
            .find(|dir| has_ffmpeg(dir));
        let tools = MediaTools::resolve(resource_dir.map(PathBuf::as_path)).map_err(internal)?;
        Ok((tools, resource_dir.and_then(|dir| bundled_title_font(dir))))
    }

    /// The preview must not break because finishing could not be computed, so any failure is
    /// logged and yields an empty map.
    fn finishing(&self, dir: &Path) -> Finishing {
        match (self.colour_chains)(dir).and_then(|reply| parse_finishing(&reply)) {
            Ok(finishing) => finishing,
            Err(e) => {
                let line =
                    format!("preview colour finishing unavailable, previewing ungraded: {e}");
                eprintln!("{line}");
                (self.log)(&line);
                Finishing::new()
            }
        }
    }
}

/// Whether `resource_dir` carries the bundled ffmpeg under the name this platform gives it.
fn has_ffmpeg(resource_dir: &Path) -> bool {
    resource_dir
        .join("runtime")
        .join(format!("ffmpeg{}", std::env::consts::EXE_SUFFIX))
        .is_file()
}

/// Manages the player state, the media grants and `rightkit-playback`'s `PlaybackState`.
pub fn install<R: Runtime>(app: &AppHandle<R>, config: PreviewConfig) -> Result<(), PreviewError> {
    let grants = MediaGrants::new(config.access_record, &config.app_roots).map_err(internal)?;
    let playback = PlaybackState::new(Arc::new(Host {
        app: app.clone(),
        cache_root: config.playback_cache_dir,
        resource_dir: config.bundle_resource_dir.clone(),
        sources: Arc::new(Mutex::new(SourceRegistry::new())),
    }));
    set_playback_roots(&playback, grants.roots());
    app.manage(playback);
    app.manage(Arc::new(Preview {
        playback: Playback::default(),
        grants,
        bundle_resource_dir: config.bundle_resource_dir,
        development_resource_dir: config.development_resource_dir,
        colour_chains: config.colour_chains,
        log: config.log,
    }));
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

fn not_allowed(paths: &str) -> PreviewError {
    PreviewError {
        code: "not_allowed".to_string(),
        message: format!("media access refused: {paths}"),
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
    let roots = preview.grants.roots();
    let scope = PathScope::new(roots.iter().filter(|root| root.exists())).map_err(internal)?;
    reveal(&target, &scope).map_err(internal)
}

/// Extends the asset-protocol scope at runtime so previews can read media that lives outside
/// the static scope (project folders and files the person picked). Every path is checked by
/// [`MediaGrants::admits`]; the admitted ones are granted even when others are refused.
#[tauri::command]
pub fn media_scope_allow<R: Runtime>(
    app: AppHandle<R>,
    preview: State<'_, Arc<Preview>>,
    paths: Vec<String>,
    recursive: Option<bool>,
) -> Result<(), PreviewError> {
    let scope = app.asset_protocol_scope();
    let mut refused = Vec::new();
    for p in paths {
        let path = Path::new(&p);
        if !preview.grants.admits(path, scope.is_allowed(path)) {
            refused.push(p);
            continue;
        }
        let result = if recursive.unwrap_or(false) || path.is_dir() {
            scope.allow_directory(path, true)
        } else {
            scope.allow_file(path)
        };
        result.map_err(internal)?;
        if let Some(roots) = preview.grants.add_root(path) {
            set_playback_roots(&app.state::<PlaybackState>(), roots);
        }
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(not_allowed(&refused.join(", ")))
    }
}

#[derive(serde::Deserialize)]
pub struct OpenParams {
    dir: Option<String>,
    file: Option<String>,
    /// Output size for timeline playback; defaults to the YouTube preset.
    width: Option<u32>,
    height: Option<u32>,
}

#[tauri::command]
pub async fn playback_open<R: Runtime>(
    app: AppHandle<R>,
    preview: State<'_, Arc<Preview>>,
    params: OpenParams,
) -> Result<Value, PreviewError> {
    let preview = Arc::clone(&preview);
    tauri::async_runtime::spawn_blocking(move || {
        let (tools, font) = preview.tools()?;
        let session = if let Some(dir) = params.dir {
            let (w, h) = (params.width.unwrap_or(1920), params.height.unwrap_or(1080));
            let dir = Path::new(&dir);
            open_project_with(
                dir,
                &tools,
                font.as_deref(),
                OutputSpec::full(w, h),
                &preview.finishing(dir),
            )?
        } else if let Some(file) = params.file {
            let path = Path::new(&file);
            let given = app.asset_protocol_scope().is_allowed(path);
            if !preview.grants.admits(path, given) {
                return Err(not_allowed(&file));
            }
            open_file(path, &tools, font.as_deref())?
        } else {
            return Err(bad("playback_open needs `dir` or `file`"));
        };
        preview.playback.open(session)
    })
    .await
    .map_err(internal)?
}

/// Rebuilds the open timeline session with freshly fetched colour chains; see
/// [`Playback::refresh`].
#[tauri::command]
pub async fn playback_refresh_finishing(
    preview: State<'_, Arc<Preview>>,
    dir: String,
) -> Result<Value, PreviewError> {
    let preview = Arc::clone(&preview);
    tauri::async_runtime::spawn_blocking(move || {
        preview.playback.refresh(|output| {
            let (tools, font) = preview.tools()?;
            let dir = Path::new(&dir);
            open_project_with(
                dir,
                &tools,
                font.as_deref(),
                output,
                &preview.finishing(dir),
            )
        })
    })
    .await
    .map_err(internal)?
}

#[tauri::command]
pub fn playback_close(preview: State<'_, Arc<Preview>>) -> Result<(), PreviewError> {
    preview.playback.close()
}

#[tauri::command]
pub fn playback_status(preview: State<'_, Arc<Preview>>) -> Result<Value, PreviewError> {
    preview.playback.status()
}

#[tauri::command]
pub fn playback_control(
    preview: State<'_, Arc<Preview>>,
    cmd: String,
    value: Option<f64>,
    value2: Option<f64>,
) -> Result<Value, PreviewError> {
    preview
        .playback
        .control(&cmd, value.unwrap_or(0.0), value2.unwrap_or(0.0))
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
    tauri::async_runtime::spawn_blocking(move || Ok(Response::new(preview.playback.frame()?)))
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
