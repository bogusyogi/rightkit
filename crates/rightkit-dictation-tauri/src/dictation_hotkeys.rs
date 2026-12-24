//! The dictation shortcut set of a Tauri shell and its registration status (feature `tauri`):
//! toggle with hold-to-release, stop-and-send, an optional second send chord and open-hub,
//! registered once through [`rightkit_hotkeys::tap_hold`] and dispatched into
//! [`crate::hotkey_wiring`].
//!
//! The host supplies every chord, timing, message, renderer event name and window action in a
//! [`DictationHotkeyConfig`] and keeps one [`DictationHotkeys`] in a `static`. A required chord
//! that cannot be registered becomes a conflict (emitted, kept for a late renderer and shown with
//! the hub); the optional send chord only reports its own status.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rightkit_hotkeys::tap_hold::{self, Action, Binding, ChordHost, RunOnMain};
use rightkit_hotkeys::{ConflictState, HotkeyConflict};
use tauri::{AppHandle, Runtime};

use crate::hotkey_wiring as wiring;
use crate::shell::Shell;
use crate::telemetry;

const OPTIONAL_CHORD_WARNING_EVENT: &str = "hotkey_legacy_register_warning";

/// Sends a chord status payload (`None`: no conflict) under an event name.
pub type EmitStatus<R> = fn(&AppHandle<R>, &str, &Option<serde_json::Value>) -> Result<(), String>;

/// What the host configures.
pub struct DictationHotkeyConfig<R: Runtime> {
    pub toggle_chord: &'static str,
    pub send_chord: &'static str,
    /// A second send chord whose registration failure does not fail the set.
    pub optional_send_chord: &'static str,
    pub open_hub_chord: &'static str,
    /// A toggle press held at least this long stops on release.
    pub hold_threshold: Duration,
    pub toggle_guard_ms: u64,
    pub send_guard_ms: u64,
    /// Shown when a required chord is taken.
    pub conflict_message: &'static str,
    /// Shown when the optional send chord is taken.
    pub optional_conflict_message: &'static str,
    /// Renderer event for the required chords' status.
    pub conflict_event: &'static str,
    /// Renderer event for the optional chord's status.
    pub optional_conflict_event: &'static str,
    /// Sends a status payload (`None`: no conflict) to the renderer.
    pub emit: EmitStatus<R>,
    pub shell: fn(&AppHandle<R>) -> Shell,
    pub open_hub: fn(&AppHandle<R>),
}

/// The renderer payload of a conflict: `{"shortcuts":[..],"message":..}`.
pub fn conflict_payload(conflict: &Option<HotkeyConflict>) -> Option<serde_json::Value> {
    conflict.as_ref().map(|conflict| {
        serde_json::json!({ "shortcuts": conflict.shortcuts, "message": conflict.message })
    })
}

/// The one optional-chord report target of the process: the chord sink is a plain function.
static OPTIONAL_CHORD_UNAVAILABLE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

fn chord_event_sink(event: &str, message: &str) {
    telemetry::log_message(event, message);
    if event == OPTIONAL_CHORD_WARNING_EVENT {
        if let Some(report) = OPTIONAL_CHORD_UNAVAILABLE.get() {
            report();
        }
    }
}

/// A taken optional chord leaves the set registered: register again to take the chord.
fn reopen_for_optional_conflict(optional_conflict: &ConflictState) {
    if optional_conflict.snapshot().is_some() {
        wiring::forget_hotkey_registration();
    }
}

pub(crate) fn run_on_main<R: Runtime>(app: &AppHandle<R>) -> RunOnMain {
    let app = app.clone();
    Arc::new(move |job: Box<dyn FnOnce() + Send + 'static>| {
        app.run_on_main_thread(job).map_err(|e| e.to_string())
    })
}

pub struct DictationHotkeys<R: Runtime> {
    config: DictationHotkeyConfig<R>,
    conflict: ConflictState,
    optional_conflict: ConflictState,
    app: OnceLock<AppHandle<R>>,
}

impl<R: Runtime> DictationHotkeys<R> {
    pub const fn new(config: DictationHotkeyConfig<R>) -> Self {
        Self {
            config,
            conflict: ConflictState::new(),
            optional_conflict: ConflictState::new(),
            app: OnceLock::new(),
        }
    }

    /// The current required-chord conflict.
    pub fn conflict(&self) -> Option<HotkeyConflict> {
        self.conflict.snapshot()
    }

