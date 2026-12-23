//! The macOS menu bar helper of a dictation app: what each verified menu action and Shortcuts
//! intent does. The application gives its identities, its window actions and its shell.

use std::sync::OnceLock;

use rightkit_tauri_shell::menubar_helper::{self, Config, MenubarHelper, Sender, ShortcutIntent};
use rightkit_tauri_shell::shortcut_routing::{
    dispatch_on_main, route_intent, IntentEvents, IntentHost,
};
use tauri::{AppHandle, Wry};

use crate::dictation_control as control;
use crate::runtime::CancelSource;
use crate::shell::Shell;
use crate::state_decisions::{tray_look, tray_state_name};
use crate::telemetry::log_message;

/// The identities of one application's menu helper and Shortcuts extension.
#[derive(Clone, Copy)]
pub struct MenubarIdentity {
    pub state_channel: &'static str,
    pub helper_relative_path: &'static str,
    pub parent_pid_env: &'static str,
    pub action_socket_name: &'static str,
    pub team_id: &'static str,
    pub menu_identifiers: &'static [&'static str],
    /// `heartbeat`, `helper_ready`, `toggle_recording`, `open_hub`, `help`, `quit`,
    /// `check_for_updates`.
    pub menu_actions: &'static [&'static str],
    pub intent_identifiers: &'static [&'static str],
    /// `start`, `stop`, `toggle`, `cancel`, `open_history`.
    pub intent_actions: &'static [&'static str],
}

/// What the application does for the helper.
#[derive(Clone, Copy)]
pub struct MenubarActions {
    pub shell: fn(&AppHandle<Wry>) -> Shell,
    pub surfaces_enabled: fn() -> bool,
    pub toggle_dictation: fn(&AppHandle<Wry>),
    pub open_hub: fn(&AppHandle<Wry>),
    pub open_history: fn(&AppHandle<Wry>) -> Result<(), String>,
    pub quit: fn(&AppHandle<Wry>),
    pub check_for_updates: fn(AppHandle<Wry>),
}

/// Keep one in a `static`.
pub struct DictationMenubar {
    identity: MenubarIdentity,
    actions: MenubarActions,
    helper: OnceLock<MenubarHelper>,
    app: OnceLock<AppHandle<Wry>>,
}

impl DictationMenubar {
    pub const fn new(identity: MenubarIdentity, actions: MenubarActions) -> Self {
        Self {
            identity,
            actions,
            helper: OnceLock::new(),
            app: OnceLock::new(),
        }
    }

    fn build_helper(&'static self) -> Result<MenubarHelper, String> {
        let identity = &self.identity;
        let config = Config::new(
            identity.state_channel,
            identity.helper_relative_path,
            identity.parent_pid_env,
            identity.action_socket_name,
            identity.team_id,
            Sender::new(identity.menu_identifiers, identity.menu_actions),
        )
        .event_sink(log_message);
        MenubarHelper::builder(config, move |action| {
            let Some(app) = self.app.get() else { return };
            dispatch_on_main(
                app,
                action,
                &["heartbeat"],
                "menubar_helper_action_error",
                log_message,
                move |app, action| self.dispatch_action(app, action),
            );
        })
        .accept_intents(
            Sender::new(identity.intent_identifiers, identity.intent_actions),
            move |intent| {
                if let Some(app) = self.app.get() {
                    self.dispatch_intent(app, intent);
                }
            },
        )
        .build()
    }

    fn helper(&'static self) -> Result<&'static MenubarHelper, String> {
        if let Some(helper) = self.helper.get() {
            return Ok(helper);
        }
        let built = self.build_helper()?;
        Ok(self.helper.get_or_init(|| built))
    }

    pub fn start(&'static self) -> Result<(), String> {
        self.helper()?.start()
    }

    pub fn publish_state(&self, state: &str) {
        menubar_helper::publish_state(self.identity.state_channel, state);
    }

    /// Carry out one menu action. Call on the main thread.
    pub fn dispatch_action(&self, app: &AppHandle<Wry>, action: &str) {
        let requested = || log_message("menubar_helper_action", action);
        match action {
            "heartbeat" => {}
            "helper_ready" => match control::get_app_state() {
                Ok(state) => self.publish_state(tray_state_name(tray_look(&state))),
                Err(error) => log_message("menubar_helper_ready_state_error", &error),
            },
            "toggle_recording" => {
                requested();
                (self.actions.toggle_dictation)(app)
            }
            "open_hub" | "help" => {
                requested();
                (self.actions.open_hub)(app)
            }
            "quit" => {
                requested();
                (self.actions.quit)(app)
            }
            "check_for_updates" => {
                requested();
                (self.actions.check_for_updates)(app.clone())
            }
            other => log_message("menubar_helper_action_unknown", other),
        }
    }

    fn dispatch_intent(&self, app: &AppHandle<Wry>, intent: ShortcutIntent) {
        route_intent(
            app,
            &Intents(self.actions),
            &intent.action,
            &intent.id,
            IntentEvents {
                received: "shortcut_intent_received",
                ignored: "shortcut_intent_ignored",
                rejected: "shortcut_intent_rejected",
                error: "shortcut_intent_error",
            },
            log_message,
        );
    }

    /// Remember the app and accept actions and intents.
    pub fn observe_actions(&'static self, app: AppHandle<Wry>) {
        self.app.get_or_init(|| app);
        if let Err(error) = self.helper().and_then(|helper| helper.observe_actions()) {
            log_message("menubar_action_listener_error", &error);
        }
    }
}

#[derive(Clone)]
struct Intents(MenubarActions);

impl IntentHost<Wry> for Intents {
    fn surfaces_enabled(&self) -> bool {
        (self.0.surfaces_enabled)()
    }

    fn start(&self, app: &AppHandle<Wry>) -> Result<(), String> {
        control::start_dictation_inner(&(self.0.shell)(app)).map(|_| ())
    }

    fn stop(&self, app: &AppHandle<Wry>) -> Result<(), String> {
        control::stop_dictation_inner((self.0.shell)(app).as_ref()).map(|_| ())
    }

    fn toggle(&self, app: &AppHandle<Wry>) -> Result<(), String> {
        (self.0.toggle_dictation)(app);
        Ok(())
    }

    fn cancel(&self, app: &AppHandle<Wry>) -> Result<(), String> {
        control::cancel_dictation_inner((self.0.shell)(app).as_ref(), CancelSource::ShortcutIntent)
            .map(|_| ())
    }

    fn open_history(&self, app: &AppHandle<Wry>) -> Result<(), String> {
        (self.0.open_history)(app)
    }
}
