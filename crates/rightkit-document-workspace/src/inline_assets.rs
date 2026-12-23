//! Size-capped reads of the files a local page refers to (stylesheets, images, fonts, media and
//! scripts), for a host that inlines them into a sandboxed preview.
//!
//! These functions do no path authorization. The caller passes a path it has already resolved
//! (symlinks followed) and checked for containment and grants.

use std::io::Read as _;
use std::path::Path;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;

use crate::WorkspaceError;

/// Largest asset returned inline.
pub const MAX_INLINE_ASSET_BYTES: u64 = 8 * 1024 * 1024;
/// Largest script or text module returned inline.
pub const MAX_INLINE_SCRIPT_BYTES: u64 = 2 * 1024 * 1024;

/// An inline asset: its MIME type and its bytes in standard base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InlineAsset {
    pub mime: String,
    pub base64: String,
}

/// MIME type of an extension that may be read as an inline asset; `None` refuses it. This is a
/// read allowlist, deliberately without scripts, JSON or WebAssembly: do not replace it with a
/// table used to serve a site.
pub fn asset_mime(ext: &str) -> Option<&'static str> {
    Some(match ext.to_ascii_lowercase().as_str() {
        "css" => "text/css",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" | "oga" => "audio/ogg",
        "webm" => "video/webm",
        "mp4" | "m4v" => "video/mp4",
        _ => return None,
    })
}

/// Whether an extension may be read as an inline script or text module.
pub fn script_ext_allowed(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "js" | "cjs" | "jsx" | "ts" | "tsx" | "md" | "mdx"
    )
}

/// Read an already authorized file as an inline asset of at most [`MAX_INLINE_ASSET_BYTES`].
pub fn read_inline_asset(target: &Path) -> Result<InlineAsset, WorkspaceError> {
    let ext = check_target(target, MAX_INLINE_ASSET_BYTES, "asset", |ext| {
        asset_mime(ext).is_some()
    })?;
    let mime = asset_mime(&ext).unwrap_or("");
    let mut bytes = Vec::new();
    open_capped(target, MAX_INLINE_ASSET_BYTES)?.read_to_end(&mut bytes)?;
    check_capped_len(bytes.len() as u64, MAX_INLINE_ASSET_BYTES, "asset")?;
    Ok(InlineAsset {
        mime: mime.to_string(),
        base64: STANDARD.encode(bytes),
    })
}

/// Read an already authorized UTF-8 script of at most [`MAX_INLINE_SCRIPT_BYTES`].
pub fn read_inline_script(target: &Path) -> Result<String, WorkspaceError> {
    check_target(
        target,
        MAX_INLINE_SCRIPT_BYTES,
        "script",
        script_ext_allowed,
    )?;
    let mut text = String::new();
    open_capped(target, MAX_INLINE_SCRIPT_BYTES)?.read_to_string(&mut text)?;
    check_capped_len(text.len() as u64, MAX_INLINE_SCRIPT_BYTES, "script")?;
    Ok(text)
}

/// Extension, file-type and size checks made before the file is opened. Returns the extension.
fn check_target(
    target: &Path,
    max_bytes: u64,
    noun: &str,
    check_ext: impl Fn(&str) -> bool,
) -> Result<String, WorkspaceError> {
    let ext = target
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_string();
    if !check_ext(&ext) {
        return Err(WorkspaceError::UnsupportedFormat(format!(
            "{noun} type is not allowed"
        )));
    }
    let meta = std::fs::metadata(target)?;
    if !meta.is_file() {
        return Err(WorkspaceError::FileNotFound(format!(
            "{noun} is not a file"
        )));
    }
    check_capped_len(meta.len(), max_bytes, noun)?;
    Ok(ext)
}

/// Opens a file for a read capped at `max_bytes + 1`. The stat in `check_target` runs earlier, so
/// the file can grow or be replaced before the read; the caller checks the bytes it actually read
/// with `check_capped_len`.
fn open_capped(
    target: &Path,
    max_bytes: u64,
) -> Result<std::io::Take<std::fs::File>, WorkspaceError> {
    Ok(std::fs::File::open(target)?.take(max_bytes.saturating_add(1)))
}

fn check_capped_len(len: u64, max_bytes: u64, noun: &str) -> Result<(), WorkspaceError> {
    if len > max_bytes {
        return Err(WorkspaceError::DocumentTooLarge(format!(
            "{noun} exceeds the inline size limit"
        )));
    }
    Ok(())
}
