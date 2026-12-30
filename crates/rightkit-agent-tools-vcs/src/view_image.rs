//! `view_image` tool — loads a local image into a model-visible content block.
//!
//! This is the agent tool half of FEATURE-MATRIX #67 (multimodal/image input).
//! The Tauri transcript renderer detects the `[image-block]` prefix in the
//! summary and renders the image inline instead of as a raw path string.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_agent_policy::{CapabilityClass, PermissionDecision, PermissionEngine};
use rightkit_fs::{canonicalize_plain, contain, is_within};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

/// The image a path names, relative to the workspace root or absolute inside it, in any spelling that
/// resolves there. The text is checked first: asking the disk about a network path already connects
/// Windows to that server, so one is followed only below a workspace that lies on it.
fn resolve_in_workspace(raw: &str, workspace_root: &Path) -> Result<PathBuf, String> {
    let given = Path::new(raw);
    let refused = |reason: &dyn std::fmt::Display| {
        format!(
            "Cannot use path '{raw}' in the workspace root '{}': {reason}",
            workspace_root.display()
        )
    };
    if !given.is_absolute() {
        return contain(workspace_root, given).map_err(|e| refused(&e));
    }
    let mut start = raw.chars();
    let network = matches!(
        (start.next(), start.next()),
        (Some('/' | '\\'), Some('/' | '\\'))
    );
    if network && given.strip_prefix(workspace_root).is_err() {
        return Err(refused(&"it is a network path outside the workspace"));
    }
    if given
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(refused(&"it contains `..`"));
    }
    if !is_within(workspace_root, given) {
        return Err(refused(&"it escapes the workspace root"));
    }
    canonicalize_plain(given).map_err(|e| refused(&e))
}

/// Supported image extensions and their MIME types.
const IMAGE_EXTENSIONS: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("bmp", "image/bmp"),
    ("svg", "image/svg+xml"),
    ("ico", "image/x-icon"),
    ("tiff", "image/tiff"),
    ("tif", "image/tiff"),
];

fn classify_image(ext: &str) -> Option<&'static str> {
    IMAGE_EXTENSIONS
        .iter()
        .find(|(e, _)| *e == ext)
        .map(|(_, mime)| *mime)
}

/// Cap the image size to avoid blowing up the context window (max ~20 MB base64).
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

pub struct ViewImageTool;

