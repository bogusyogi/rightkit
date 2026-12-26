//! Runtime path helpers — small shared constants for staged runtime files.
//!
//! These used to live inside the heavy extraction modules (e.g. `article.rs`
//! hosted the `tls-client` library filename). They are now shell-local so the
//! extraction code can be removed without breaking `main.rs` runtime wiring.

use std::path::PathBuf;

pub fn installed_resource_dir_from_current_exe() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| rightkit_onnx::installed_resource_dir(&exe))
}

/// The path of a program that is not installed: beside the app, where only its installer writes. It
/// is started like any other path, so it is never one in a temporary folder that others can fill.
pub(crate) fn missing_program(name: &str) -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| std::path::MAIN_SEPARATOR_STR.into())
        .join("missing-runtime")
        .join(name)
}

pub fn sidecar_binary_name() -> String {
    rightkit_ingest_protocol::exe_name(crate::shell_config::config().engine_binary)
}

/// Installed sidecar locations: beside the executable, then in its resource dir.
pub fn installed_sidecar_candidates() -> Vec<PathBuf> {
    std::env::current_exe()
        .ok()
        .into_iter()
        .flat_map(|exe| {
            let adjacent = exe.parent().map(|dir| dir.join(sidecar_binary_name()));
            let in_resources = rightkit_onnx::installed_resource_dir(&exe)
                .map(|dir| dir.join(sidecar_binary_name()));
            adjacent.into_iter().chain(in_resources)
        })
        .collect()
}

/// Resolve the installed sidecar without consulting cwd or checkout paths.
pub fn resolve_sidecar_binary() -> String {
    installed_sidecar_candidates()
        .iter()
        .find(|candidate| candidate.is_file())
        .cloned()
        .or_else(|| {
            installed_resource_dir_from_current_exe().map(|dir| dir.join(sidecar_binary_name()))
        })
        .unwrap_or_else(|| missing_program(&sidecar_binary_name()))
        .to_string_lossy()
        .to_string()
}

// Bundled-runtime filenames come from the shared protocol crate (audit D3).
pub use rightkit_ingest_protocol::{
    deno_binary_name, ffmpeg_binary_name, tls_client_library_name, ytdlp_binary_name,
};
