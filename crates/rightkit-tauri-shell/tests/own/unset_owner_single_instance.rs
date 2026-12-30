//! A host that installs single instance only and never calls `set_owner_reveal`: a session a tester
//! drives still counts as hidden. Its own binary, because the fact is process-wide.

use rightkit_tauri_shell::{lifecycle, Shell};

#[test]
fn a_tester_session_with_single_instance_only_is_hidden() {
    std::env::remove_var("RIGHTKIT_QA_HIDDEN");
    assert!(!lifecycle::qa_hidden() && !lifecycle::qa_background());

    drop(
        Shell::builder("rk-unset-instance")
            .owner_session(true)
            .build()
            .single_instance_plugin(|_, _, _| {}),
    );
    assert!(lifecycle::qa_hidden() && lifecycle::qa_background());
}
