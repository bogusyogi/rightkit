//! The order of turning global shortcuts on during and after onboarding. The host owns the flag,
//! the platform hooks and the registration; [`crate::onboarding_gates`] owns the refusals.

use std::sync::atomic::{AtomicBool, Ordering};

fn note_activation(active: bool, log: fn(&str, &str)) {
    if !active {
        log(
            "macos_fn_hotkey_activate_failed",
            "activation returned false",
        );
    }
}

/// Register the hotkeys once onboarding finishes. A refused `gate` runs nothing. Otherwise: the
/// onboarding test flag is cleared, `prepare` (hooks and splash), `register`, `boot` (engine),
/// `activate` (shortcut hook; `false` is logged). The registration result is returned after the
/// later steps ran, whatever it was.
pub fn register_after_onboarding(
    gate: Result<(), String>,
    test_active: &AtomicBool,
    prepare: impl FnOnce(),
    register: impl FnOnce() -> Result<(), String>,
    boot: impl FnOnce(),
    activate: impl FnOnce() -> bool,
    log: fn(&str, &str),
) -> Result<(), String> {
    gate?;
    test_active.store(false, Ordering::SeqCst);
    prepare();
    let registration = register();
    boot();
    note_activation(activate(), log);
    registration
}

/// Switch the onboarding shortcut test on or off. `apply_hook(active, preview_only)` runs before
/// the log line; registration and activation run only when switching on, and a failed
/// registration skips activation.
pub fn set_shortcut_test(
    test_active: &AtomicBool,
    active: bool,
    preview_only: bool,
    apply_hook: impl FnOnce(bool, bool),
    register: impl FnOnce() -> Result<(), String>,
    activate: impl FnOnce() -> bool,
    log: fn(&str, &str),
) -> Result<(), String> {
    test_active.store(active, Ordering::SeqCst);
    apply_hook(active, preview_only);
    log(
        "onboarding_dictation_test_hotkeys",
        &format!(
            "{} preview_only={preview_only}",
            if active { "enabled" } else { "disabled" }
        ),
    );
    if active {
        register()?;
        note_activation(activate(), log);
    }
    Ok(())
}

/// After the shortcut hook was activated on request: switch the onboarding dictation test on when
/// [`crate::onboarding_gates::enable_onboarding_dictation_test`] says so.
pub fn arm_dictation_test(
    test_active: &AtomicBool,
    shortcuts_active: bool,
    onboarding_complete: bool,
    log: fn(&str, &str),
) {
    if crate::onboarding_gates::enable_onboarding_dictation_test(
        shortcuts_active,
        onboarding_complete,
    ) {
        test_active.store(true, Ordering::SeqCst);
        log("onboarding_dictation_test_hotkeys", "enabled");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn quiet(_: &str, _: &str) {}

    #[test]
    fn refused_gate_runs_nothing_and_a_failed_registration_still_boots() {
        let flag = AtomicBool::new(true);
        let steps = RefCell::new(Vec::new());
        let step = |name| steps.borrow_mut().push(name);
        let run = |gate| {
            register_after_onboarding(
                gate,
                &flag,
                || step("prepare"),
                || {
                    step("register");
                    Err("conflict".into())
                },
                || step("boot"),
                || {
                    step("activate");
                    true
                },
                quiet,
            )
        };
        assert_eq!(run(Err("gated".into())), Err("gated".into()));
        assert!(steps.borrow().is_empty() && flag.load(Ordering::SeqCst));
        assert_eq!(run(Ok(())), Err("conflict".into()));
        assert_eq!(*steps.borrow(), ["prepare", "register", "boot", "activate"]);
        assert!(!flag.load(Ordering::SeqCst));
    }

    #[test]
    fn switching_the_test_off_registers_nothing() {
        let flag = AtomicBool::new(true);
        let result = set_shortcut_test(
            &flag,
            false,
            false,
            |_, _| {},
            || Err("must not register".into()),
            || false,
            quiet,
        );
        assert_eq!(result, Ok(()));
        assert!(!flag.load(Ordering::SeqCst));
    }
}