#[async_trait::async_trait]
impl Tool for ViewImageTool {
    fn name(&self) -> &str {
        "view_image"
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn description(&self) -> &str {
        "Load a local image file and render it as an inline image in the transcript. \
         Takes a path (relative to workspace or absolute within workspace). \
         Supports PNG, JPEG, GIF, WebP, BMP, SVG, TIFF, ICO. \
         The image must be under the workspace root; read-deny glob rules apply."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["path"],
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Path to the image file (relative to workspace root or absolute within workspace)"
                }
            }
        })
    }

    fn capability_class(&self) -> Option<CapabilityClass> {
        // view_image reads files like read_file — classify as ReadFile so it
        // inherits the same permission gate.
        Some(CapabilityClass::ReadFile)
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let path_str = match args["path"].as_str() {
            Some(p) => p,
            None => return ToolResult::error("Missing required argument: path"),
        };

        let resolved = resolve_in_workspace(path_str, &ctx.workspace_root).or_else(|refused| {
            // A network path is never followed outside the workspace.
            if path_str.starts_with("//") || path_str.starts_with("\\\\") {
                return Err(refused);
            }
            crate::read_file::resolve_for(path_str, ctx, crate::read_file::PathAccess::Read)
                .map_err(|_| refused)
        });
        let path = match resolved {
            Ok(p) => p,
            Err(e) => return ToolResult::error(e),
        };

        if let Err(error) =
            crate::read_file::enforce_path_deny(ctx, &path, crate::read_file::PathAccess::Read)
        {
            return ToolResult::error(error);
        }
        let policy_path = crate::read_file::policy_target_path(&path, &ctx.workspace_root);

        // Permission check — reuses the same ReadFile gate as read_file.
        let engine = PermissionEngine::new();
        let verdict = engine.evaluate(
            CapabilityClass::ReadFile,
            ctx.permission_mode,
            ctx.workspace_trust,
            Some(&policy_path),
            false,
        );
        if verdict.decision == PermissionDecision::Deny {
            return ToolResult::error(format!(
                "Permission denied: {} (policy: {})",
                verdict.reason, verdict.policy_source
            ));
        }

        // Validate it's a file, not a directory.
        if !path.is_file() {
            if path.is_dir() {
                return ToolResult::error(format!(
                    "'{}' is a directory, not an image file.",
                    path.display()
                ));
            }
            return ToolResult::error(format!("File not found: '{}'", path.display()));
        }

        // Validate extension is a supported image type.
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();

        let mime = match classify_image(&ext) {
            Some(m) => m,
            None => {
                return ToolResult::error(format!(
                    "'{}' does not appear to be a supported image file. \
                     Extension '{}' is not a recognized image format. \
                     Supported: PNG, JPEG, GIF, WebP, BMP, SVG, TIFF, ICO.",
                    path.display(),
                    ext,
                ));
            }
        };

        // Size check before reading.
        let metadata = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                return ToolResult::error(format!(
                    "Failed to read metadata for '{}': {e}",
                    path.display()
                ))
            }
        };
        if metadata.len() > MAX_IMAGE_BYTES {
            return ToolResult::error(format!(
                "Image '{}' is too large ({} bytes). Maximum size is {MAX_IMAGE_BYTES} bytes (20 MB).",
                path.display(),
                metadata.len(),
            ));
        }

        // Read and encode.
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                return ToolResult::error(format!(
                    "Failed to read image file '{}': {e}",
                    path.display()
                ))
            }
        };

        // ENG-19: cross-check the extension-declared type against the file's
        // actual magic bytes for the formats we can sniff cheaply. A
        // mismatch (e.g. a renamed/mislabeled binary) is presented as an
        // explicit unsupported-preview error instead of silently decoding
        // and displaying whatever bytes happen to be there.
        if let Some(reason) = magic_bytes_mismatch(&ext, &bytes) {
            return ToolResult::error(format!(
                "'{}' is unsupported for image preview: {reason}. \
                 Use read_file to inspect its raw bytes instead.",
                path.display()
            ));
        }

        let mut bytes = bytes;
        let mut dimensions = image_dimensions(&path, &bytes);
        // Over the provider's longest edge: scale down before it is encoded and sent.
        if let Some((w, h)) = dimensions {
            if let Some((scaled, w, h)) =
                crate::read_file::downscale_for_provider(&bytes, mime, w, h)
            {
                bytes = scaled;
                dimensions = Some((w, h));
            }
        }
        let size = bytes.len();
        let encoded = rightkit_crypto::base64_encode(&bytes);
        let dimensions = dimensions
            .map(|(w, h)| format!("{w}x{h}"))
            .unwrap_or_else(|| "unknown".to_string());

        // Return a structured image content block. The [image-block] prefix is a
        // convention the Tauri transcript renderer detects to render inline <img>
        // instead of showing the raw data URL.
        let data_url = format!("data:{mime};base64,{encoded}");
        ToolResult::ok(format!(
            "[image-block]\npath: {}\nsize: {size} bytes\nmime: {mime}\ndimensions: {dimensions}\ndata_url: {data_url}",
            path.display(),
        ))
        .with_image(data_url)
    }
}

