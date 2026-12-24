//! The ONNX Runtime an app ships with its engine, bound once per process, so every crate in the
//! process binds the same file.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::{
    bind_installed_runtime, init_environment, runtime_filename, BindError, BindSpec,
    BindVerification, CandidateSource, RuntimeCandidate, RuntimeError, VerificationFailure,
};

static BOUND: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Verify, bind and initialise the installed bundle's runtime: its `runtime/` resource folder,
/// then the program's folder, `runtime/` and `resources/runtime/` beside it. The library must
/// match the `manifest.json` next to it. On Windows its folder goes on `PATH`, so a sibling
/// `DirectML.dll` resolves. An inherited `ORT_DYLIB_PATH` is kept and must name the same file.
/// The first success is remembered. The error is the underlying `RuntimeError` text.
pub fn bind_app_runtime() -> Result<PathBuf, String> {
    let mut bound = BOUND.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(path) = bound.as_ref() {
        return Ok(path.clone());
    }
    let mut spec = BindSpec::new(BindVerification::Manifest);
    spec.clear_inherited_runtime = false;
    spec.prepend_path = cfg!(windows);
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        let name = runtime_filename();
        spec.bundled_candidates = [
            dir.join(name),
            dir.join("runtime").join(name),
            dir.join("resources").join("runtime").join(name),
        ]
        .into_iter()
        .map(|p| RuntimeCandidate::new(p, CandidateSource::Bundled))
        .collect();
    }
    let selection = bind_installed_runtime(&spec)
        .map_err(bind_message)?
        .binding
        .selection;
    init_environment(&selection, &Default::default())?;
    *bound = Some(selection.path.clone());
    Ok(selection.path)
}

/// The `RuntimeError` behind a bind failure, without the `ONNX Runtime ...` prefixes
/// [`BindError`] adds.
fn bind_message(error: BindError) -> String {
    match error {
        BindError::NoRuntime { candidates } if candidates.is_empty() => {
            RuntimeError::NoCandidates.to_string()
        }
        BindError::NoRuntime { candidates } => RuntimeError::NotFound {
            diagnostics: candidates,
        }
        .to_string(),
        BindError::Rejected(e) => e.to_string(),
        BindError::VerificationFailed {
            reason: VerificationFailure::Manifest(e),
            ..
        } => e.to_string(),
        // Catalog failures: this bind verifies by manifest, so none is produced.
        #[cfg(feature = "catalog")]
        other => other.to_string(),
    }
}
