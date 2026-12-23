//! Its own test binary: the guard is a process-wide environment variable.

/// Passive: `native_available` never shows a prompt.
#[test]
fn an_unattended_run_is_never_offered_verification() {
    std::env::set_var("RIGHTKIT_NO_KEYCHAIN", "1");
    let refused = rightkit_app_lock::native_available().unwrap_err();
    assert!(refused.contains("RIGHTKIT_NO_KEYCHAIN"), "{refused}");
}
