use super::native_window::NativeTarget;
use rightkit_daemon::ServiceError;
use serde_json::Value;

pub fn run(t: &NativeTarget, _: &Value) -> Result<Value, Box<ServiceError>> {
    match *t {}
}
