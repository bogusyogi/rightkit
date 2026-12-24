//! A dictation shortcut set the user can change, with the push-to-talk and middle-click hooks
//! (feature `tauri`, Windows): toggle with hold-to-release, stop-and-send, cancel and open-hub.
//!
//! The stored settings name the chords; [`UserHotkeyConfig`] gives the defaults, the timings, the
//! messages and the window action. A changed chord is registered before it is saved, and the saved
//! set is registered again when either step fails. The application keeps one [`UserHotkeys`] in a
//! `static`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rightkit_app_settings::StoreHandle;
use rightkit_dictation_core::settings::{apply_patch_to, SettingsBlob};
use rightkit_hotkeys::tap_hold::{self, Action, Binding, ChordHost};
use rightkit_hotkeys::windows::mouse_hook::MiddleClickState;
use rightkit_hotkeys::windows::ptt_hook::{KeyboardState, KeyboardTiming};
use rightkit_hotkeys::{ConflictState, HotkeyConflict};
use tauri::{AppHandle, Runtime};

use crate::dictation_control::cancel_dictation_inner;
use crate::dictation_hotkeys::{conflict_payload, run_on_main, EmitStatus};
use crate::host_session::HostSession;
use crate::hotkey_wiring::windows::{install_input_hooks_exact, HookSetup};
use crate::hotkey_wiring::{self as wiring, on_middle_click};
use crate::runtime::CancelSource;
use crate::shell::Shell;
use crate::telemetry;

/// The settings that name a chord of the set; a patch of one is registered before it is saved.
const CHORD_SETTINGS: [&str; 3] = ["hotkey_toggle", "hotkey_cancel", "hotkey_open_hub"];

fn names_chord(patch: &serde_json::Value) -> bool {
    CHORD_SETTINGS.iter().any(|key| patch.get(key).is_some())
}

/// Which sessions may hold the shortcuts, and what a refused one is told.
#[derive(Clone, Copy)]
pub struct ShortcutGate {
    pub session: fn() -> HostSession,
    /// The error of a registration in a test or hidden session.
    pub unavailable: &'static str,
    /// The error of reading the conflict in a hidden session.
    pub inactive: &'static str,
}

impl ShortcutGate {
    fn may_register(&self) -> Result<(), String> {
        if (self.session)().takes_global_input() {
            Ok(())
        } else {
            Err(self.unavailable.to_owned())
        }
    }

    fn may_read_conflict(&self) -> Result<(), String> {
        if (self.session)().hidden {
            Err(self.inactive.to_owned())
        } else {
            Ok(())
        }
    }
}

/// The low-level keyboard hook cancels on this chord itself, so it is not registered.
const HOOK_CANCEL_CHORD: &str = "Ctrl+Esc";

/// What the host configures.
pub struct UserHotkeyConfig<R: Runtime> {
    pub store: fn() -> &'static StoreHandle<SettingsBlob>,
    /// The chord of an action whose setting is empty.
    pub default_toggle: &'static str,
    pub default_cancel: &'static str,
    pub default_open_hub: &'static str,
    /// Not a setting.
    pub send_chord: &'static str,
    /// A toggle press held at least this long stops on release.
    pub hold_threshold: Duration,
    pub toggle_guard_ms: u64,
    pub send_guard_ms: u64,
    pub keyboard: KeyboardTiming,
    /// The re-injection signature of a middle click.
    pub injected_tag: usize,
    /// Name of the thread that installs the hooks.
    pub install_thread: &'static str,
    /// What the application calls its dictation feature, inside a message.
    pub feature_name: &'static str,
    /// Shown when a chord is taken.
    pub conflict_message: &'static str,
    /// Renderer event for the chords' status.
    pub conflict_event: &'static str,
    pub emit: EmitStatus<R>,
    pub shell: fn(&AppHandle<R>) -> Shell,
    pub open_hub: fn(&AppHandle<R>),
}

pub struct UserHotkeys<R: Runtime> {
    config: UserHotkeyConfig<R>,
    registration: Mutex<()>,
    recording: AtomicBool,
    conflict: ConflictState,
    keyboard: KeyboardState,
    mouse: MiddleClickState,
    gate: Option<ShortcutGate>,
}

/// Whether the keyboard hook does the cancel, when the set `[toggle, send, cancel, open hub]` is
/// usable: every chord parses, has a modifier and is used once.
fn validate(shortcuts: [&str; 4], feature_name: &str) -> Result<bool, String> {
    let mut used = std::collections::HashSet::new();
    for key in shortcuts {
        let chord = rightkit_hotkeys::parse_chord(key).map_err(|e| e.to_string())?;
        if chord.modifiers.is_empty() {
            return Err(format!("{key} needs a modifier"));
        }
        if !used.insert(chord) {
            return Err(format!(
                "{key} is already assigned to another {feature_name} action"
            ));
        }
    }
    Ok(rightkit_hotkeys::parse_chord(shortcuts[2])
        == rightkit_hotkeys::parse_chord(HOOK_CANCEL_CHORD))
}

