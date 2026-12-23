//! When to show the main window: once its page says it is ready, or after a fallback wait. Also
//! whether onboarding opens instead, until the user puts it off.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use tauri::{AppHandle, Manager, Runtime, Wry};

/// The reveal state of one main window, kept in a `static`.
#[derive(Default)]
pub struct MainReveal {
    logged: AtomicBool,
    ready: AtomicBool,
    wanted: AtomicBool,
    fallback_armed: AtomicBool,
    setup_deferred: AtomicBool,
}

impl MainReveal {
    pub const fn new() -> Self {
        Self {
            logged: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            wanted: AtomicBool::new(false),
            fallback_armed: AtomicBool::new(false),
            setup_deferred: AtomicBool::new(false),
        }
    }

    /// The `main_label` page is ready and a reveal that was waiting for it is due. A report from
    /// any other window changes nothing; a `hidden` launch never reveals.
    pub fn page_ready(&self, window_label: &str, main_label: &str, hidden: bool) -> bool {
        window_label == main_label && self.renderer_ready() && !hidden
    }

    /// Show the window `label` after its saved placement was restored: report a failed restore,
    /// reveal, pass the cause of the first reveal to `first`, and maximize a window that had no
    /// saved placement.
    pub fn present(
        &self,
        app: &AppHandle<Wry>,
        label: &str,
        restored: Result<bool, String>,
        first: impl FnOnce(&'static str),
    ) {
        let restored = restored.unwrap_or_else(|error| {
            eprintln!("[window-state] restore failed: {error}");
            false
        });
        crate::windows::reveal(app, Some(label));
        if let Some(reason) = self.first_reveal() {
            first(reason);
        }
        if !restored {
            if let Some(window) = app.get_webview_window(label) {
                if let Err(error) = window.maximize() {
                    eprintln!("[window] maximize failed and was ignored: {error:?}");
                }
            }
        }
    }

    /// The page is ready. True when a reveal was already asked for and is due now.
    pub fn renderer_ready(&self) -> bool {
        self.ready.store(true, SeqCst);
        self.wanted.load(SeqCst)
    }

    /// Reveal now when the page is ready; otherwise arm one fallback that reveals after `wait`
    /// unless the window was revealed in the meantime.
    pub fn request<R: Runtime>(
        &'static self,
        app: &AppHandle<R>,
        wait: impl Future<Output = ()> + Send + 'static,
        reveal: fn(&AppHandle<R>),
    ) {
        self.wanted.store(true, SeqCst);
        if self.ready.load(SeqCst) {
            reveal(app);
            return;
        }
        if !self.fallback_armed.swap(true, SeqCst) {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                wait.await;
                if !self.logged.load(SeqCst) {
                    reveal(&handle);
                }
            });
        }
    }

    /// On the first reveal only, what caused it: `renderer_ready` or `fallback`.
    pub fn first_reveal(&self) -> Option<&'static str> {
        if self.logged.swap(true, SeqCst) {
            return None;
        }
        Some(if self.ready.load(SeqCst) {
            "renderer_ready"
        } else {
            "fallback"
        })
    }

    /// The user put onboarding off for this run.
    pub fn defer_setup(&self) {
        self.setup_deferred.store(true, SeqCst);
    }

    /// Onboarding was asked for again.
    pub fn resume_setup(&self) {
        self.setup_deferred.store(false, SeqCst);
    }

    /// Whether onboarding, not the main window, is the surface to open.
    pub fn opens_onboarding(&self, setup_pending: bool) -> bool {
        setup_pending && !self.setup_deferred.load(SeqCst)
    }
}
