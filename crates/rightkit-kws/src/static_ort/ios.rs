#![cfg(target_os = "ios")]

use std::ffi::CStr;

/// iOS cannot load a separate ONNX Runtime library: the app links the static
/// `onnxruntime.xcframework` (which Sherpa uses too). Hand ort that runtime's API
/// table so it never tries to load one, then build rightkit_onnx's process
/// environment (telemetry off, per-session thread pools) on it.
pub fn bind_static_runtime() -> Result<(), String> {
    use rightkit_onnx::ort;

    // SAFETY: `OrtGetApiBase` is ONNX Runtime's C entry point, resolved at link time
    // against the static runtime. It takes no arguments and returns a pointer to a
    // table with static lifetime.
    let base = unsafe { ort::sys::OrtGetApiBase() };
    if base.is_null() {
        return Err("linked ONNX Runtime returned no API base".into());
    }
    // SAFETY: `base` is non-null and points at the runtime's static `OrtApiBase`;
    // `GetVersionString` returns a static NUL-terminated string.
    let version = unsafe { CStr::from_ptr(((*base).GetVersionString)()) }
        .to_str()
        .map_err(|_| "linked ONNX Runtime version string is not UTF-8".to_string())?;
    // The same floor ort applies when it loads a library itself.
    let minor = version
        .split('.')
        .nth(1)
        .and_then(|minor| minor.parse::<u32>().ok())
        .unwrap_or(0);
    if minor < ort::MINOR_VERSION {
        return Err(format!(
            "linked ONNX Runtime {version} is older than the 1.{}.x this build requires",
            ort::MINOR_VERSION
        ));
    }
    // SAFETY: as above; `GetApi` returns null for an unsupported version.
    let api = unsafe { ((*base).GetApi)(ort::sys::ORT_API_VERSION) };
    if api.is_null() {
        return Err(format!(
            "linked ONNX Runtime {version} does not serve API version {}",
            ort::sys::ORT_API_VERSION
        ));
    }
    // Kept before environment creation, so a failed environment call may retry this same static
    // binding but cannot switch to a library path.
    crate::static_ort::STATIC_API.claim(|| {
        // SAFETY: `api` is non-null and points at the linked runtime's static table for the
        // requested version, at least as long as ort's `OrtApi`.
        ort::set_api(unsafe { (*api).clone() })
    })?;
    rightkit_onnx::checked_environment()
        .map(|_| ())
        .map_err(|error| format!("ONNX Runtime {version} environment: {error}"))
}
