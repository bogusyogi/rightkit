//! Opening an application's main window on a section: a pending first run takes its place; else the
//! window is opened or told the section, then revealed and, on macOS, put in the Dock and focused.

use crate::shell_window::shell_window;
use tauri::{AppHandle, Manager, Wry};

use crate::carry_on::CarryOn;
use crate::first_run::FirstRun;
use crate::pending_route::PendingRoute;

/// Keep it in a `static`. The application manages a [`PendingRoute`].
pub struct MainWindow {
    pub label: &'static str,
    pub first_run: &'static FirstRun,
    /// Opens the window.
    pub create: fn(&AppHandle<Wry>) -> Result<(), String>,
    /// The renderer event that switches an open window to a section.
    pub section_event: &'static str,
    pub carry_on: CarryOn,
    pub open_failed: fn(&str),
    /// Gives the application its Dock icon (macOS).
    pub show_in_dock: fn(&AppHandle<Wry>),
}

/// An intercepted open does nothing else; a window that could not be opened is not revealed.
fn in_order(
    intercepted: impl FnOnce() -> bool,
    open: impl FnOnce() -> Result<(), String>,
    reveal: impl FnOnce(),
) -> Result<(), String> {
    if intercepted() {
        return Ok(());
    }
    open()?;
    reveal();
    Ok(())
}

impl MainWindow {
    /// From any thread.
    pub fn open(&'static self, app: &AppHandle<Wry>, section: Option<String>) {
        let handle = app.clone();
        let started = crate::windows::where_windows_are_built(app, move || {
            let route = section.clone();
            let opened = in_order(
                || self.first_run.intercept(&handle, &section),
                || {
                    handle.state::<PendingRoute>().open(
                        shell_window(&handle, self.label).is_some(),
                        route,
                        || (self.create)(&handle),
                        |section| self.carry_on.emit(&handle, self.section_event, section),
                    )
                },
                || {
                    let shown = handle.clone();
                    self.carry_on
                        .on_main_thread(&handle, move || self.reveal(&shown));
                },
            );
            if let Err(error) = opened {
                (self.open_failed)(&error);
            }
        });
        if let Err(error) = started {
            (self.open_failed)(&error);
        }
    }

    fn reveal(&self, app: &AppHandle<Wry>) {
        crate::windows::reveal(app, Some(self.label));
        #[cfg(target_os = "macos")]
        {
            (self.show_in_dock)(app);
            if let Some(window) = app.get_webview_window(self.label) {
                self.carry_on.focus_unless_hidden(&window);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn steps(intercepted: bool, opens: bool) -> (Vec<&'static str>, Result<(), String>) {
        let order = RefCell::new(Vec::new());
        let done = in_order(
            || {
                order.borrow_mut().push("first run");
                intercepted
            },
            || {
                order.borrow_mut().push("open");
                opens.then_some(()).ok_or_else(|| "no window".to_string())
            },
            || order.borrow_mut().push("reveal"),
        );
        (order.into_inner(), done)
    }

    #[test]
    fn the_first_run_is_asked_then_the_window_opened_and_revealed() {
        assert_eq!(steps(true, true), (vec!["first run"], Ok(())));
        assert_eq!(
            steps(false, true),
            (vec!["first run", "open", "reveal"], Ok(()))
        );
        assert_eq!(
            steps(false, false),
            (vec!["first run", "open"], Err("no window".to_string()))
        );
    }
}
