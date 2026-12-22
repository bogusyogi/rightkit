//! Bind the ONNX Runtime an installed app ships, and say which one was bound.

use crate::{configure_runtime, installed_runtime_candidate, CandidateSource, RuntimeCandidate};

/// Bind `onnxruntime.dll` from beside the executable, else from the installed resources `subdir`,
/// logging `ort_dylib_resolved` or `ort_dylib_unresolved` through `sink`. Windows installs only;
/// call before any ORT use and before threads start.
pub fn configure_bundled_runtime(subdir: &str, sink: fn(&str, &str)) {
    let candidates: Vec<RuntimeCandidate> = std::env::current_exe()
        .ok()
        .into_iter()
        .flat_map(|exe| {
            let sibling = exe.parent().map(|dir| {
                RuntimeCandidate::new(dir.join("onnxruntime.dll"), CandidateSource::Bundled)
            });
            sibling
                .into_iter()
                .chain(installed_runtime_candidate(&exe, subdir))
        })
        .collect();
    match configure_runtime(candidates) {
        Ok(selection) => sink(
            "ort_dylib_resolved",
            &format!(
                "onnxruntime_file={}",
                selection
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("unnamed")
            ),
        ),
        Err(error) => sink(
            "ort_dylib_unresolved",
            &format!(
                "no bundled onnxruntime.dll found; ort will fall back to the OS \
                 loader (System32 WinML build) which HANGS session creation ({error})"
            ),
        ),
    }
}