impl<R: Runtime> UserHotkeys<R> {
    pub const fn new(config: UserHotkeyConfig<R>) -> Self {
        let keyboard = KeyboardState::new(telemetry::log_message, config.keyboard);
        let mouse = MiddleClickState::new(config.injected_tag);
        Self {
            config,
            registration: Mutex::new(()),
            recording: AtomicBool::new(false),
            conflict: ConflictState::new(),
            keyboard,
            mouse,
            gate: None,
        }
    }

    /// Hold the shortcuts back from the sessions `gate` names.
    pub const fn gated(mut self, gate: ShortcutGate) -> Self {
        self.gate = Some(gate);
        self
    }

    fn may_register(&self) -> Result<(), String> {
        self.gate.map_or(Ok(()), |gate| gate.may_register())
    }

    /// [`Self::conflict`] for a page: refused in a hidden session, where nothing is registered.
    pub fn readable_conflict(&self) -> Result<Option<serde_json::Value>, String> {
        if let Some(gate) = self.gate {
            gate.may_read_conflict()?;
        }
        Ok(self.conflict())
    }

    /// The renderer payload of the current conflict.
    pub fn conflict(&self) -> Option<serde_json::Value> {
        conflict_payload(&self.conflict.snapshot())
    }

    fn publish_conflict(&self, app: &AppHandle<R>, conflict: Option<HotkeyConflict>) {
        self.conflict.publish(
            conflict,
            |conflict| {
                if let Err(error) =
                    (self.config.emit)(app, self.config.conflict_event, &conflict_payload(conflict))
                {
                    telemetry::log_message("hotkey_conflict_emit_error", &error);
                }
            },
            || {},
        );
    }

