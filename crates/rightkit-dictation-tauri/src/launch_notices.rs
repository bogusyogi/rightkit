//! The launch state and the short notices of an application that has no dictation pill: it tells the
//! user by a notice key when dictation is not ready, failed, or left something to pick up.
//!
//! [`LaunchNotices`] is the [`HostSurface`] of such an application and [`NoticeShell`] its
//! [`DictationShell`]. The application sends the notices and words them.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rightkit_dictation_core::state::AppState;
use serde_json::Value;
use tauri::{AppHandle, Runtime};

use crate::app_host::standard::HostSurface;
use crate::shell::{DictationShell, PillCue, Shell, ShellEvent};
use crate::shell_events::{emit_shell_event, ShellEventNames};
use crate::telemetry;

/// The application's key of each notice.
#[derive(Clone, Copy)]
pub struct NoticeKeys {
    pub failed: &'static str,
    pub getting_ready: &'static str,
    pub clipboard_recovery: &'static str,
    pub cancel_saved: &'static str,
    pub screenshot_taken: &'static str,
}

/// What the application supplies.
#[derive(Clone, Copy)]
pub struct NoticeSpec {
    pub keys: NoticeKeys,
    /// Shows the notice of a key. Must not block.
    pub send: fn(&'static str),
    /// The same notice is not sent again within this time.
    pub repeat_after: Duration,
    /// The file that records that the cancel hint was shown.
    pub cancel_hint_marker: fn() -> PathBuf,
}

/// The launch state and notice limiter of one application, for a `static`.
pub struct LaunchNotices {
    spec: NoticeSpec,
    finished: AtomicBool,
    failed: AtomicBool,
    last: Mutex<Option<(&'static str, Instant)>>,
}

impl LaunchNotices {
    pub const fn new(spec: NoticeSpec) -> Self {
        Self {
            spec,
            finished: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            last: Mutex::new(None),
        }
    }

    /// Whether the engine has been warm once.
    pub fn finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    fn show(&self, key: &'static str) {
        {
            let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
            if last.is_some_and(|(seen, at)| seen == key && at.elapsed() < self.spec.repeat_after) {
                return;
            }
            *last = Some((key, Instant::now()));
        }
        (self.spec.send)(key);
    }

    fn show_cancel_saved_once(&self) {
        let shown = (self.spec.cancel_hint_marker)();
        if shown.exists() {
            return;
        }
        if let Err(error) = std::fs::write(&shown, b"") {
            telemetry::log_message("cancel_hint_mark_failed", &error.to_string());
        }
        self.show(self.spec.keys.cancel_saved);
    }

    fn finish(&self) {
        self.failed.store(false, Ordering::SeqCst);
        if !self.finished.swap(true, Ordering::SeqCst) {
            telemetry::log_message("voice_launch_finished", "engine warm; hotkeys live");
        }
    }
}

impl HostSurface for &'static LaunchNotices {
    fn cue(&self, cue: PillCue) {
        if matches!(cue, PillCue::Error { .. }) {
            self.show(self.spec.keys.failed);
        }
    }

    fn hotkey_pressed(&self) {
        if !self.finished() {
            self.show(if self.failed.load(Ordering::SeqCst) {
                self.spec.keys.failed
            } else {
                self.spec.keys.getting_ready
            });
        } else if crate::runtime::sidecar_running_lock_free() == Some(false) {
            self.show(self.spec.keys.getting_ready);
        }
    }

    fn launch_progress(&self) {
        self.failed.store(false, Ordering::SeqCst);
    }

    fn launch_failed(&self) {
        self.failed.store(true, Ordering::SeqCst);
    }
}

/// The log event and detail of a notice that was not shown; none when it was taken.
fn notice_failure<'a>(
    key: &'a str,
    reply: &'a Result<Value, String>,
) -> Option<(&'static str, &'a str)> {
    match reply {
        Ok(reply) if reply["status"] == "rejected" => Some(("voice_notice_rejected", key)),
        Ok(_) => None,
        Err(error) => Some(("voice_notice_failed", error)),
    }
}

/// Log what became of a sent notice, from its surface's reply or why it could not be asked.
pub fn log_notice_reply(key: &str, reply: Result<Value, String>) {
    if let Some((event, detail)) = notice_failure(key, &reply) {
        telemetry::log_message(event, detail);
    }
}

