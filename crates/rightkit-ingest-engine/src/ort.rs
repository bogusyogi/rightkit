//! The app's ONNX Runtime locations, expressed as a `rightkit-onnx` `BindSpec`.
//! Search order, validation, binding and the installed-bundle layout belong to
//! `rightkit-onnx`; this adapter owns only the product's shell-supplied path
//! and the diagnostic wording its callers have always shown.

use std::path::Path;

use rightkit_onnx::{
    BindError, BindSpec, BindVerification, BoundRuntime, CandidateSource, RuntimeCandidate,
    RuntimeSelection,
};

/// Order: the shell- or engine-supplied path (made absolute against the cwd,
/// as before), then the runtime bundled beside the installed executable.
/// No manifest verification, no `PATH` entry, and an inherited `ORT_DYLIB_PATH`
/// is neither cleared here nor replaced (a conflict is refused): callers
/// rebind lazily from worker threads, where removing a variable is unsound.
pub fn bind_spec(path: Option<&Path>) -> BindSpec {
    BindSpec {
        leading_candidates: path
            .map(|path| {
                let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
                RuntimeCandidate::new(absolute, CandidateSource::Bundled)
            })
            .into_iter()
            .collect(),
        clear_inherited_runtime: false,
        ..BindSpec::new(BindVerification::None)
    }
}

/// Bind the runtime (idempotent; keeps a matching inherited or earlier binding).
pub fn bind_runtime(path: Option<&Path>) -> Result<BoundRuntime, String> {
    rightkit_onnx::bind_installed_runtime(&bind_spec(path)).map_err(|e| error_text(&e))
}

/// Read-only search for readiness probes: nothing is bound or changed.
pub fn resolve_runtime(path: Option<&Path>) -> Result<RuntimeSelection, String> {
    rightkit_onnx::resolve_installed_runtime(&bind_spec(path)).map_err(|e| error_text(&e))
}

/// The wording callers showed when they handled `rightkit_onnx::RuntimeError`
/// directly, without `BindError`'s added prefix and candidate count.
pub fn error_text(error: &BindError) -> String {
    match error {
        BindError::NoRuntime { .. } => {
            "no supplied ONNX Runtime candidate is a regular file".to_owned()
        }
        BindError::Rejected(error) => error.to_string(),
        other => other.to_string(),
    }
}
