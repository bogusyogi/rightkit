use super::*;

#[test]
fn a_hidden_launch_wins_over_setup_and_deferred_setup_opens_main() {
    let reveal = MainReveal::new();
    assert_eq!(
        reveal.first_surface(true, || panic!("a hidden launch does not read setup")),
        FirstSurface::HiddenMain
    );
    assert_eq!(reveal.first_surface(false, || true), FirstSurface::Setup);
    assert_eq!(reveal.first_surface(false, || false), FirstSurface::Main);

    reveal.defer_setup();
    assert_eq!(reveal.first_surface(false, || true), FirstSurface::Main);
    reveal.resume_setup();
    assert_eq!(reveal.first_surface(false, || true), FirstSurface::Setup);
}

#[cfg(feature = "logs")]
#[test]
fn each_first_window_outcome_has_its_log_entry() {
    use rightkit_logs::Level;
    assert_eq!(
        FirstWindowEvent::MainRevealed("fallback").log_entry("main", "setup"),
        (
            Level::Info,
            "window_created",
            vec![("window", "main"), ("reason", "fallback")]
        )
    );
    assert_eq!(
        FirstWindowEvent::SetupOpened.log_entry("main", "setup"),
        (Level::Info, "window_created", vec![("window", "setup")])
    );
    assert_eq!(
        FirstWindowEvent::SetupFailed.log_entry("main", "setup"),
        (
            Level::Error,
            "window_create_failed",
            vec![("window", "setup"), ("code", "build_failed")]
        )
    );
    assert_eq!(
        FirstWindowEvent::SetupDeferred.log_entry("main", "setup"),
        (
            Level::Info,
            "onboarding_outcome",
            vec![("outcome", "deferred")]
        )
    );
}
#[test]
fn a_ready_page_reveals_only_a_waiting_main_window_of_a_shown_launch() {
    let reveal = MainReveal::new();
    assert!(!reveal.page_ready("main", "main", false));
    reveal.wanted.store(true, SeqCst);
    assert!(!reveal.page_ready("setup", "main", false));
    assert!(!reveal.page_ready("main", "main", true));
    assert!(reveal.page_ready("main", "main", false));
}

#[test]
fn setup_finishes_into_the_main_window_unless_the_launch_is_hidden() {
    assert_eq!(window_after_setup(false, "main"), Some("main"));
    assert_eq!(window_after_setup(true, "main"), None);
}
