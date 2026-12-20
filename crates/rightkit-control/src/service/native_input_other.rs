use super::native_window::NativeTarget;
use rightkit_daemon::ServiceError;
use serde_json::Value;

/// macOS reads a native window and never drives it: no event is posted and no
/// accessibility attribute is set.
#[cfg(target_os = "macos")]
pub fn run(t: &NativeTarget, _: &Value) -> Result<Value, Box<ServiceError>> {
    Err(Box::new(ServiceError::new(
        "bad_request",
        format!(
            "native input is not available on macOS; '{}' can only be read with ax and screenshot",
            t.label
        ),
    )))
}

#[cfg(not(target_os = "macos"))]
pub fn run(t: &NativeTarget, _: &Value) -> Result<Value, Box<ServiceError>> {
    match *t {}
}
