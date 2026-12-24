//! Command-line verbs over this crate: the cleanup plan, apply, restore and history commands and
//! the mounted-drive listing. The app names its command and product, reaches its engine and prints.

use serde_json::{Value, json};

pub mod cleanup;
pub mod requests;
pub mod storage;
pub mod volumes;

/// A command that did not succeed: the JSON to print, if any, and the exit code.
#[derive(Debug)]
pub struct CliFailure {
    pub body: Option<Value>,
    pub exit: u8,
}

impl From<String> for CliFailure {
    fn from(message: String) -> Self {
        Self {
            body: Some(json!({ "error": message })),
            exit: 2,
        }
    }
}

impl From<&str> for CliFailure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

/// Removes `flag` from `args` and says whether it was there.
pub fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    if let Some(index) = args.iter().position(|s| s == flag) {
        args.remove(index);
        true
    } else {
        false
    }
}

/// Removes `flag` and its value from `args`. A missing value or a second `flag` is an error.
pub fn take_option(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    if let Some(index) = args.iter().position(|s| s == flag) {
        args.remove(index);
        if index >= args.len() || args[index].starts_with('-') {
            return Err(format!("{flag} requires a value"));
        }
        let value = args.remove(index);
        if args.iter().any(|s| s == flag) {
            return Err(format!("duplicate {flag}"));
        }
        Ok(Some(value))
    } else {
        Ok(None)
    }
}

pub fn require_empty(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        Ok(())
    } else {
        Err(format!("unexpected arguments: {}", args.join(" ")))
    }
}