/// Check the raw bytes' magic signature against what the file's extension
/// declares, for the formats with a cheap, unambiguous signature (PNG,
/// GIF, JPEG). Returns `Some(reason)` on a confirmed mismatch, `None` when
/// the signature matches or the format isn't one this function sniffs
/// (SVG/WebP/BMP/ICO/TIFF pass through unchecked here).
fn magic_bytes_mismatch(ext: &str, bytes: &[u8]) -> Option<String> {
    let looks_like =
        |signature: &[u8]| bytes.len() >= signature.len() && &bytes[..signature.len()] == signature;
    let is_png = looks_like(b"\x89PNG\r\n\x1a\n");
    let is_gif = looks_like(b"GIF87a") || looks_like(b"GIF89a");
    let is_jpeg = bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] == 0xd8;

    match ext {
        "png" if !is_png => {
            Some("extension is .png but the file does not start with a PNG signature".to_string())
        }
        "gif" if !is_gif => {
            Some("extension is .gif but the file does not start with a GIF signature".to_string())
        }
        "jpg" | "jpeg" if !is_jpeg => Some(
            "extension is .jpg/.jpeg but the file does not start with a JPEG signature".to_string(),
        ),
        _ => None,
    }
}

/// Detect image dimensions from the raw bytes (same logic as `read_image_file`).
fn image_dimensions(path: &Path, bytes: &[u8]) -> Option<(u32, u32)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") => Some((
            u32::from_be_bytes(bytes[16..20].try_into().ok()?),
            u32::from_be_bytes(bytes[20..24].try_into().ok()?),
        )),
        "gif"
            if bytes.len() >= 10
                && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) =>
        {
            Some((
                u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32,
                u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32,
            ))
        }
        "jpg" | "jpeg" => jpeg_dimensions(bytes),
        _ => None,
    }
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut i = 2usize;
    while i + 8 < bytes.len() {
        if bytes[i] != 0xff {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        i += 2;
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let len = u16::from_be_bytes(bytes[i..i + 2].try_into().ok()?) as usize;
        if len < 2 || i + len > bytes.len() {
            break;
        }
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) && len >= 7
        {
            let h = u16::from_be_bytes(bytes[i + 3..i + 5].try_into().ok()?) as u32;
            let w = u16::from_be_bytes(bytes[i + 5..i + 7].try_into().ok()?) as u32;
            return Some((w, h));
        }
        i += len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_in(root: &std::path::Path) -> ToolContext {
        ToolContext::new(
            "test-session",
            root,
            rightkit_agent_policy::PermissionMode::Bypass,
            rightkit_agent_policy::WorkspaceTrust::Trusted,
        )
    }

    /// Create a temp dir outside AppData to avoid the default read deny-glob `**/AppData/**`.
    fn safe_tempdir() -> tempfile::TempDir {
        // Beside the test binary: inside the managed build target, outside AppData.
        let base = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join("rightkit-agent-test-tmp");
        std::fs::create_dir_all(&base).ok();
        tempfile::TempDir::new_in(&base).unwrap()
    }

    #[tokio::test]
    async fn view_image_rejects_missing_path() {
        let ctx = ctx_in(&std::env::temp_dir());
        let result = ViewImageTool.execute(json!({}), &ctx).await;
        assert!(result.is_error);
        assert!(result.content.contains("Missing required argument"));
    }

    #[tokio::test]
    async fn view_image_rejects_nonexistent_file() {
        let ctx = ctx_in(&std::env::temp_dir());
        let result = ViewImageTool
            .execute(json!({"path": "nonexistent_file_xyz.png"}), &ctx)
            .await;
        assert!(result.is_error);
    }

    #[tokio::test]
    async fn view_image_rejects_non_image_extension() {
        let tmp = safe_tempdir();
        std::fs::write(tmp.path().join("test_view_image.txt"), "not an image").unwrap();
        let ctx = ctx_in(tmp.path());
        let result = ViewImageTool
            .execute(json!({"path": "test_view_image.txt"}), &ctx)
            .await;
        assert!(result.is_error, "expected error, got: {}", result.content);
        assert!(
            result
                .content
                .contains("does not appear to be a supported image"),
            "unexpected error: {}",
            result.content
        );
    }

    #[tokio::test]
    async fn view_image_accepts_valid_png() {
        let tmp = safe_tempdir();
        // Minimal valid PNG (1x1 red pixel)
        let png_bytes: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // signature
            0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, // IHDR chunk len=13
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, // 1x1
            0x08, 0x02, 0x00, 0x00, 0x00, // bit depth=8, color=RGB
            0x90, 0x77, 0x53, 0xDE, // IHDR CRC
            0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, // IDAT chunk len=10
            0x78, 0x9C, 0x62, 0x60, 0x60, 0x60, 0x00, 0x00, // compressed "0 0 0"
            0x00, 0x04, 0x00, 0x01, 0x27, 0x34, 0x04, 0x2E, // IDAT CRC
            0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, // IEND
            0xAE, 0x42, 0x60, 0x82, // IEND CRC
        ];
        std::fs::write(tmp.path().join("test_view_image.png"), png_bytes).unwrap();
        let ctx = ctx_in(tmp.path());
        let result = ViewImageTool
            .execute(json!({"path": "test_view_image.png"}), &ctx)
            .await;
        assert!(
            !result.is_error,
            "expected success, got error: {}",
            result.content
        );
        assert!(result.content.starts_with("[image-block]"));
        assert!(result.content.contains("data_url: data:image/png;base64,"));
        assert!(result.content.contains("dimensions: 1x1"));
    }

    /// ENG-19: a `.png`-named file whose bytes are not actually a PNG is
    /// reported as unsupported for preview rather than being decoded/shown.
    #[tokio::test]
    async fn view_image_rejects_extension_signature_mismatch() {
        let tmp = safe_tempdir();
        std::fs::write(tmp.path().join("fake.png"), b"not really a png").unwrap();
        let ctx = ctx_in(tmp.path());
        let result = ViewImageTool
            .execute(json!({"path": "fake.png"}), &ctx)
            .await;
        assert!(result.is_error, "expected error, got: {}", result.content);
        assert!(
            result.content.contains("unsupported for image preview"),
            "unexpected error: {}",
            result.content
        );
    }
}