/// What [`NoticeShell`] needs besides the application handle.
pub struct NoticeShellSpec<R: Runtime> {
    pub notices: &'static LaunchNotices,
    /// Renderer event that carries a committed state.
    pub state_event: &'static str,
    pub events: ShellEventNames,
    pub emit: fn(&AppHandle<R>, &str, &Value) -> Result<(), String>,
    /// Told whether a recording runs, for the input hooks.
    pub set_recording_active: fn(bool),
    /// The error of a relaunch, which this application cannot do.
    pub no_relaunch: &'static str,
}

/// The [`DictationShell`] of an application whose only dictation surface is its notices.
pub struct NoticeShell<R: Runtime> {
    app: AppHandle<R>,
    spec: &'static NoticeShellSpec<R>,
}

impl<R: Runtime> NoticeShell<R> {
    pub fn shared(app: &AppHandle<R>, spec: &'static NoticeShellSpec<R>) -> Shell {
        Arc::new(Self {
            app: app.clone(),
            spec,
        })
    }
}

impl<R: Runtime> DictationShell for NoticeShell<R> {
    fn emit_state_mirrors(&self, state: &AppState) {
        (self.spec.set_recording_active)(matches!(state, AppState::Recording { .. }));
        let emitted = serde_json::to_value(state)
            .map_err(|error| error.to_string())
            .and_then(|state| (self.spec.emit)(&self.app, self.spec.state_event, &state));
        if let Err(error) = emitted {
            telemetry::log_message("emit_state_error", &error);
        }
    }

    fn emit_event(&self, event: ShellEvent) -> Result<(), String> {
        emit_shell_event(&self.app, event, &self.spec.events, self.spec.emit)
    }

    fn show_clipboard_recovery(&self, _transcript: &str) -> Result<(), String> {
        telemetry::log_message("clipboard_recovery", "transcript kept on the clipboard");
        let notices = self.spec.notices;
        notices.show(notices.spec.keys.clipboard_recovery);
        Ok(())
    }

    fn note_completed_transcript(&self) {}

    fn maybe_show_cancel_saved_hint(&self) {
        self.spec.notices.show_cancel_saved_once();
    }

    fn show_screenshot_notice(&self, _detail: Option<&str>) {
        let notices = self.spec.notices;
        notices.show(notices.spec.keys.screenshot_taken);
    }

    fn finish_launch(&self) {
        self.spec.notices.finish();
    }

    #[cfg(target_os = "windows")]
    fn note_start_error(&self, error: &str) {
        telemetry::log_message("voice_start_error", error);
    }

    fn relaunch_helper(&self, _reason: &str) -> Result<(), String> {
        Err(self.spec.no_relaunch.to_string())
    }

    fn exit_app(&self, code: i32) {
        self.app.exit(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static SENT: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    static NOTICES: LaunchNotices = LaunchNotices::new(NoticeSpec {
        keys: NoticeKeys {
            failed: "failed",
            getting_ready: "ready soon",
            clipboard_recovery: "clipboard",
            cancel_saved: "saved",
            screenshot_taken: "screenshot",
        },
        send: |key| SENT.lock().unwrap().push(key),
        repeat_after: Duration::from_secs(3600),
        cancel_hint_marker: || {
            std::env::temp_dir().join(format!("rightkit-cancel-hint-{}", std::process::id()))
        },
    });

    #[test]
    fn a_rejected_or_unsent_notice_is_a_failure() {
        let rejected = Ok(serde_json::json!({ "status": "rejected" }));
        assert_eq!(
            notice_failure("failed", &rejected),
            Some(("voice_notice_rejected", "failed"))
        );
        let unsent = Err("no surface".to_string());
        assert_eq!(
            notice_failure("failed", &unsent),
            Some(("voice_notice_failed", "no surface"))
        );
        let taken = Ok(serde_json::json!({ "status": "done" }));
        assert_eq!(notice_failure("failed", &taken), None);
    }

    #[test]
    fn an_early_shortcut_is_answered_once_and_by_the_launch_state() {
        let surface = &NOTICES;
        surface.hotkey_pressed();
        surface.hotkey_pressed();
        surface.launch_failed();
        surface.hotkey_pressed();
        surface.cue(PillCue::Recording);
        surface.launch_progress();
        surface.hotkey_pressed();
        NOTICES.show_cancel_saved_once();
        NOTICES.show_cancel_saved_once();
        assert!(!NOTICES.finished());
        NOTICES.finish();
        assert!(NOTICES.finished());
        let marker = (NOTICES.spec.cancel_hint_marker)();
        assert!(marker.exists());
        std::fs::remove_file(marker).unwrap();
        assert_eq!(
            *SENT.lock().unwrap(),
            ["ready soon", "failed", "ready soon", "saved"]
        );
    }
}
