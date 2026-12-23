#![forbid(unsafe_code)]

use std::ffi::{OsStr, OsString};

#[must_use]
pub fn var(name: impl AsRef<OsStr>) -> Option<String> {
    std::env::var(name).ok()
}

pub fn var_result(name: impl AsRef<OsStr>) -> Result<String, std::env::VarError> {
    std::env::var(name)
}

#[must_use]
pub fn var_os(name: impl AsRef<OsStr>) -> Option<OsString> {
    std::env::var_os(name)
}

#[must_use]
pub fn non_empty(name: impl AsRef<OsStr>) -> Option<String> {
    var(name).filter(|value| !value.trim().is_empty())
}

#[must_use]
pub fn is_set(name: impl AsRef<OsStr>) -> bool {
    std::env::var_os(name).is_some()
}

#[must_use]
pub fn vars() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

#[must_use]
pub fn vars_os() -> Vec<(OsString, OsString)> {
    std::env::vars_os().collect()
}
