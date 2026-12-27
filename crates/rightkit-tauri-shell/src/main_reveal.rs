//! When to show the main window: once its page says it is ready, or after a fallback wait. Also
//! whether onboarding opens instead, until the user puts it off.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use tauri::{AppHandle, Runtime, Wry};

use crate::shell_window::shell_window;
use crate::windows::WindowSpec;

/// What the host supplies to open its first window.
pub struct FirstWindow {
    pub main_label: &'static str,
    /// Whether this launch shows no window.
    pub hidden: fn() -> bool,
    /// Restore the saved placement of a window, and show and activate it when the flag says so.
    /// `false` when there was none.
    pub restore: fn(&AppHandle<Wry>, &str, bool) -> Result<bool, String>,
    /// Whether first-run setup is still to do. A state that cannot be read counts as pending.
    pub setup_pending: fn(&AppHandle<Wry>) -> bool,
    pub setup_window: fn() -> WindowSpec,
    /// The host's log.
    pub report: fn(&AppHandle<Wry>, FirstWindowEvent),
}

impl FirstWindow {
    /// The window to show once setup finishes: the main one, none on a launch that shows no window.
    #[must_use]
    pub fn reveal_after_setup(&self) -> Option<&'static str> {
        window_after_setup((self.hidden)(), self.main_label)
    }
}

