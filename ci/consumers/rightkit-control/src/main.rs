//! Exact registry consumer of the public control facade. A process with no
//! launch admission cannot open an owner session.
fn main() {
    // Never read or consume a token supplied by the caller.
    std::env::remove_var("RIGHTKIT_QA_CONTROL_TOKEN_FILE");
    assert!(rightkit_control::owner_session().is_none());
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        assert!(rightkit_control::admit_dev_entry().is_err());
        assert!(rightkit_control::owner_session().is_none());
    }
    println!("rightkit-control registry consumer: no-session refusal verified");
}
