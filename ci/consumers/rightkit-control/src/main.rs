//! Exact registry consumer of the public control facade. A process with no
//! launch admission cannot open an owner session.

use rightkit_control::{admit_dev_entry, owner_session};
fn main() {
    // Never read or consume a token supplied by the caller.
    std::env::remove_var("RIGHTKIT_QA_CONTROL_TOKEN_FILE");
    assert!(owner_session().is_none());
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        assert!(admit_dev_entry().is_err());
        assert!(owner_session().is_none());
    }
    println!("rightkit-control registry consumer: no-session refusal verified");
}
