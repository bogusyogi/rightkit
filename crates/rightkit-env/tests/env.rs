//! Behaviour of the environment reads against the real process environment.
//!
//! These live in `tests/` because the library is `#![forbid(unsafe_code)]`, and setting a variable
//! is `unsafe` in edition 2024. Each test owns one variable name, so tests running in parallel never
//! touch the same variable, and each removes its variable when it ends.

use rightkit_env::{is_set, non_empty, var, var_os, var_result, vars, vars_os};
use std::ffi::{OsStr, OsString};

struct Owned(&'static str);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this test set the name, and no other test uses it.
        unsafe { std::env::remove_var(self.0) };
    }
}

// Sets `name` for the rest of the test. The name must start unset, so the guard removes only what
// this test added.
fn set(name: &'static str, value: impl AsRef<OsStr>) -> Owned {
    assert!(std::env::var_os(name).is_none(), "{name} must start unset");
    // SAFETY: the name is unique to one test, and no other test reads or writes it.
    unsafe { std::env::set_var(name, value) };
    Owned(name)
}

// A value that is not valid Unicode on this platform: a byte of 0xFF on Unix, a lone surrogate
// on Windows.
#[cfg(unix)]
fn raw_value() -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(vec![b'a', 0xff, b'b'])
}

#[cfg(windows)]
fn raw_value() -> OsString {
    use std::os::windows::ffi::OsStringExt;
    OsString::from_wide(&[0x0061, 0xD800, 0x0062])
}

#[test]
fn var_returns_a_set_value_unchanged_and_the_other_reads_agree() {
    const NAME: &str = "RIGHTKIT_ENV_F10_TEXT";
    let _owned = set(NAME, "value with spaces ");
    assert_eq!(var(NAME).as_deref(), Some("value with spaces "));
    assert_eq!(
        var(String::from(NAME)).as_deref(),
        Some("value with spaces ")
    );
    assert_eq!(var_result(NAME).as_deref(), Ok("value with spaces "));
    assert_eq!(var_os(NAME), Some(OsString::from("value with spaces ")));
    assert!(is_set(NAME));
}

#[test]
fn an_unset_name_is_absent_with_not_present_as_its_error() {
    const NAME: &str = "RIGHTKIT_ENV_F10_UNSET";
    assert!(std::env::var_os(NAME).is_none(), "{NAME} must be unset");
    assert_eq!(var(NAME), None);
    assert!(matches!(
        var_result(NAME),
        Err(std::env::VarError::NotPresent)
    ));
    assert_eq!(var_os(NAME), None);
    assert!(!is_set(NAME));
    assert_eq!(non_empty(NAME), None);
}

#[test]
fn an_empty_value_is_set_but_is_not_non_empty() {
    const NAME: &str = "RIGHTKIT_ENV_F10_EMPTY";
    let _owned = set(NAME, "");
    assert_eq!(var(NAME).as_deref(), Some(""));
    assert_eq!(var_result(NAME).as_deref(), Ok(""));
    assert!(is_set(NAME));
    assert_eq!(non_empty(NAME), None);
}

#[test]
fn non_empty_treats_whitespace_only_as_empty() {
    const NAME: &str = "RIGHTKIT_ENV_F10_BLANK";
    let _owned = set(NAME, " \t  ");
    assert_eq!(non_empty(NAME), None);
    assert!(is_set(NAME));
}

#[test]
fn non_empty_returns_a_padded_value_without_trimming_it() {
    const NAME: &str = "RIGHTKIT_ENV_F10_PADDED";
    let _owned = set(NAME, "  padded  ");
    assert_eq!(non_empty(NAME).as_deref(), Some("  padded  "));
}

#[test]
fn names_that_cannot_be_set_are_absent() {
    assert_eq!(var(""), None);
    assert!(!is_set(""));
    assert_eq!(var("RIGHTKIT_ENV_F10_EQ=X"), None);
    assert!(!is_set("RIGHTKIT_ENV_F10_EQ=X"));
}

#[test]
fn a_value_that_is_not_unicode_is_hidden_from_text_reads_but_kept_as_os_string() {
    const NAME: &str = "RIGHTKIT_ENV_F10_RAW";
    let _owned = set(NAME, raw_value());
    assert_eq!(var(NAME), None, "text read refuses non-Unicode");
    assert!(
        matches!(var_result(NAME), Err(std::env::VarError::NotUnicode(_))),
        "text result reports NotUnicode"
    );
    assert_eq!(non_empty(NAME), None);
    assert!(is_set(NAME));
    assert_eq!(
        var_os(NAME),
        Some(raw_value()),
        "the OS-string read keeps every unit"
    );
}

#[test]
fn vars_lists_text_variables_and_leaves_out_values_that_are_not_unicode() {
    const TEXT: &str = "RIGHTKIT_ENV_F10_LIST_TEXT";
    const RAW: &str = "RIGHTKIT_ENV_F10_LIST_RAW";
    let _text = set(TEXT, "listed");
    let _raw = set(RAW, raw_value());

    let listed = vars();
    assert!(listed.contains(&(TEXT.to_string(), "listed".to_string())));
    assert!(
        listed.iter().all(|(name, _)| name.as_str() != RAW),
        "the non-Unicode variable is left out of vars()"
    );

    let raw_listed = vars_os();
    assert!(
        raw_listed
            .iter()
            .any(|(name, value)| { name.as_os_str() == OsStr::new(RAW) && *value == raw_value() })
    );
}
