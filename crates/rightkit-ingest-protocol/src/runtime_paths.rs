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

    #[test]
    fn tls_client_name_carries_one_version_and_a_platform_suffix() {
        let name = tls_client_library_name();
        assert!(name.starts_with("tls-client-"), "{name}");
        assert!(name.contains("-1.15.1."), "{name}");
        assert!(
            name.ends_with(".dll") || name.ends_with(".dylib") || name.ends_with(".so"),
            "{name}"
        );
    }

    #[test]
    fn platform_file_names_match_the_target() {
        assert_eq!(ffmpeg_binary_name(), exe_name("ffmpeg"));
        assert_eq!(ytdlp_binary_name(), exe_name("yt-dlp"));
        assert_eq!(deno_binary_name(), exe_name("deno"));
        assert_eq!(exe_name("x").ends_with(".exe"), cfg!(windows));
        assert!(pdfium_library_name().contains("pdfium"));
    }

    #[test]
    fn default_settings_use_the_root_and_carry_no_override() {
        let root = Path::new("data-root");
        let settings = default_settings(root, Some("ort.dll".into()));
        assert_eq!(
            Path::new(&settings.output_dir),
            root.join("transcripts").as_path()
        );
        assert_eq!(settings.ort_dylib_path.as_deref(), Some("ort.dll"));
        assert!(settings.keep_media && settings.article_fit_copy);
        assert_eq!(settings.model_idle_minutes, DEFAULT_MODEL_IDLE_MINUTES);
        assert!(settings.model_dir.is_none() && settings.cookies_path.is_none());
        assert!(settings.downloads_dir.is_none());
    }
}
