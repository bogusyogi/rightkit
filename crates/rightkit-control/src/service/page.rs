//! The page an order acts on, with the window that holds it.
use std::ops::Deref;
use tauri::webview::PlatformWebview;
use tauri::{Manager, Runtime, Webview, WebviewWindow, Window};

/// Orders about the window (size, place, state) go to the window; the rest go to the page.
pub struct Page<R: Runtime> {
    window: Window<R>,
    webview: Webview<R>,
}

impl<R: Runtime> Page<R> {
    /// The page the window `label` was made with. Tauri stops listing a window as a webview window
    /// once it holds a second page; with the feature `multiwebview` it is still found then.
    pub fn find<M: Manager<R>>(app: &M, label: &str) -> Option<Self> {
        if let Some(win) = app.get_webview_window(label) {
            return Some(Self::from(&win));
        }
        #[cfg(feature = "multiwebview")]
        {
            let webview = app.get_webview(label)?;
            let window = webview.window();
            (window.label() == label).then_some(Self { window, webview })
        }
        #[cfg(not(feature = "multiwebview"))]
        None
    }

    pub fn with_webview<F: FnOnce(PlatformWebview) + Send + 'static>(
        &self,
        f: F,
    ) -> tauri::Result<()> {
        self.webview.with_webview(f)
    }
}

impl<R: Runtime> From<&WebviewWindow<R>> for Page<R> {
    fn from(win: &WebviewWindow<R>) -> Self {
        let webview: &Webview<R> = win.as_ref();
        Self {
            window: webview.window(),
            webview: webview.clone(),
        }
    }
}

impl<R: Runtime> Deref for Page<R> {
    type Target = Window<R>;
    fn deref(&self) -> &Window<R> {
        &self.window
    }
}
