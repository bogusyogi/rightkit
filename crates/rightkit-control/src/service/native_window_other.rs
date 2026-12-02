use rightkit_daemon::ServiceError;
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Copy)]
pub enum NativeTarget {}

pub fn lookup<'a>(_: &'a [NativeTarget], label: &str) -> Result<&'a NativeTarget, ServiceError> {
    Err(ServiceError::new(
        "no_such_target",
        format!("no native window '{label}'"),
    ))
}

pub fn ax(t: &NativeTarget) -> Result<Value, ServiceError> {
    match *t {}
}

pub fn screenshot(t: &NativeTarget, _: &Path) -> Result<(Vec<u8>, u64), ServiceError> {
    match *t {}
}