    /// The current optional-chord conflict.
    pub fn optional_conflict(&self) -> Option<HotkeyConflict> {
        self.optional_conflict.snapshot()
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
            || (self.config.open_hub)(app),
        );
    }

    fn publish_optional_conflict(&self, unavailable: bool) {
        let Some(app) = self.app.get() else {
            return;
        };
        let conflict = unavailable.then(|| HotkeyConflict {
            shortcuts: vec![self.config.optional_send_chord.to_string()],
            message: self.config.optional_conflict_message.to_string(),
        });
        self.optional_conflict.publish(
            conflict,
            |conflict| {
                if let Err(error) = (self.config.emit)(
                    app,
                    self.config.optional_conflict_event,
                    &conflict_payload(conflict),
                ) {
                    telemetry::log_message("hotkey_legacy_chord_emit_error", &error);
                }
            },
            || {},
        );
    }

    fn bindings(&self, app: &AppHandle<R>) -> Vec<Binding> {
        let config = &self.config;
        let shell = config.shell;
        let open_hub = config.open_hub;
        let toggle_app = app.clone();
        let release_app = app.clone();
        let send_app = app.clone();
        let hub_app = app.clone();
        let on_send: tap_hold::Callback =
            Arc::new(move || wiring::on_send_hotkey(&shell(&send_app)));
        vec![
            Binding {
                label: config.toggle_chord,
                chord: config.toggle_chord,
                optional_warning_event: None,
                action: Action::TapHold {
                    on_tap: Arc::new(move || wiring::on_toggle_hotkey(&shell(&toggle_app))),
                    on_hold_release: Arc::new(move || {
                        wiring::on_ptt_release_hotkey(&shell(&release_app))
                    }),
                    guard_ms: config.toggle_guard_ms,
                    hold_threshold: config.hold_threshold,
                    press_log: Some(("hotkey_toggle", "pressed_immediate_toggle")),
                    release_log: Some(("hotkey_toggle", "released_hold_stop")),
                },
            },
            Binding {
                label: config.send_chord,
                chord: config.send_chord,
                optional_warning_event: None,
                action: Action::Debounced {
                    run: on_send.clone(),
                    guard_ms: config.send_guard_ms,
                },
            },
            Binding {
                label: config.optional_send_chord,
                chord: config.optional_send_chord,
                optional_warning_event: Some(OPTIONAL_CHORD_WARNING_EVENT),
                action: Action::Debounced {
                    run: on_send,
                    guard_ms: config.send_guard_ms,
                },
            },
            Binding {
                label: config.open_hub_chord,
                chord: config.open_hub_chord,
                optional_warning_event: None,
                action: Action::Immediate {
                    run: Arc::new(move || open_hub(&hub_app)),
                    log: Some(("hotkey_open_hub", "pressed")),
                },
            },
        ]
    }

    /// Register the set once ([`wiring::register_hotkeys_if_needed`]) and publish the result.
    pub fn register_if_needed(&'static self, app: &AppHandle<R>) -> Result<(), String> {
        self.app.get_or_init(|| app.clone());
        OPTIONAL_CHORD_UNAVAILABLE
            .get_or_init(|| Box::new(move || self.publish_optional_conflict(true)));
        // Before the clear below, which would hide what has to be retried. A chord that is still
        // taken is reported again by this registration.
        reopen_for_optional_conflict(&self.optional_conflict);
        self.publish_optional_conflict(false);
        wiring::register_hotkeys_if_needed(
            || {
                tap_hold::register(
                    self.bindings(app),
                    ChordHost {
                        event_sink: chord_event_sink,
                        run_on_main: run_on_main(app),
                    },
                )
            },
            |error| {
                let conflict = error.map(|error| {
                    HotkeyConflict::from_registration_error(
                        error,
                        &[
                            self.config.toggle_chord,
                            self.config.send_chord,
                            self.config.open_hub_chord,
                        ],
                        self.config.conflict_message,
                    )
                });
                self.publish_conflict(app, conflict);
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_optional_chord_is_registered_again() {
        let registrations = std::cell::Cell::new(0);
        let attempt = || {
            wiring::register_hotkeys_if_needed(
                || {
                    registrations.set(registrations.get() + 1);
                    Ok(())
                },
                |_| {},
            )
            .unwrap();
        };
        let optional = ConflictState::new();
        attempt();
        reopen_for_optional_conflict(&optional);
        attempt();
        assert_eq!(registrations.get(), 1);

        optional.publish(
            Some(HotkeyConflict {
                shortcuts: vec!["Ctrl+Alt+Space".to_string()],
                message: "taken".to_string(),
            }),
            |_| {},
            || {},
        );
        reopen_for_optional_conflict(&optional);
        attempt();
        assert_eq!(registrations.get(), 2);
    }

    #[test]
    fn conflict_payload_names_shortcuts_and_message() {
        assert_eq!(conflict_payload(&None), None);
        let conflict = Some(HotkeyConflict {
            shortcuts: vec!["Ctrl+Space".to_string()],
            message: "taken".to_string(),
        });
        assert_eq!(
            conflict_payload(&conflict),
            Some(serde_json::json!({ "shortcuts": ["Ctrl+Space"], "message": "taken" }))
        );
    }
}
