//! Bundled-runtime file names and default settings, shared by the shell and the
//! engine (audit D3, #208).
//!
//! These were written twice (once per process) and had begun to drift: the
//! `tls-client` version was hard-coded in both copies, and the shell and the
//! engine each built their own default `Settings` and their own env-var
//! helpers. They live here once.

use std::path::Path;

use crate::{Settings, DEFAULT_MODEL_IDLE_MINUTES};

/// The `tls-client` release the bundle ships. One literal for every platform
/// name below; bump it here only.
macro_rules! tls_client_version {
    () => {
        "1.15.1"
    };
}

/// Filename of the bundled `tls-client` shared library for this target. A Rust
/// arm64 binary (Apple Silicon) cannot dlopen an x86_64 dylib, so macOS picks
/// by architecture.
pub fn tls_client_library_name() -> &'static str {
    if cfg!(windows) {
        concat!("tls-client-windows-64-", tls_client_version!(), ".dll")
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            concat!("tls-client-darwin-arm64-", tls_client_version!(), ".dylib")
        } else {
            concat!("tls-client-darwin-amd64-", tls_client_version!(), ".dylib")
        }
    } else {
        concat!(
            "tls-client-linux-ubuntu-amd64-",
            tls_client_version!(),
            ".so"
        )
    }
}

/// Per-platform PDFium dynamic-library filename.
pub fn pdfium_library_name() -> &'static str {
    if cfg!(windows) {
        "pdfium.dll"
    } else if cfg!(target_os = "macos") {
        "libpdfium.dylib"
    } else {
        "libpdfium.so"
    }
}

/// `stem` with the platform executable suffix (`ffmpeg` -> `ffmpeg.exe` on Windows).
pub fn exe_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_string()
    }
}

/// Bundled ffmpeg filename.
pub fn ffmpeg_binary_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| rightkit_ffmpeg::Tool::Ffmpeg.file_name(std::env::consts::OS))
}

/// Bundled yt-dlp filename.
pub fn ytdlp_binary_name() -> &'static str {
    if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    }
}

/// Bundled deno filename.
pub fn deno_binary_name() -> &'static str {
    if cfg!(windows) {
        "deno.exe"
    } else {
        "deno"
    }
}

/// Default `Settings` for a data root. `ort_dylib_path` is resolved by the caller because it
/// depends on RightKit's runtime resolver. No environment variable is read: the output folder is
/// `<root>/transcripts` and the cookie, model and downloads overrides start unset.
pub fn default_settings(root: &Path, ort_dylib_path: Option<String>) -> Settings {
    Settings {
        output_dir: root.join("transcripts").to_string_lossy().to_string(),
        cookies_path: None,
        ort_dylib_path,
        keep_media: true,
        // Retained for the persisted settings.json format; the engine holds no speech model.
        model_dir: None,
        downloads_dir: None,
        article_fit_copy: true,
        model_idle_minutes: DEFAULT_MODEL_IDLE_MINUTES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;
    use std::path::{Path, PathBuf};

    #[test]
    fn default_settings_put_transcripts_under_the_root_and_pass_the_ort_path_through() {
        let root = Path::new("/data/root");
        let with_ort = default_settings(root, Some("/lib/onnx".into()));
        assert_eq!(
            PathBuf::from(&with_ort.output_dir),
            root.join("transcripts")
        );
        assert_eq!(with_ort.ort_dylib_path.as_deref(), Some("/lib/onnx"));

        let without_ort = default_settings(root, None);
        assert_eq!(without_ort.ort_dylib_path, None);
    }

    #[test]
    fn default_settings_differ_from_settings_default_only_in_the_output_folder() {
        let mut from_helper =
            serde_json::to_value(default_settings(Path::new("/r"), None)).unwrap();
        let mut plain = serde_json::to_value(Settings::default()).unwrap();
        from_helper.as_object_mut().unwrap().remove("output_dir");
        plain.as_object_mut().unwrap().remove("output_dir");
        assert_eq!(from_helper, plain);
    }

    #[test]
    fn tls_client_library_name_uses_the_loader_extension_for_the_target() {
        let name = tls_client_library_name();
        assert!(name.starts_with("tls-client-"), "{name}");
        let suffix = if cfg!(windows) {
            ".dll"
        } else if cfg!(target_os = "macos") {
            ".dylib"
        } else {
            ".so"
        };
        assert!(name.ends_with(suffix), "{name}");
        if cfg!(target_os = "macos") {
            let arch = if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "amd64"
            };
            assert!(name.contains(format!("darwin-{arch}").as_str()), "{name}");
        }
    }

    #[test]
    fn pdfium_library_name_is_a_platform_shared_library() {
        let name = pdfium_library_name();
        assert!(name.contains("pdfium"), "{name}");
        let suffix = if cfg!(windows) {
            ".dll"
        } else if cfg!(target_os = "macos") {
            ".dylib"
        } else {
            ".so"
        };
        assert!(name.ends_with(suffix), "{name}");
    }

    #[test]
    fn exe_name_adds_the_executable_suffix_only_on_windows() {
        if cfg!(windows) {
            assert_eq!(exe_name("ffmpeg"), "ffmpeg.exe");
        } else {
            assert_eq!(exe_name("ffmpeg"), "ffmpeg");
        }
    }

    #[test]
    fn bundled_tool_names_carry_the_platform_suffix_and_are_stable() {
        assert_eq!(ytdlp_binary_name(), exe_name("yt-dlp").as_str());
        assert_eq!(deno_binary_name(), exe_name("deno").as_str());

        let ffmpeg = ffmpeg_binary_name();
        assert!(ffmpeg.starts_with("ffmpeg"), "{ffmpeg}");
        assert_eq!(ffmpeg.ends_with(".exe"), cfg!(windows), "{ffmpeg}");
        assert_eq!(ffmpeg_binary_name(), ffmpeg);
    }
}
