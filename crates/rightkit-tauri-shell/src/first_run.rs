//! A first-run window that stands in for the main window until setup is published as done. The
//! route a caller asked for waits and opens with the main window.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, Wry};

use crate::carry_on::CarryOn;

pub struct FirstRunOptions {
    pub label: &'static str,
    pub title: &'static str,
    /// The app-relative page.
    pub page: &'static str,
    /// Logical width and height, made smaller to fit the primary monitor but not below `min_size`.
    pub size: (f64, f64),
    pub min_size: (f64, f64),
    /// Kept free on the left and right of the monitor.
    pub margin: f64,
    /// Kept free above and below together.
    pub reserved_height: f64,
    pub main_label: &'static str,
    /// Whether setup is published as done; `None` when that cannot be read.
    pub done: fn() -> Option<bool>,
    /// How long [`FirstRun::finish`] waits for `done`, and how often it looks.
    pub deadline: Duration,
    pub poll: Duration,
    /// The error of [`FirstRun::finish`] when setup is still not published as done.
    pub unfinished: &'static str,
    pub carry_on: CarryOn,
    pub create_failed: fn(&tauri::Error),
    /// Runs after the window was revealed.
    pub shown: fn(&AppHandle<Wry>, &WebviewWindow<Wry>),
    pub open_main: fn(&AppHandle<Wry>, Option<String>),
}

/// For [`FirstRunOptions::done`]: whether published state holds `true` at the JSON pointer
/// `flag`; `None` when the state cannot be read or none is published.
pub fn published_done(
    state: Result<Option<serde_json::Value>, String>,
    flag: &str,
) -> Option<bool> {
    Some(state.ok()??.pointer(flag) == Some(&serde_json::Value::Bool(true)))
}

/// Keep it in a `static`.
pub struct FirstRun {
    options: FirstRunOptions,
    route: Mutex<Option<String>>,
    skip: Option<fn() -> bool>,
}

#[derive(Debug, PartialEq)]
struct Placed {
    size: (f64, f64),
    position: (f64, f64),
}

/// `left`, `top`, `width` and `height` of the monitor, in logical pixels: the window is docked to
/// its right edge and centred vertically.
fn place(
    [left, top, width, height]: [f64; 4],
    size: (f64, f64),
    min: (f64, f64),
    margin: f64,
    reserved_height: f64,
) -> Placed {
    let w = size.0.min((width - 2.0 * margin).max(min.0));
    let h = size.1.min((height - reserved_height).max(min.1));
    Placed {
        size: (w, h),
        position: (
            left + width - w - margin,
            top + ((height - h) / 2.0).max(0.0),
        ),
    }
}

impl FirstRun {
    pub const fn new(options: FirstRunOptions) -> Self {
        Self {
            options,
            route: Mutex::new(None),
            skip: None,
        }
    }

    /// While `skip` answers true (a session a tester drives), the first-run window neither stands
    /// in for the main window nor opens.
    pub const fn skip_when(mut self, skip: fn() -> bool) -> Self {
        self.skip = Some(skip);
        self
    }

    fn skipped(&self) -> bool {
        self.skip.is_some_and(|skip| skip())
    }

    fn route(&self) -> MutexGuard<'_, Option<String>> {
        self.route.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn remember(&self, route: Option<String>) {
        if route.is_some() {
            *self.route() = route;
        }
    }

    fn create(&self, app: &AppHandle<Wry>) -> tauri::Result<WebviewWindow<Wry>> {
        let options = &self.options;
        let placed = app.primary_monitor().ok().flatten().map(|monitor| {
            let scale = monitor.scale_factor().max(1.0);
            place(
                [
                    monitor.position().x as f64 / scale,
                    monitor.position().y as f64 / scale,
                    monitor.size().width as f64 / scale,
                    monitor.size().height as f64 / scale,
                ],
                options.size,
                options.min_size,
                options.margin,
                options.reserved_height,
            )
        });
        let (width, height) = placed.as_ref().map_or(options.size, |placed| placed.size);
        let builder =
            crate::windows::builder(app, options.label, WebviewUrl::App(options.page.into()))
                .title(options.title)
                .inner_size(width, height)
                .min_inner_size(options.min_size.0, options.min_size.1)
                .resizable(true);
        match placed {
            Some(placed) => builder.position(placed.position.0, placed.position.1),
            None => builder.center(),
        }
        .build()
    }

