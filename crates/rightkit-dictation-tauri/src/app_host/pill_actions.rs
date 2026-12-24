//! What the buttons of a dictation pill do, once for every native view. The application names how
//! to reach its window, its shell, its Hub route and its settings; drawing and the mapping from its
//! own button ids stay with it.

use std::time::Duration;

use rightkit_dictation_core::settings::screenshot_destination_patch;
use rightkit_dictation_pill::controls::Control;
use rightkit_dictation_pill::host_glue::{
    copy_last_outcome, dispatch_route, open_route_on_main, outcome_of, CopyLastEvents, RouteDone,
    RouteLog,
};
use rightkit_dictation_pill::ActionOutcome;
use tauri::{AppHandle, Runtime};

use crate::dictation_control as control;
use crate::runtime::CancelSource;
use crate::shell::Shell;

const APP_NOT_READY: &str = "app handle not ready";
const NO_LAST_DELIVERY: &str = "no last delivery";
const ROUTE_WAIT: Duration = Duration::from_secs(3);

/// The application's side of the pill's actions.
pub struct PillActions<R: Runtime> {
    /// The running app, `None` before it is ready.
    pub app: fn() -> Option<AppHandle<R>>,
    pub shell: fn(&AppHandle<R>) -> Shell,
    /// Show a Hub route. Called on the main thread.
    pub open_route: fn(&AppHandle<R>, &str) -> Result<(), String>,
    pub apply_settings_patch: fn(serde_json::Value) -> Result<(), String>,
    pub log: fn(&str, &str),
}

fn accepted(result: Option<Result<(), String>>) -> bool {
    result.is_none_or(|result| result.is_ok())
}

