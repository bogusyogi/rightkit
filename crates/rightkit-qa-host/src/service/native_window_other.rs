use rightkit_daemon::ServiceError;
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Copy)]
pub enum NativeTarget {}

pub fn lookup<'a>(
    _: &'a [NativeTarget],
    label: &str,
) -> Result<&'a NativeTarget, Box<ServiceError>> {
    Err(Box::new(ServiceError::new(
        "no_such_target",
        format!("no native window '{label}'"),
    )))
}

pub fn ax(t: &NativeTarget) -> Result<Value, Box<ServiceError>> {
    match *t {}
}

pub fn screenshot(t: &NativeTarget, _: &Path) -> Result<(Vec<u8>, u64), Box<ServiceError>> {
    match *t {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_window_lookup_refuses_an_unregistered_target() {
        assert!(lookup(&[], "unregistered").is_err());
    }
}
