//! Behavioral regression tests for `rightkit-env`.
//!
//! Lives in `tests/` because `src/lib.rs` enforces `#![forbid(unsafe_code)]`, while edition 2024
//! marks `std::env::set_var` / `remove_var` as `unsafe`. Every test acquires `ENV_LOCK` so
//! mutations never race with concurrent reads across test threads.

use std::ffi::{OsStr, OsString};
use std::sync::Mutex;

use rightkit_env::{is_set, non_empty, var, var_os, var_result, vars, vars_os};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    name: &'static str,
}

impl EnvGuard {
    fn set(name: &'static str, value: impl AsRef<OsStr>) -> Self {
        assert!(std::env::var_os(name).is_none(), "{name} must start unset");
        // SAFETY: callers hold ENV_LOCK for the lifetime of this guard.
        unsafe { std::env::set_var(name, value) };
        Self { name }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        // SAFETY: callers hold ENV_LOCK for the lifetime of this guard.
        unsafe { std::env::remove_var(self.name) };
    }
}

#[cfg(unix)]
fn non_unicode_value() -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(vec![b'a', 0xff, b'b'])
}

#[cfg(windows)]
fn non_unicode_value() -> OsString {
    use std::os::windows::ffi::OsStringExt;
    OsString::from_wide(&[0x0061, 0xD800, 0x0062])
}

#[test]
fn set_and_unset_variables_agree_across_all_readers() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    const SET_KEY: &str = "RIGHTKIT_ENV_REG_SET";
    const UNSET_KEY: &str = "RIGHTKIT_ENV_REG_UNSET";

    assert!(std::env::var_os(UNSET_KEY).is_none());
    assert_eq!(var(UNSET_KEY), None);
    assert!(matches!(
        var_result(UNSET_KEY),
        Err(std::env::VarError::NotPresent)
    ));
    assert_eq!(var_os(UNSET_KEY), None);
    assert!(!is_set(UNSET_KEY));
    assert_eq!(non_empty(UNSET_KEY), None);

    let _guard = EnvGuard::set(SET_KEY, "value with spaces ");
    assert_eq!(var(SET_KEY).as_deref(), Some("value with spaces "));
    assert_eq!(
        var(String::from(SET_KEY)).as_deref(),
        Some("value with spaces ")
    );
    assert_eq!(var_result(SET_KEY).as_deref(), Ok("value with spaces "));
    assert_eq!(var_os(SET_KEY), Some(OsString::from("value with spaces ")));
    assert!(is_set(SET_KEY));
}

#[test]
fn non_empty_filters_empty_and_whitespace_but_preserves_padding() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    const EMPTY: &str = "RIGHTKIT_ENV_REG_EMPTY";
    const BLANK: &str = "RIGHTKIT_ENV_REG_BLANK";
    const PADDED: &str = "RIGHTKIT_ENV_REG_PADDED";

    let _g1 = EnvGuard::set(EMPTY, "");
    assert_eq!(var(EMPTY).as_deref(), Some(""));
    assert!(is_set(EMPTY));
    assert_eq!(non_empty(EMPTY), None);

    let _g2 = EnvGuard::set(BLANK, " \t\n ");
    assert!(is_set(BLANK));
    assert_eq!(non_empty(BLANK), None);

    let _g3 = EnvGuard::set(PADDED, "  keep-spaces  ");
    assert_eq!(non_empty(PADDED).as_deref(), Some("  keep-spaces  "));
}

#[test]
fn invalid_variable_names_report_absent() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(var(""), None);
    assert!(!is_set(""));
    assert_eq!(var("RIGHTKIT_ENV_REG_BAD=1"), None);
    assert!(!is_set("RIGHTKIT_ENV_REG_BAD=1"));
}

#[test]
fn non_unicode_values_stay_visible_in_os_reads_and_hidden_in_text_reads() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    const TEXT: &str = "RIGHTKIT_ENV_REG_LIST_TEXT";
    const RAW: &str = "RIGHTKIT_ENV_REG_LIST_RAW";
    let raw = non_unicode_value();

    let _g_text = EnvGuard::set(TEXT, "utf8-value");
    let _g_raw = EnvGuard::set(RAW, &raw);

    assert_eq!(var(RAW), None);
    assert!(matches!(
        var_result(RAW),
        Err(std::env::VarError::NotUnicode(_))
    ));
    assert_eq!(non_empty(RAW), None);
    assert!(is_set(RAW));
    assert_eq!(var_os(RAW), Some(raw.clone()));

    let text_list = vars();
    assert!(text_list.contains(&(TEXT.to_string(), "utf8-value".to_string())));
    assert!(text_list.iter().all(|(k, _)| k.as_str() != RAW));

    let os_list = vars_os();
    assert!(
        os_list
            .iter()
            .any(|(k, v)| k.as_os_str() == OsStr::new(RAW) && *v == raw)
    );
}