#[cfg(test)]
mod containment_tests {
    use super::*;

    #[test]
    fn only_a_path_inside_the_workspace_is_resolved() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("app");
        let sibling = dir.path().join("app-secret");
        for folder in [&root, &sibling] {
            std::fs::create_dir(folder).expect("folder");
            std::fs::write(folder.join("a.png"), b"x").expect("image");
        }
        let real = canonicalize_plain(root.join("a.png")).expect("real path");
        let resolve = |path: &Path| resolve_in_workspace(path.to_str().expect("utf-8"), &root);
        assert_eq!(resolve(Path::new("a.png")), Ok(real.clone()));
        assert_eq!(resolve(&root.join("a.png")), Ok(real.clone()));
        assert_eq!(resolve(&real), Ok(real));

        assert!(resolve(&sibling.join("a.png")).is_err());
        assert!(resolve(Path::new("../app-secret/a.png")).is_err());
        assert!(resolve(&root.join("../app-secret/a.png")).is_err());
        assert!(resolve(Path::new("//server/share/a.png")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_workspace_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("app");
        std::fs::create_dir(&root).expect("folder");
        std::fs::write(dir.path().join("a.png"), b"x").expect("image");
        std::os::unix::fs::symlink(dir.path().join("a.png"), root.join("b.png")).expect("link");
        assert!(resolve_in_workspace("b.png", &root).is_err());
        let absolute = root.join("b.png");
        assert!(resolve_in_workspace(absolute.to_str().expect("utf-8"), &root).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_absolute_path_through_another_name_of_the_workspace_is_accepted() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("app");
        std::fs::create_dir(&root).expect("folder");
        std::fs::write(root.join("a.png"), b"x").expect("image");
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).expect("link");
        let given = alias.join("a.png");
        assert_eq!(
            resolve_in_workspace(given.to_str().expect("utf-8"), &root),
            canonicalize_plain(root.join("a.png")).map_err(|e| e.to_string())
        );
    }
}
