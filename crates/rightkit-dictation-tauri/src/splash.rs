//! Launch-splash stall detection and recovery (issue #117 / M-29).
//!
//! The splash stays blocking until the engine is ready; it never reveals an unready app. When
//! preparation looks dead the splash offers Retry, Quit and Copy/Reveal diagnostics. Progress is a
//! monotonic stamp bumped by the prewarm thread; a recorded failure is surfaced at once.
//!
//! The stall window is the application's value: `is_stalled` takes it as an argument, and the
//! splash's window and its labels stay in the application. Retry and Quit are the shell's relaunch
//! and exit ([`crate::shell::DictationShell`]).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

#[cfg(feature = "tauri")]
use crate::dictation_control as control;
use crate::shell::Shell;
use crate::telemetry;

static LAST_PROGRESS_MS: AtomicU64 = AtomicU64::new(0);
static PREP_FAILED: AtomicBool = AtomicBool::new(false);

fn now_ms() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    // Reserve zero for "no progress" while using a monotonic clock.
    (EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis()
        .min((u64::MAX - 1) as u128) as u64)
        + 1
}

/// Record that preparation advanced (a stage finished).
pub fn note_progress() {
    LAST_PROGRESS_MS.store(now_ms(), Ordering::Relaxed);
}

/// Record that preparation failed; the splash offers recovery at once.
pub fn note_failure() {
    PREP_FAILED.store(true, Ordering::Relaxed);
}

/// The splash's view of preparation, as the renderer reads it.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SplashStatus {
    pub failed: bool,
    /// Milliseconds since the last recorded progress; None before the first.
    pub since_progress_ms: Option<u64>,
}

/// The splash's current status.
pub fn status() -> SplashStatus {
    let last = LAST_PROGRESS_MS.load(Ordering::Relaxed);
    SplashStatus {
        failed: PREP_FAILED.load(Ordering::Relaxed),
        since_progress_ms: (last != 0).then(|| now_ms().saturating_sub(last)),
    }
}

/// The single stall rule for a native splash: failed, or no progress for `stall_secs` since
/// launch. `waited_secs` is how long the splash has been up.
pub fn is_stalled(stall_secs: u64, waited_secs: u64) -> bool {
    if PREP_FAILED.load(Ordering::Relaxed) {
        return true;
    }
    let last = LAST_PROGRESS_MS.load(Ordering::Relaxed);
    let idle = if last == 0 {
        waited_secs
    } else {
        now_ms().saturating_sub(last) / 1000
    };
    waited_secs >= stall_secs && idle >= stall_secs
}

/// Retry: relaunch the whole application, which re-runs preparation from scratch. Goes through the
/// shell's helper relaunch, so the new process starts while this one still holds the single-instance
/// guard. When the helper cannot start, this is an error and the application stays open: the caller
/// tells the user. A direct restart would quit first and could end with nothing open.
pub fn retry(shell: &Shell) -> Result<(), String> {
    telemetry::log_message("splash_stall_action", "action=retry");
    shell
        .relaunch_helper("splash_retry")
        .inspect_err(|err| telemetry::log_message("splash_retry_helper_failed", err))
}

/// Quit the application from the splash.
pub fn quit(shell: &Shell) {
    telemetry::log_message("splash_stall_action", "action=quit");
    shell.exit_app(0);
}

/// A button of a stalled native splash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplashButton {
    Retry,
    Quit,
    CopyDiagnostics,
    RevealDiagnostics,
}

impl SplashButton {
    /// The card's buttons, left to right.
    pub const ALL: [SplashButton; 4] = [
        SplashButton::Retry,
        SplashButton::Quit,
        SplashButton::CopyDiagnostics,
        SplashButton::RevealDiagnostics,
    ];

    /// The id of the button's hit region on a natively painted card.
    pub fn region(self) -> u32 {
        self as u32 + 1
    }

    pub fn from_region(id: u32) -> Option<SplashButton> {
        SplashButton::ALL.into_iter().find(|b| b.region() == id)
    }
}

/// The application's words for the splash card: what it says once a press worked, and the advice
/// when Retry could not relaunch.
#[derive(Clone, Copy, Debug)]
pub struct SplashNotes {
    pub restarting: &'static str,
    pub restart_failed: &'static str,
    pub copied: &'static str,
    pub revealed: &'static str,
}

/// The work of a press whose outcome the card shows.
pub type SplashWork = Box<dyn FnOnce() -> Result<(), String> + Send>;

/// What the buttons of a stalled native splash do. The splash window, its drawing and its button
/// regions stay with the application.
#[cfg(feature = "tauri")]
pub struct SplashPresses<R: tauri::Runtime> {
    /// The running app, `None` before it is ready.
    pub app: fn() -> Option<tauri::AppHandle<R>>,
    pub shell: fn(&tauri::AppHandle<R>) -> Shell,
    pub read_diagnostics: fn() -> Result<String, String>,
    pub reveal_diagnostics: fn() -> Result<(), String>,
    pub notes: SplashNotes,
}

#[cfg(feature = "tauri")]
impl<R: tauri::Runtime> SplashPresses<R> {
    /// Retry for a splash with no card to write on. `failed` tells the user, and runs only when
    /// the application could not relaunch and is still open.
    pub fn retry_or(&self, failed: impl FnOnce(&tauri::AppHandle<R>)) {
        if let Some(app) = (self.app)() {
            if retry(&(self.shell)(&app)).is_err() {
                failed(&app);
            }
        }
    }

    /// Read the diagnostics report and copy it. Whether it reached the clipboard.
    pub fn copied_diagnostics(&self) -> bool {
        (self.read_diagnostics)()
            .and_then(control::copy_text_to_clipboard_inner)
            .is_ok()
    }

    /// Reveal the diagnostics report. Whether it worked.
    pub fn revealed_diagnostics(&self) -> bool {
        (self.reveal_diagnostics)().is_ok()
    }

    /// Run `button`. `note` runs the work off the calling thread and writes the given words, or
    /// the failure, on the card. Quit runs on the main thread and writes nothing;
    /// `not_scheduled` is called when it could not be scheduled.
    pub fn press(
        &self,
        button: SplashButton,
        note: impl FnOnce(&'static str, SplashWork),
        not_scheduled: impl FnOnce(),
    ) {
        let (app, shell) = (self.app, self.shell);
        match button {
            SplashButton::Retry => {
                let advice = self.notes.restart_failed;
                note(
                    self.notes.restarting,
                    Box::new(move || {
                        app()
                            .ok_or_else(String::new)
                            .and_then(|app| retry(&shell(&app)))
                            .map_err(|_| advice.to_owned())
                    }),
                );
            }
            SplashButton::Quit => {
                let scheduled = app().is_some_and(|app| {
                    let target = app.clone();
                    app.run_on_main_thread(move || quit(&shell(&target)))
                        .is_ok()
                });
                if !scheduled {
                    not_scheduled();
                }
            }
            SplashButton::CopyDiagnostics => {
                let read = self.read_diagnostics;
                note(
                    self.notes.copied,
                    Box::new(move || read().and_then(control::copy_text_to_clipboard_inner)),
                );
            }
            SplashButton::RevealDiagnostics => {
                note(self.notes.revealed, Box::new(self.reveal_diagnostics));
            }
        }
    }
}