/// What one press of a pill button asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PillPress {
    OpenRoute(&'static str),
    Start,
    CopyLast,
    Cancel,
    Stop { send_enter: bool },
    ScreenshotDestination(&'static str),
}

impl PillPress {
    /// The press `control` asks for; `None` for a control the pill handles itself. `window` and
    /// `history` are the application's route names.
    pub fn for_control(
        control: Control,
        window: &'static str,
        history: &'static str,
    ) -> Option<PillPress> {
        Some(match control {
            Control::Window | Control::CardWindow => PillPress::OpenRoute(window),
            Control::CardHistory => PillPress::OpenRoute(history),
            Control::Start => PillPress::Start,
            Control::CopyLast { .. } => PillPress::CopyLast,
            Control::Cancel => PillPress::Cancel,
            Control::Stop => PillPress::Stop { send_enter: false },
            Control::Send => PillPress::Stop { send_enter: true },
            Control::ScreenshotClipboard => PillPress::ScreenshotDestination("clipboard"),
            Control::ScreenshotDisk => PillPress::ScreenshotDestination("disk"),
            Control::Close
            | Control::CopyShown
            | Control::ToggleAlternate
            | Control::CopyRow(_)
            | Control::Inert => return None,
        })
    }
}

/// The application's log event names for [`PillActions::press`].
#[derive(Clone, Copy, Debug)]
pub struct PillPressEvents {
    pub start_error: &'static str,
    /// Event and detail written before a cancel runs.
    pub cancel_requested: (&'static str, &'static str),
    pub cancel_error: &'static str,
    pub stop_error: &'static str,
    pub screenshot_error: &'static str,
    pub copy_error: &'static str,
    pub copy_result: &'static str,
    pub route_event: &'static str,
    pub route_action: &'static str,
}

impl<R: Runtime> PillActions<R> {
    fn with_shell(
        &self,
        run: impl FnOnce(&Shell) -> Result<(), String>,
    ) -> Option<Result<(), String>> {
        (self.app)().map(|app| run(&(self.shell)(&app)))
    }

    /// Start a recording. `None` when the app is not ready (also for the stop and cancel actions).
    pub fn start(&self) -> Option<Result<(), String>> {
        self.with_shell(|shell| control::start_dictation_inner(shell).map(|_| ()))
    }

    /// Stop the recording as a hotkey would.
    pub fn stop(&self) -> Option<Result<(), String>> {
        self.with_shell(|shell| control::stop_dictation_inner(shell.as_ref()).map(|_| ()))
    }

    /// Stop from the pill's own button; `send_enter` also presses Enter.
    pub fn stop_from_pill(&self, send_enter: bool) -> Option<Result<(), String>> {
        self.with_shell(|shell| {
            control::stop_dictation_from_pill_inner(shell.as_ref(), send_enter).map(|_| ())
        })
    }

    pub fn stop_and_send(&self) -> Option<Result<(), String>> {
        self.with_shell(|shell| control::stop_dictation_and_send_inner(shell.as_ref()).map(|_| ()))
    }

    pub fn cancel(&self) -> Option<Result<(), String>> {
        self.with_shell(|shell| {
            control::cancel_dictation_inner(shell.as_ref(), CancelSource::PillCancelButton)
                .map(|_| ())
        })
    }

    /// Reset a terminal error. True when there is no app yet: there is nothing to retry.
    pub fn recover_terminal_error(&self, generation: Option<u64>) -> bool {
        self.with_shell(|shell| {
            control::recover_terminal_error_inner(shell.as_ref(), generation).map(|_| ())
        })
        .is_none_or(|result| result.is_ok())
    }

    pub fn copy_text(&self, text: String) -> bool {
        control::copy_text_to_clipboard_inner(text).is_ok()
    }

    /// [`Self::copy_text`], logging `event` (`outcome=failed`) when it did not copy.
    pub fn copy_text_or_log(&self, text: String, event: &str) -> bool {
        let copied = self.copy_text(text);
        if !copied {
            (self.log)(event, "outcome=failed");
        }
        copied
    }

    /// [`Self::start`] for a view that takes yes or no: with no app there is nothing to fail (also
    /// for the stop and cancel forms).
    pub fn start_for_view(&self) -> bool {
        accepted(self.start())
    }

    pub fn stop_for_view(&self) -> bool {
        accepted(self.stop())
    }

    pub fn stop_and_send_for_view(&self) -> bool {
        accepted(self.stop_and_send())
    }

    pub fn cancel_for_view(&self) -> bool {
        accepted(self.cancel())
    }

    /// [`Self::press`] for what a control of the application's own view asks for; `Failed` for no
    /// control or one the pill handles itself.
    pub fn press_control(
        &self,
        events: &PillPressEvents,
        control: Option<Control>,
        window: &'static str,
        history: &'static str,
    ) -> ActionOutcome {
        control
            .and_then(|control| PillPress::for_control(control, window, history))
            .map_or(ActionOutcome::Failed, |press| self.press(events, press))
    }

    /// Run the application's open-the-clip-card command without waiting, logging `error_event`
    /// (`outcome=failed`) when it fails. Nothing runs before the app is ready.
    pub fn open_clip_later<F>(
        &self,
        open: impl FnOnce(AppHandle<R>) -> F,
        error_event: &'static str,
    ) where
        F: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let Some(app) = (self.app)() else {
            return;
        };
        let opening = open(app);
        let log = self.log;
        tauri::async_runtime::spawn(async move {
            if opening.await.is_err() {
                log(error_event, "outcome=failed");
            }
        });
    }

    pub fn set_screenshot_destination(&self, destination: &str) -> Result<(), String> {
        (self.apply_settings_patch)(screenshot_destination_patch(destination))
    }

    /// Copy the last transcript for a view that reads the outcome itself.
    #[cfg(target_os = "macos")]
    pub fn copy_last_for_view(&self) -> ActionOutcome {
        match control::copy_last_transcript_from_pill() {
            control::CopyLastOutcome::Copied => ActionOutcome::Done,
            control::CopyLastOutcome::Empty => ActionOutcome::Empty,
            control::CopyLastOutcome::Failed => ActionOutcome::Failed,
        }
    }

    /// Open a route without waiting; `done` is told whether it opened.
    pub fn open_route_later(
        &self,
        dispatch_error: &'static str,
        route: &'static str,
        done: RouteDone,
    ) {
        let app = (self.app)();
        let run_app = app.clone();
        let open_route = self.open_route;
        dispatch_route(
            self.log,
            dispatch_error,
            |job| match run_app {
                Some(app) => app
                    .run_on_main_thread(job)
                    .map_err(|error| error.to_string()),
                None => Err("app handle not installed".to_string()),
            },
            move || app.is_some_and(|app| open_route(&app, route).is_ok()),
            done,
        );
    }

    /// Open a route and wait for the answer.
    fn open_route_waiting(&self, events: &PillPressEvents, route: &'static str) -> ActionOutcome {
        let Some(app) = (self.app)() else {
            return ActionOutcome::Failed;
        };
        let run_app = app.clone();
        let open_route = self.open_route;
        open_route_on_main(
            self.log,
            RouteLog {
                event: events.route_event,
                action: events.route_action,
            },
            route,
            ROUTE_WAIT,
            move |task| run_app.run_on_main_thread(task).is_ok(),
            move || open_route(&app, route).is_ok(),
        )
    }

    /// Carry out a button press and report it, for a view drawn by the application.
    pub fn press(&self, events: &PillPressEvents, press: PillPress) -> ActionOutcome {
        let not_ready = || Err(APP_NOT_READY.to_string());
        match press {
            PillPress::OpenRoute(route) => self.open_route_waiting(events, route),
            PillPress::Start => outcome_of(
                self.log,
                events.start_error,
                self.start().unwrap_or_else(not_ready),
            ),
            PillPress::CopyLast => copy_last_outcome(
                self.log,
                CopyLastEvents {
                    error: events.copy_error,
                    result: events.copy_result,
                },
                control::copy_last_delivery(),
                NO_LAST_DELIVERY,
            ),
            PillPress::Cancel => {
                (self.log)(events.cancel_requested.0, events.cancel_requested.1);
                outcome_of(
                    self.log,
                    events.cancel_error,
                    self.cancel().unwrap_or_else(not_ready),
                )
            }
            PillPress::Stop { send_enter } => outcome_of(
                self.log,
                events.stop_error,
                self.stop_from_pill(send_enter).unwrap_or_else(not_ready),
            ),
            PillPress::ScreenshotDestination(destination) => outcome_of(
                self.log,
                events.screenshot_error,
                self.set_screenshot_destination(destination),
            ),
        }
    }
}

