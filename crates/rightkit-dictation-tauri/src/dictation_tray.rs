//! The dictation tray of a Tauri shell (feature `tray`): the icon that follows the dictation state,
//! the "microphone is blocked" alert (Windows), what each menu action does and what a left click
//! does. The presentation mechanism is [`rightkit_tauri_shell::tray_state`].
//!
//! The host keeps one [`DictationTray`] in a `static` with its icon files, tooltips and the menu ids
//! it maps to [`TrayAction`]s, supplies the menu rows (labels and order) and its window, update and
//! quit actions in [`TrayHandlers`].

use rightkit_dictation_core::state::AppState;
use rightkit_tauri_shell::tray::{install_with_options, TrayHandle, TrayMenuCallback, TrayOptions};
use rightkit_tauri_shell::tray_state as shell_tray;
use rightkit_tauri_shell::{LeftClick, MenuEntry, TraySpec};
use tauri::{AppHandle, Runtime, Wry};

use crate::dictation_control::toggle_dictation_inner;
use crate::host::host;
use crate::shell::Shell;
use crate::state_decisions::{tray_look, tray_state_name, TrayLook};
use crate::telemetry;

/// What a tray menu row does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrayAction {
    ToggleDictation,
    OpenHub,
    OpenMicrophoneSettings,
    CheckForUpdates,
    Help,
    Quit,
}

/// The host's own actions behind the tray.
pub struct TrayHandlers {
    pub shell: fn(&AppHandle<Wry>) -> Shell,
    pub open_hub: fn(&AppHandle<Wry>),
    /// Open the hub from a left click on the tray icon.
    pub open_hub_from_click: fn(&AppHandle<Wry>),
    pub check_for_updates: fn(AppHandle<Wry>),
    pub quit: fn(&AppHandle<Wry>),
}

pub struct DictationTray {
    tray_id: &'static str,
    tooltip: &'static str,
    icons: fn() -> shell_tray::IconSet,
    menu_actions: &'static [(&'static str, TrayAction)],
    microphone_alert: shell_tray::TrayAlert,
}

