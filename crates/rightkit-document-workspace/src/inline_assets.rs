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

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn sized(dir: &tempfile::TempDir, name: &str, len: u64) -> std::path::PathBuf {
        let path = dir.path().join(name);
        std::fs::File::create(&path).unwrap().set_len(len).unwrap();
        path
    }

    #[test]
    fn reads_an_asset_and_a_script() {
        let dir = tempfile::tempdir().unwrap();
        let asset = read_inline_asset(&file(&dir, "a.CSS", b"a{}")).unwrap();
        assert_eq!(asset.mime, "text/css");
        assert_eq!(asset.base64, "YXt9");
        let text = read_inline_script(&file(&dir, "a.js", b"let a;")).unwrap();
        assert_eq!(text, "let a;");
    }

    #[test]
    fn refuses_types_outside_each_allowlist() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.js", "a.json", "a.wasm", "a.html", "a.mjs", "a.env", "a"] {
            assert_eq!(
                read_inline_asset(&file(&dir, name, b"x")),
                Err(WorkspaceError::UnsupportedFormat(
                    "asset type is not allowed".into()
                )),
                "{name}"
            );
        }
        for name in ["a.css", "a.json", "a.mjs", "a.env", "a"] {
            assert_eq!(
                read_inline_script(&file(&dir, name, b"x")),
                Err(WorkspaceError::UnsupportedFormat(
                    "script type is not allowed".into()
                )),
                "{name}"
            );
        }
    }

    #[test]
    fn refuses_directories_missing_files_and_non_utf8_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder.png");
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(
            read_inline_asset(&folder),
            Err(WorkspaceError::FileNotFound("asset is not a file".into()))
        );
        assert!(read_inline_asset(&dir.path().join("gone.png")).is_err());
        assert!(read_inline_script(&file(&dir, "bad.js", &[0xff, 0xfe])).is_err());
    }

    #[test]
    fn caps_each_read_at_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_inline_asset(&sized(&dir, "max.png", MAX_INLINE_ASSET_BYTES)).is_ok());
        assert_eq!(
            read_inline_asset(&sized(&dir, "over.png", MAX_INLINE_ASSET_BYTES + 1)),
            Err(WorkspaceError::DocumentTooLarge(
                "asset exceeds the inline size limit".into()
            ))
        );
        assert!(read_inline_script(&sized(&dir, "max.js", MAX_INLINE_SCRIPT_BYTES)).is_ok());
        assert_eq!(
            read_inline_script(&sized(&dir, "over.js", MAX_INLINE_SCRIPT_BYTES + 1)),
            Err(WorkspaceError::DocumentTooLarge(
                "script exceeds the inline size limit".into()
            ))
        );
    }

    #[test]
    fn a_file_that_grows_after_the_stat_is_cut_at_one_byte_over_and_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = sized(&dir, "grown.png", 64);
        let mut bytes = Vec::new();
        open_capped(&path, 16)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes.len(), 17);
        assert!(check_capped_len(bytes.len() as u64, 16, "asset").is_err());
    }
}
