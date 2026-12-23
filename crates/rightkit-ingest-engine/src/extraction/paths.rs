//! Extracted from `extraction.rs` (audit decomposition). Behavior-preserving
//! code-motion; `use super::*` re-imports the crate-level deps and sibling items.
use super::*;

pub(crate) fn ffmpeg_path() -> PathBuf {
    installed_tool_path("ffmpeg").unwrap_or_else(|| missing_tool_path("ffmpeg"))
}

pub(crate) fn deno_path() -> Option<PathBuf> {
    installed_tool_path("deno")
}

pub(crate) fn default_ytdlp_cmd() -> Vec<String> {
    vec![installed_tool_path("yt-dlp")
        .unwrap_or_else(|| missing_tool_path("yt-dlp"))
        .to_string_lossy()
        .into_owned()]
}

fn installed_tool_path(name: &str) -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let resource_dir = rightkit_onnx::installed_resource_dir(&executable)?;
    let filename = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    Some(resource_dir.join("runtime").join(filename)).filter(|path| path.is_file())
}

fn missing_tool_path(name: &str) -> PathBuf {
    std::env::temp_dir()
        .join(rightkit_ingest_protocol::host::host().data_folder)
        .join("missing-runtime")
        .join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        })
}

pub(crate) fn auth_cookies_path(auth: &AuthStateSnapshot, settings: &Settings) -> Option<PathBuf> {
    auth.exported_cookies_path
        .as_ref()
        .map(PathBuf::from)
        .filter(|path| auth.exported_cookies_present && path.exists())
        .or_else(|| settings.cookies_path.as_ref().map(PathBuf::from))
}

pub(crate) use crate::app_data_root;