fn window_after_setup(hidden: bool, main_label: &'static str) -> Option<&'static str> {
    (!hidden).then_some(main_label)
}

/// What happened to the first window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirstWindowEvent {
    /// The first reveal of the main window and its cause, see [`MainReveal::first_reveal`].
    MainRevealed(&'static str),
    SetupOpened,
    /// The setup window could not be opened; the main window is shown instead.
    SetupFailed,
    /// The setup window was closed with setup still pending.
    SetupDeferred,
}

#[cfg(feature = "logs")]
impl FirstWindowEvent {
    /// The log level, event name and fields that record this outcome. `main` and `setup` are the
    /// host's two window labels.
    pub fn log_entry(
        self,
        main: &'static str,
        setup: &'static str,
    ) -> (
        rightkit_logs::Level,
        &'static str,
        Vec<(&'static str, &'static str)>,
    ) {
        use rightkit_logs::Level;
        match self {
            Self::MainRevealed(reason) => (
                Level::Info,
                "window_created",
                vec![("window", main), ("reason", reason)],
            ),
            Self::SetupOpened => (Level::Info, "window_created", vec![("window", setup)]),
            Self::SetupFailed => (
                Level::Error,
                "window_create_failed",
                vec![("window", setup), ("code", "build_failed")],
            ),
            Self::SetupDeferred => (
                Level::Info,
                "onboarding_outcome",
                vec![("outcome", "deferred")],
            ),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum FirstSurface {
    HiddenMain,
    Setup,
    Main,
}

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
            if let Some(window) = shell_window(app, label).filter(|window| {
                crate::lifecycle::may_change_state(app, window.is_visible().unwrap_or(false))
            }) {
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
        reveal: impl Fn(&AppHandle<R>) + Send + 'static,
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

    fn first_surface(&self, hidden: bool, setup_pending: impl FnOnce() -> bool) -> FirstSurface {
        if hidden {
            FirstSurface::HiddenMain
        } else if self.opens_onboarding(setup_pending()) {
            FirstSurface::Setup
        } else {
            FirstSurface::Main
        }
    }

    /// Open the first window: a hidden launch only restores the main window's placement; pending
    /// setup opens in place of the main window, which is revealed after all when that fails, so the
    /// app is never left without a window; otherwise the main window is revealed once its page is
    /// ready, or after `wait`.
    pub fn open_first(
        &'static self,
        app: &AppHandle<Wry>,
        host: &'static FirstWindow,
        wait: impl Future<Output = ()> + Send + 'static,
    ) {
        match self.first_surface((host.hidden)(), || (host.setup_pending)(app)) {
            FirstSurface::HiddenMain => {
                if let Err(error) = (host.restore)(app, host.main_label, false) {
                    eprintln!("[window-state] restore failed: {error}");
                }
            }
            FirstSurface::Main => {
                self.request(app, wait, move |app| self.reveal_restored(app, host));
            }
            FirstSurface::Setup => {
                let spec = (host.setup_window)();
                match crate::windows::open_in_place_of(app, host.main_label, &spec) {
                    Ok(true) => (host.report)(app, FirstWindowEvent::SetupOpened),
                    Ok(false) => {}
                    Err(error) => {
                        eprintln!("[window] {} failed to open: {error}", spec.label);
                        (host.report)(app, FirstWindowEvent::SetupFailed);
                        self.reveal_restored(app, host);
                    }
                }
            }
        }
    }

    /// The page of the window `window_label` reports that it is ready: reveal the main window if
    /// its reveal was waiting for this.
    pub fn shell_ready(&self, app: &AppHandle<Wry>, window_label: &str, host: &FirstWindow) {
        if self.page_ready(window_label, host.main_label, (host.hidden)()) {
            self.reveal_restored(app, host);
        }
    }

    /// Restore the main window's placement and [`present`](Self::present) it.
    pub fn reveal_restored(&self, app: &AppHandle<Wry>, host: &FirstWindow) {
        let restored = (host.restore)(app, host.main_label, true);
        self.present(app, host.main_label, restored, |reason| {
            (host.report)(app, FirstWindowEvent::MainRevealed(reason));
        });
    }

    /// The setup window is closing. With setup still pending it is put off for this run and the main
    /// window takes its place, unless the launch is hidden.
    pub fn setup_closing(&self, app: &AppHandle<Wry>, host: &FirstWindow) {
        if !(host.setup_pending)(app) {
            return;
        }
        self.defer_setup();
        (host.report)(app, FirstWindowEvent::SetupDeferred);
        if !(host.hidden)() {
            self.reveal_restored(app, host);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_launch_wins_over_setup_and_deferred_setup_opens_main() {
        let reveal = MainReveal::new();
        assert_eq!(
            reveal.first_surface(true, || panic!("a hidden launch does not read setup")),
            FirstSurface::HiddenMain
        );
        assert_eq!(reveal.first_surface(false, || true), FirstSurface::Setup);
        assert_eq!(reveal.first_surface(false, || false), FirstSurface::Main);

        reveal.defer_setup();
        assert_eq!(reveal.first_surface(false, || true), FirstSurface::Main);
        reveal.resume_setup();
        assert_eq!(reveal.first_surface(false, || true), FirstSurface::Setup);
    }

    #[cfg(feature = "logs")]
    #[test]
    fn each_first_window_outcome_has_its_log_entry() {
        use rightkit_logs::Level;
        assert_eq!(
            FirstWindowEvent::MainRevealed("fallback").log_entry("main", "setup"),
            (
                Level::Info,
                "window_created",
                vec![("window", "main"), ("reason", "fallback")]
            )
        );
        assert_eq!(
            FirstWindowEvent::SetupOpened.log_entry("main", "setup"),
            (Level::Info, "window_created", vec![("window", "setup")])
        );
        assert_eq!(
            FirstWindowEvent::SetupFailed.log_entry("main", "setup"),
            (
                Level::Error,
                "window_create_failed",
                vec![("window", "setup"), ("code", "build_failed")]
            )
        );
        assert_eq!(
            FirstWindowEvent::SetupDeferred.log_entry("main", "setup"),
            (
                Level::Info,
                "onboarding_outcome",
                vec![("outcome", "deferred")]
            )
        );
    }
    #[test]
    fn a_ready_page_reveals_only_a_waiting_main_window_of_a_shown_launch() {
        let reveal = MainReveal::new();
        assert!(!reveal.page_ready("main", "main", false));
        reveal.wanted.store(true, SeqCst);
        assert!(!reveal.page_ready("setup", "main", false));
        assert!(!reveal.page_ready("main", "main", true));
        assert!(reveal.page_ready("main", "main", false));
    }

    #[test]
    fn setup_finishes_into_the_main_window_unless_the_launch_is_hidden() {
        assert_eq!(window_after_setup(false, "main"), Some("main"));
        assert_eq!(window_after_setup(true, "main"), None);
    }
}
