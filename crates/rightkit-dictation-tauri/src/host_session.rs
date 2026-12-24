//! What a dictation host leaves alone in a test session and in a hidden one: the speech models, the
//! engine, and every hook on the person's input.

#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::shell::Shell;

/// The kind of session this process runs in. The default is the person's own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostSession {
    /// A test session: no model is touched, no engine boots and no shortcut is registered.
    pub test: bool,
    /// No window is on screen: nothing takes the person's input.
    pub hidden: bool,
}

#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
fn start_in_order(
    session: HostSession,
    observe_focus: impl FnOnce(),
    input_hooks: impl FnOnce(),
    voice: impl FnOnce(),
) {
    if session.test {
        return;
    }
    if !session.hidden {
        observe_focus();
        input_hooks();
    }
    voice();
}

impl HostSession {
    /// Whether shortcuts and hooks on the person's input may be installed.
    pub fn takes_global_input(self) -> bool {
        !self.test && !self.hidden
    }

    /// Roll back a model activation the last run left half done, before any engine is resolved.
    #[cfg(not(target_os = "macos"))]
    pub fn recover_interrupted_activation(self) {
        if !self.test {
            rightkit_dictation_models::retired_model_cleanup::recover_interrupted_windows_tdt_activation();
        }
    }

    /// [`crate::engine_events::ensure_engine_runtime_booted`], except in a test session.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn boot_engine(self, shell: impl FnOnce() -> Shell, source: &str) {
        if !self.test {
            crate::engine_events::ensure_engine_runtime_booted(&shell(), source);
        }
    }

    /// The voice start of a launch: nothing in a test session. Otherwise the focus observer and
    /// the host's `input_hooks` unless the session is hidden, then the engine on its own thread.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn start_voice(
        self,
        shell: impl FnOnce() -> Shell,
        app_version: &'static str,
        input_hooks: impl FnOnce(),
    ) {
        start_in_order(
            self,
            rightkit_automation::desktop::start_focus_observer,
            input_hooks,
            || crate::engine_events::spawn_voice_start(shell(), app_version),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn started(test: bool, hidden: bool) -> Vec<&'static str> {
        let order = RefCell::new(Vec::new());
        start_in_order(
            HostSession { test, hidden },
            || order.borrow_mut().push("observer"),
            || order.borrow_mut().push("hooks"),
            || order.borrow_mut().push("voice"),
        );
        order.into_inner()
    }

    #[test]
    fn a_launch_observes_focus_then_hooks_input_then_starts_the_engine() {
        assert_eq!(started(false, false), ["observer", "hooks", "voice"]);
        assert_eq!(started(false, true), ["voice"]);
        assert!(started(true, false).is_empty() && started(true, true).is_empty());
    }

    #[test]
    fn only_the_person_s_own_session_takes_global_input() {
        assert!(HostSession::default().takes_global_input());
        for (test, hidden) in [(true, false), (false, true), (true, true)] {
            assert!(!HostSession { test, hidden }.takes_global_input());
        }
    }
}