#[cfg(all(test, feature = "tray"))]
mod tests {
    use std::sync::Mutex;

    use super::*;

    static LOGGED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    static PATCHES: Mutex<Vec<serde_json::Value>> = Mutex::new(Vec::new());

    const EVENTS: PillPressEvents = PillPressEvents {
        start_error: "start_error",
        cancel_requested: ("cancel_candidate", "phase=clicked"),
        cancel_error: "cancel_error",
        stop_error: "stop_error",
        screenshot_error: "screenshot_error",
        copy_error: "copy_error",
        copy_result: "copy_result",
        route_event: "route",
        route_action: "open_hub",
    };

    fn actions() -> PillActions<tauri::Wry> {
        PillActions {
            app: || None,
            shell: |_| unreachable!("there is no app"),
            open_route: |_, _| unreachable!("there is no app"),
            apply_settings_patch: |patch| {
                PATCHES.lock().unwrap().push(patch);
                Ok(())
            },
            log: |event, detail| {
                LOGGED
                    .lock()
                    .unwrap()
                    .push((event.to_string(), detail.to_string()));
            },
        }
    }

    #[test]
    fn without_an_app_nothing_runs_and_a_press_fails() {
        let actions = actions();
        assert!(actions.start().is_none());
        assert!(actions.cancel().is_none());
        assert!(actions.recover_terminal_error(None));
        assert_eq!(
            actions.press(&EVENTS, PillPress::OpenRoute("home")),
            ActionOutcome::Failed
        );
        assert_eq!(
            actions.press(&EVENTS, PillPress::Cancel),
            ActionOutcome::Failed
        );
        let logged = LOGGED.lock().unwrap().clone();
        let cancel: Vec<&str> = logged
            .iter()
            .filter(|(event, _)| event.starts_with("cancel"))
            .map(|(event, _)| event.as_str())
            .collect();
        assert_eq!(cancel, ["cancel_candidate", "cancel_error"]);
    }

    #[test]
    fn a_screenshot_choice_saves_the_shared_patch() {
        assert_eq!(
            actions().press(&EVENTS, PillPress::ScreenshotDestination("disk")),
            ActionOutcome::Done
        );
        assert_eq!(
            PATCHES.lock().unwrap().last(),
            Some(&screenshot_destination_patch("disk"))
        );
    }
}
