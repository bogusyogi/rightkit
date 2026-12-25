//! The window behind a label, also when it holds a second webview.
//!
//! Tauri has no `WebviewWindow` for such a window: `get_webview_window` finds nothing and a command
//! argument of that type is refused. What only changes the window goes through here. Only
//! `tauri/unstable` can add a second webview, and the `multiwebview` feature (part of
//! `host-services`) turns on the lookup that still finds the window.

use tauri::{AppHandle, Manager, Runtime, WebviewWindow, Window, Wry};

pub(crate) fn shell_window<R: Runtime>(app: &AppHandle<R>, label: &str) -> Option<Window<R>> {
    #[cfg(feature = "multiwebview")]
    {
        app.get_window(label)
    }
    #[cfg(not(feature = "multiwebview"))]
    {
        app.get_webview_window(label)
            .map(|window| window.as_ref().window())
    }
}

/// Either kind of handle to a shell window.
pub(crate) trait ShellWindow {
    fn as_window(&self) -> Window<Wry>;
}

impl ShellWindow for Window<Wry> {
    fn as_window(&self) -> Window<Wry> {
        self.clone()
    }
}

impl ShellWindow for WebviewWindow<Wry> {
    fn as_window(&self) -> Window<Wry> {
        self.as_ref().window()
    }
}

impl<T: ShellWindow> ShellWindow for &T {
    fn as_window(&self) -> Window<Wry> {
        (**self).as_window()
    }
}

/// A handle that can queue work on the main thread.
#[cfg(target_os = "macos")]
pub(crate) trait MainThread: Manager<Wry> + Clone + Send + 'static {
    fn on_main(&self, work: impl FnOnce() + Send + 'static) -> tauri::Result<()>;
}

#[cfg(target_os = "macos")]
impl MainThread for Window<Wry> {
    fn on_main(&self, work: impl FnOnce() + Send + 'static) -> tauri::Result<()> {
        self.run_on_main_thread(work)
    }
}

#[cfg(target_os = "macos")]
impl MainThread for WebviewWindow<Wry> {
    fn on_main(&self, work: impl FnOnce() + Send + 'static) -> tauri::Result<()> {
        self.run_on_main_thread(work)
    }
}

#[cfg(all(test, feature = "multiwebview"))]
mod tests {
    use super::*;
    use tauri::{LogicalPosition, LogicalSize, WebviewBuilder, WebviewWindowBuilder};

    #[test]
    fn a_window_with_a_second_webview_is_still_found() {
        let app = tauri::test::mock_app();
        let handle = app.handle();
        WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        handle
            .get_window("main")
            .unwrap()
            .add_child(
                WebviewBuilder::new("page", Default::default()),
                LogicalPosition::new(0.0, 0.0),
                LogicalSize::new(10.0, 10.0),
            )
            .unwrap();

        assert!(handle.get_webview_window("main").is_none());
        assert_eq!(shell_window(handle, "main").unwrap().label(), "main");
        assert!(shell_window(handle, "gone").is_none());
    }
}
