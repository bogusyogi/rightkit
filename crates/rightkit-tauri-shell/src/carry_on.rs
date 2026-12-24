//! Tauri calls whose failure is reported and changes nothing else.

use std::fmt::Display;

use tauri::{AppHandle, Emitter, Runtime, WebviewWindow};

/// The callback hears which call failed: `event.emit`, `run_on_main_thread`, `window.focus` or
/// `window.destroy`.
#[derive(Clone, Copy)]
pub struct CarryOn(pub fn(&str, &dyn Display));

impl CarryOn {
    fn report<T, E: Display>(self, call: &str, result: Result<T, E>) {
        if let Err(error) = result {
            (self.0)(call, &error);
        }
    }

    pub fn emit<R: Runtime, S: serde::Serialize + Clone>(
        self,
        app: &AppHandle<R>,
        event: &str,
        payload: S,
    ) {
        self.report("event.emit", app.emit(event, payload));
    }

    pub fn on_main_thread<R: Runtime>(
        self,
        app: &AppHandle<R>,
        work: impl FnOnce() + Send + 'static,
    ) {
        self.report("run_on_main_thread", app.run_on_main_thread(work));
    }

    pub fn focus<R: Runtime>(self, window: &WebviewWindow<R>) {
        self.report("window.focus", window.set_focus());
    }

    /// [`CarryOn::focus`], except in a hidden session, which takes no focus from the person.
    pub fn focus_unless_hidden<R: Runtime>(self, window: &WebviewWindow<R>) {
        if !crate::lifecycle::qa_hidden() {
            self.focus(window);
        }
    }

    pub fn destroy<R: Runtime>(self, window: &WebviewWindow<R>) {
        self.report("window.destroy", window.destroy());
    }
}