    fn show(&'static self, app: &AppHandle<Wry>) {
        let label = self.options.label;
        if app.get_webview_window(label).is_none() {
            if let Err(error) = self.create(app) {
                (self.options.create_failed)(&error);
                return;
            }
        }
        let handle = app.clone();
        self.options.carry_on.on_main_thread(app, move || {
            crate::windows::reveal(&handle, Some(label));
            if let Some(window) = handle.get_webview_window(label) {
                (self.options.shown)(&handle, &window);
            }
        });
    }

    /// Shows the first-run window in place of the main window while setup is not done, and keeps
    /// `route` for later. `false` when the main window may open. Call on the main thread, but on
    /// Windows never on it: this may build a window.
    pub fn intercept(&'static self, app: &AppHandle<Wry>, route: &Option<String>) -> bool {
        if self.skipped()
            || (app.get_webview_window(self.options.label).is_none()
                && (self.options.done)() != Some(false))
        {
            return false;
        }
        self.remember(route.clone());
        self.show(app);
        true
    }

    /// Goes back to the first-run window and destroys the main one.
    pub fn open(&'static self, app: &AppHandle<Wry>, route: Option<String>) -> Result<(), String> {
        if self.skipped() {
            return Ok(());
        }
        self.remember(route);
        let handle = app.clone();
        crate::windows::where_windows_are_built(app, move || {
            self.show(&handle);
            if let Some(window) = handle.get_webview_window(self.options.main_label) {
                self.options.carry_on.destroy(&window);
            }
        })
    }

    /// Once setup is published as done, swaps the first-run window for the main one.
    pub async fn finish(&'static self, app: AppHandle<Wry>) -> Result<(), String> {
        let done = tauri::async_runtime::spawn_blocking(move || {
            rightkit_wait::named("setup to be published as done")
                .poll_until(
                    Instant::now() + self.options.deadline,
                    self.options.poll,
                    || ((self.options.done)() == Some(true)).then_some(()),
                )
                .is_some()
        })
        .await
        .map_err(|e| e.to_string())?;
        if !done {
            return Err(self.options.unfinished.to_string());
        }
        let route = self.route().take();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            if let Some(window) = handle.get_webview_window(self.options.label) {
                self.options.carry_on.destroy(&window);
            }
            (self.options.open_main)(&handle, route);
        })
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_setup_is_done_only_when_the_flag_is_true() {
        let at = |value| published_done(Ok(Some(value)), "/settings/done");
        assert_eq!(
            at(serde_json::json!({ "settings": { "done": true } })),
            Some(true)
        );
        assert_eq!(
            at(serde_json::json!({ "settings": { "done": "true" } })),
            Some(false)
        );
        assert_eq!(at(serde_json::json!({})), Some(false));
        assert_eq!(published_done(Ok(None), "/settings/done"), None);
        assert_eq!(published_done(Err("unread".into()), "/settings/done"), None);
    }

    #[test]
    fn a_first_run_is_skipped_only_while_the_host_says_so() {
        const OPTIONS: FirstRunOptions = FirstRunOptions {
            label: "welcome",
            title: "",
            page: "",
            size: (1.0, 1.0),
            min_size: (1.0, 1.0),
            margin: 0.0,
            reserved_height: 0.0,
            main_label: "main",
            done: || Some(false),
            deadline: Duration::from_secs(1),
            poll: Duration::from_millis(1),
            unfinished: "",
            carry_on: CarryOn(|_, _| {}),
            create_failed: |_| {},
            shown: |_, _| {},
            open_main: |_, _| {},
        };
        assert!(!FirstRun::new(OPTIONS).skipped());
        assert!(!FirstRun::new(OPTIONS).skip_when(|| false).skipped());
        assert!(FirstRun::new(OPTIONS).skip_when(|| true).skipped());
    }

    #[test]
    fn a_window_docks_right_and_shrinks_only_to_its_minimum() {
        let fit = |monitor| place(monitor, (780.0, 660.0), (640.0, 520.0), 24.0, 80.0);
        assert_eq!(
            fit([0.0, 0.0, 1920.0, 1080.0]),
            Placed {
                size: (780.0, 660.0),
                position: (1116.0, 210.0)
            }
        );
        assert_eq!(
            fit([100.0, 50.0, 600.0, 500.0]),
            Placed {
                size: (640.0, 520.0),
                position: (36.0, 50.0)
            }
        );
    }
}
