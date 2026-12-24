//! A host that never calls `set_owner_reveal`: the person's own session is untouched, and a session
//! a tester drives counts as hidden. Its own binary, because both facts are process-wide.

use rightkit_tauri_shell::{lifecycle, Shell};

#[test]
fn a_tester_session_without_an_owner_reveal_is_hidden() {
    let plugin = |owner| {
        Shell::builder("rk-unset-reveal")
            .owner_session(owner)
            .build()
            .plugin()
    };
    std::env::remove_var("RIGHTKIT_QA_HIDDEN");
    drop(plugin(false));
    assert!(!lifecycle::qa_hidden() && !lifecycle::qa_background());

    std::env::set_var("RIGHTKIT_QA_HIDDEN", "1");
    assert!(lifecycle::qa_hidden() && lifecycle::qa_background());
    std::env::remove_var("RIGHTKIT_QA_HIDDEN");
    assert!(!lifecycle::qa_hidden() && !lifecycle::qa_background());

    drop(plugin(true));
    assert!(lifecycle::qa_hidden() && lifecycle::qa_background());
    #[cfg(feature = "companion")]
    assert_eq!(
        rightkit_tauri_shell::owned_view::live_window_unless_hidden(|| panic!("live")),
        None
    );

    lifecycle::set_owner_reveal(|| (false, false));
    assert!(
        !lifecycle::qa_hidden() && !lifecycle::qa_background(),
        "the host's own answer wins"
    );
}