impl DictationTray {
    pub const fn new(
        tray_id: &'static str,
        tooltip: &'static str,
        microphone_blocked_tooltip: &'static str,
        icons: fn() -> shell_tray::IconSet,
        menu_actions: &'static [(&'static str, TrayAction)],
    ) -> Self {
        Self {
            tray_id,
            tooltip,
            icons,
            menu_actions,
            microphone_alert: shell_tray::TrayAlert::new(
                "microphone_blocked_state",
                tooltip,
                microphone_blocked_tooltip,
            ),
        }
    }

    /// The action of the menu row `id`.
    pub fn action_for(&self, id: &str) -> Option<TrayAction> {
        self.menu_actions
            .iter()
            .find(|(row, _)| *row == id)
            .map(|(_, action)| *action)
    }

    /// Show the icon for `state` and, on Windows, raise or clear the microphone alert.
    pub fn update<R: Runtime>(&self, app: &AppHandle<R>, state: &AppState) {
        #[cfg(target_os = "windows")]
        {
            use crate::state_decisions::{microphone_alert, AlertSignal};
            let signal = match microphone_alert(state) {
                AlertSignal::Raise => shell_tray::TrayAlertSignal::Raise,
                AlertSignal::Clear => shell_tray::TrayAlertSignal::Clear,
                AlertSignal::Keep => shell_tray::TrayAlertSignal::Keep,
            };
            self.microphone_alert
                .apply(app, self.tray_id, signal, telemetry::log_message);
        }
        shell_tray::set_state_icon(
            app,
            self.tray_id,
            &(self.icons)(),
            tray_state_name(tray_look(state)),
            telemetry::log_message,
        );
    }

    /// A dictation start failed with `message`: raise the alert when it says microphone access was
    /// denied (Windows).
    pub fn note_start_error<R: Runtime>(&self, app: &AppHandle<R>, message: &str) {
        #[cfg(target_os = "windows")]
        if crate::dictation_error::is_microphone_access_denied_error(message) {
            self.microphone_alert
                .set(app, self.tray_id, true, telemetry::log_message);
        }
        #[cfg(not(target_os = "windows"))]
        let _ = (app, message);
    }

    fn open_microphone_settings() {
        if let Err(err) = rightkit_tauri_shell::os_settings::open_pane(
            rightkit_tauri_shell::os_settings::SettingsPane::Microphone,
        ) {
            telemetry::log_message("tray_open_mic_settings_error", &err.to_string());
        }
    }

    /// Carry out `action`.
    pub fn run(&self, app: &AppHandle<Wry>, action: TrayAction, handlers: &TrayHandlers) {
        match action {
            TrayAction::ToggleDictation => {
                if !host().onboarding_surfaces_enabled() {
                    telemetry::log_message("tray_toggle_ignored", "onboarding_incomplete");
                    return;
                }
                // A start waits for live audio, and its pill events need this (the main) thread.
                let shell = (handlers.shell)(app);
                let spawned = std::thread::Builder::new()
                    .name("tray-toggle".into())
                    .spawn(move || {
                        if let Err(err) = toggle_dictation_inner(&shell) {
                            telemetry::log_message("tray_toggle_error", &err);
                        }
                    });
                if let Err(err) = spawned {
                    telemetry::log_message("tray_toggle_error", &err.to_string());
                }
            }
            TrayAction::OpenHub => (handlers.open_hub)(app),
            TrayAction::OpenMicrophoneSettings => {
                telemetry::log_message("tray_open_mic_settings", "source=tray_menu");
                Self::open_microphone_settings();
            }
            TrayAction::CheckForUpdates => {
                telemetry::log_message("tray_check_for_updates", "source=tray");
                (handlers.check_for_updates)(app.clone());
            }
            TrayAction::Help => {
                telemetry::log_message("tray_help_opened", "open_hub");
                (handlers.open_hub)(app);
            }
            TrayAction::Quit => (handlers.quit)(app),
        }
    }

    /// Install the tray with the host's menu rows. Its left click is delivered to
    /// [`Self::listen_clicks`].
    pub fn install(
        &'static self,
        app: &AppHandle<Wry>,
        main_label: &str,
        items: Vec<MenuEntry>,
        handlers: &'static TrayHandlers,
    ) -> Result<TrayHandle, String> {
        let armed = tray_state_name(TrayLook::Armed);
        let icon_png = (self.icons)().read(app, armed, telemetry::log_message);
        if icon_png.is_none() {
            telemetry::log_message(
                "tray_icon_missing",
                "no tray icon found for state=armed at install",
            );
        }
        let spec = TraySpec {
            tooltip: self.tooltip.into(),
            icon_png,
            template: false,
            items,
            left_click: LeftClick::Emit,
            ..TraySpec::default()
        };
        let on_menu: TrayMenuCallback = std::sync::Arc::new(move |app, id| {
            if let Some(action) = self.action_for(id) {
                self.run(app, action, handlers);
            }
        });
        install_with_options(
            app,
            &spec,
            main_label,
            TrayOptions::custom_only(self.tray_id),
            Some(on_menu),
        )
    }

    /// Left click: microphone settings while the alert is on, otherwise the hub.
    pub fn listen_clicks(&'static self, app: &AppHandle<Wry>, handlers: &'static TrayHandlers) {
        shell_tray::listen_clicks(app, self.tray_id, move |handle| {
            if self.microphone_alert.is_active() {
                telemetry::log_message("tray_left_click", "action=open_mic_settings");
                Self::open_microphone_settings();
                return;
            }
            telemetry::log_message("tray_left_click", "action=open_hub");
            (handlers.open_hub_from_click)(handle);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icons() -> shell_tray::IconSet {
        shell_tray::IconSet {
            subdir: "icons".to_string(),
            file_pattern_macos: "{state}.png".to_string(),
            file_pattern_other: "{state}.ico".to_string(),
        }
    }

    #[test]
    fn menu_ids_resolve_to_their_configured_action() {
        static TRAY: DictationTray = DictationTray::new(
            "tray",
            "App",
            "blocked",
            icons,
            &[
                ("toggle", TrayAction::ToggleDictation),
                ("quit", TrayAction::Quit),
            ],
        );
        assert_eq!(TRAY.action_for("quit"), Some(TrayAction::Quit));
        assert_eq!(TRAY.action_for("toggle"), Some(TrayAction::ToggleDictation));
        assert_eq!(TRAY.action_for("other"), None);
    }
}