    fn shortcuts<'a>(&self, values: &'a SettingsBlob) -> [&'a str; 4] {
        let config = &self.config;
        let chosen = |chord: &'a Option<String>, default| chord.as_deref().unwrap_or(default);
        [
            chosen(&values.hotkey_toggle, config.default_toggle),
            config.send_chord,
            chosen(&values.hotkey_cancel, config.default_cancel),
            chosen(&values.hotkey_open_hub, config.default_open_hub),
        ]
    }

    fn cancel_while_recording(&self, app: &AppHandle<R>) {
        if !self.recording.load(Ordering::Acquire) {
            return;
        }
        if let Err(error) = cancel_dictation_inner(
            (self.config.shell)(app).as_ref(),
            CancelSource::KeyboardCancelHook,
        ) {
            telemetry::log_message("hotkey_cancel_error", &error);
        }
    }

    fn register_shortcuts(
        &'static self,
        app: &AppHandle<R>,
        keys: [&str; 4],
        hook_cancels: bool,
    ) -> Result<(), String> {
        let config = &self.config;
        let [toggle, send, cancel, hub] = keys;
        let bound = |run: fn(&'static Self, &AppHandle<R>)| {
            let app = app.clone();
            Arc::new(move || run(self, &app)) as tap_hold::Callback
        };
        let binding = |chord: &str, action| Binding {
            label: chord.to_owned(),
            chord: chord.to_owned(),
            optional_warning_event: None,
            action,
        };
        let once = |run, guard_ms| Action::Debounced {
            run: bound(run),
            guard_ms,
        };
        let mut bindings = vec![
            binding(
                toggle,
                Action::TapHold {
                    on_tap: bound(|this, app| wiring::on_toggle_hotkey(&(this.config.shell)(app))),
                    on_hold_release: bound(|this, app| {
                        wiring::on_ptt_release_hotkey(&(this.config.shell)(app))
                    }),
                    guard_ms: config.toggle_guard_ms,
                    hold_threshold: config.hold_threshold,
                    press_log: Some(("hotkey_toggle", "pressed_immediate_toggle")),
                    release_log: Some(("hotkey_toggle", "released_hold_stop")),
                },
            ),
            binding(
                send,
                once(
                    |this, app| wiring::on_send_hotkey(&(this.config.shell)(app)),
                    config.send_guard_ms,
                ),
            ),
            binding(
                hub,
                once(
                    |this, app| (this.config.open_hub)(app),
                    config.send_guard_ms,
                ),
            ),
        ];
        if !hook_cancels {
            bindings.push(binding(
                cancel,
                once(
                    |this, app| this.cancel_while_recording(app),
                    config.keyboard.cancel_debounce_ms,
                ),
            ));
        }
        tap_hold::register_owned(
            bindings,
            ChordHost {
                event_sink: telemetry::log_message,
                run_on_main: run_on_main(app),
            },
        )?;
        self.keyboard.set_ctrl_escape_enabled(hook_cancels);
        Ok(())
    }

    fn register_saved(&'static self, app: &AppHandle<R>) -> Result<(), String> {
        let values = (self.config.store)().snapshot();
        let keys = self.shortcuts(&values);
        let result = validate(keys, self.config.feature_name)
            .and_then(|hook_cancels| self.register_shortcuts(app, keys, hook_cancels));
        let conflict = result.as_ref().err().map(|error| {
            HotkeyConflict::from_registration_error(error, &keys, self.config.conflict_message)
        });
        self.publish_conflict(app, conflict);
        result
    }

    /// Register the stored set and publish the result.
    pub fn register(&'static self, app: &AppHandle<R>) -> Result<(), String> {
        self.may_register()?;
        let _guard = self
            .registration
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.register_saved(app)
    }

    /// Register the set `patch` leads to, then save the patch. `expected` is the revision the
    /// caller read; an older one is refused.
    pub fn apply_patch(
        &'static self,
        app: &AppHandle<R>,
        patch: serde_json::Value,
        expected: Option<u64>,
    ) -> Result<(SettingsBlob, u64), String> {
        self.may_register()?;
        let _guard = self
            .registration
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let store = (self.config.store)();
        let (mut next, revision) = store.snapshot_with_revision()?;
        if let Some(expected) = expected.filter(|r| *r != revision) {
            return Err(format!(
                "{}: expected {expected}, current {revision}",
                rightkit_app_settings::REVISION_CONFLICT_PREFIX
            ));
        }
        apply_patch_to(&mut next, &patch)?;
        let keys = self.shortcuts(&next);
        let hook_cancels = validate(keys, self.config.feature_name)?;
        let saved = self
            .register_shortcuts(app, keys, hook_cancels)
            .and_then(|()| store.edit_at(Some(revision), |blob| apply_patch_to(blob, &patch)));
        match saved {
            Ok(saved) => {
                self.publish_conflict(app, None);
                Ok(saved)
            }
            Err(error) => {
                if let Err(restore) = self.register_saved(app) {
                    return Err(format!(
                        "{error}. Could not restore {} shortcuts. {restore}",
                        self.config.feature_name
                    ));
                }
                Err(error)
            }
        }
    }

    /// Save a settings patch. One that names a chord goes through [`Self::apply_patch`], so the
    /// set is registered before it is saved; any other is saved as it is.
    pub fn save_patch(
        &'static self,
        app: &AppHandle<R>,
        patch: serde_json::Value,
        expected: Option<u64>,
    ) -> Result<(SettingsBlob, u64), String> {
        if names_chord(&patch) {
            return self.apply_patch(app, patch, expected);
        }
        (self.config.store)().edit_at(expected, |blob| apply_patch_to(blob, &patch))
    }

    /// Register the stored set, then boot the engine (not in a test session) whether or not that
    /// worked. The registration's result is returned.
    pub fn register_and_boot(
        &'static self,
        app: &AppHandle<R>,
        source: &str,
    ) -> Result<(), String> {
        let registration = self.register(app);
        let session = self
            .gate
            .map_or_else(HostSession::default, |gate| (gate.session)());
        session.boot_engine(|| (self.config.shell)(app), source);
        registration
    }

    pub fn set_ptt_enabled(&self, enabled: bool) {
        self.keyboard.set_ptt_enabled(enabled);
    }

    /// An unknown key name is logged and changes nothing.
    pub fn set_ptt_key(&self, name: &str) {
        match rightkit_hotkeys::parse_ptt_key_name(name) {
            Ok(_) => self.keyboard.set_ptt_key(name),
            Err(reason) => telemetry::log_message("push_to_talk_key_rejected", &reason),
        }
    }

    pub fn set_recording_active(&self, active: bool) {
        self.recording.store(active, Ordering::Release);
        self.keyboard.set_recording_active(active);
    }

    pub fn set_middle_mouse_enabled(&self, enabled: bool) {
        self.mouse.set_enabled(enabled);
    }

    /// Install the input hooks with the stored choices, then register the stored set.
    pub fn start(&'static self, app: &AppHandle<R>) {
        self.keyboard.set_ctrl_escape_enabled(false);
        let shell = (self.config.shell)(app);
        install_input_hooks_exact(
            shell.clone(),
            HookSetup {
                keyboard: &self.keyboard,
                mouse: &self.mouse,
                thread_name: self.config.install_thread,
                event_sink: telemetry::log_message,
            },
        );
        let settings = (self.config.store)().snapshot();
        self.set_ptt_key(&settings.push_to_talk_key_or_default());
        self.set_ptt_enabled(settings.push_to_talk_or_default());

        let on_main = run_on_main(app);
        self.mouse.set_toggle_callback(Arc::new(move || {
            let enabled = (self.config.store)()
                .snapshot()
                .middle_mouse_recording_or_default();
            on_middle_click(&shell, enabled, |job| on_main(job));
        }));
        self.set_middle_mouse_enabled(settings.middle_mouse_recording_or_default());

        if let Err(error) = self.register(app) {
            telemetry::log_message("hotkey_register_error", &error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::test::MockRuntime;

    /// A gated set whose settings cannot be read without failing the test.
    fn unreadable(session: fn() -> HostSession) -> &'static UserHotkeys<MockRuntime> {
        let config = UserHotkeyConfig {
            store: || panic!("a refused session read the settings"),
            default_toggle: "Ctrl+Shift+V",
            default_cancel: "Ctrl+Esc",
            default_open_hub: "Ctrl+,",
            send_chord: "Ctrl+Alt+V",
            hold_threshold: Duration::from_millis(1),
            toggle_guard_ms: 0,
            send_guard_ms: 0,
            keyboard: KeyboardTiming {
                arm_delay_ms: 0,
                cancel_debounce_ms: 0,
            },
            injected_tag: 1,
            install_thread: "hooks",
            feature_name: "Speech",
            conflict_message: "taken",
            conflict_event: "conflict",
            emit: |_, _, _| Ok(()),
            shell: |_| panic!("a refused session asked for the shell"),
            open_hub: |_| {},
        };
        Box::leak(Box::new(UserHotkeys::new(config).gated(ShortcutGate {
            session,
            unavailable: "unavailable",
            inactive: "inactive",
        })))
    }

    #[test]
    fn a_refused_session_reaches_neither_registration_nor_the_settings() {
        let app = tauri::test::mock_app();
        let test: fn() -> HostSession = || HostSession {
            test: true,
            hidden: false,
        };
        let hidden: fn() -> HostSession = || HostSession {
            test: false,
            hidden: true,
        };
        for session in [test, hidden] {
            let hotkeys = unreadable(session);
            assert_eq!(
                hotkeys.register(app.handle()),
                Err("unavailable".to_string())
            );
            let patch = serde_json::json!({ "hotkey_toggle": "Ctrl+K" });
            assert_eq!(
                hotkeys.apply_patch(app.handle(), patch, None).err(),
                Some("unavailable".to_string())
            );
        }
    }

    #[test]
    fn a_test_or_hidden_session_registers_nothing() {
        let gate = |session: fn() -> HostSession| ShortcutGate {
            session,
            unavailable: "unavailable",
            inactive: "inactive",
        };
        let own = gate(HostSession::default);
        assert_eq!(own.may_register(), Ok(()));
        assert_eq!(own.may_read_conflict(), Ok(()));
        let test = gate(|| HostSession {
            test: true,
            hidden: false,
        });
        assert_eq!(test.may_register(), Err("unavailable".to_string()));
        assert_eq!(test.may_read_conflict(), Ok(()));
        let hidden = gate(|| HostSession {
            test: false,
            hidden: true,
        });
        assert_eq!(hidden.may_register(), Err("unavailable".to_string()));
        assert_eq!(hidden.may_read_conflict(), Err("inactive".to_string()));
    }

    #[test]
    fn only_a_patch_of_a_chord_goes_through_registration() {
        for key in CHORD_SETTINGS {
            assert!(names_chord(&serde_json::json!({ key: "Ctrl+K" })));
        }
        assert!(!names_chord(&serde_json::json!({ "push_to_talk": true })));
        assert!(!names_chord(&serde_json::json!("hotkey_toggle")));
    }

    #[test]
    fn a_set_needs_modifiers_and_one_action_per_chord() {
        assert_eq!(
            validate(
                ["Ctrl+Shift+V", "Ctrl+Alt+V", "Ctrl+Esc", "Ctrl+,"],
                "Speech"
            ),
            Ok(true)
        );
        assert_eq!(
            validate(["Ctrl+Shift+V", "Ctrl+Alt+V", "Ctrl+K", "Ctrl+,"], "Speech"),
            Ok(false)
        );
        assert_eq!(
            validate(["F9", "Ctrl+Alt+V", "Ctrl+K", "Ctrl+,"], "Speech"),
            Err("F9 needs a modifier".to_string())
        );
        assert_eq!(
            validate(["Ctrl+K", "Ctrl+Alt+V", "Ctrl+K", "Ctrl+,"], "Speech"),
            Err("Ctrl+K is already assigned to another Speech action".to_string())
        );
    }
}
