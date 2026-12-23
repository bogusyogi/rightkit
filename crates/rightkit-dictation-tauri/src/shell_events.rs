//! Delivering a [`ShellEvent`] to the renderer: which event name each variant goes out under
//! (host supplied) and the main-thread hop of the push-to-talk preview.

use serde_json::Value;
use tauri::{AppHandle, Runtime};

use crate::shell::ShellEvent;

/// The host's renderer event names.
#[derive(Clone, Copy)]
pub struct ShellEventNames {
    pub wake_fired: &'static str,
    pub recording_level: &'static str,
    pub vad_status: &'static str,
    pub delivery_recorded: &'static str,
    pub onboarding_shortcut: &'static str,
    pub onboarding_fn: &'static str,
    pub onboarding_middle_click: &'static str,
    pub onboarding_ptt: &'static str,
}

/// Emit `event` through the host's `emit`. [`ShellEvent::OnboardingPtt`] is raised from an
/// input-hook thread, so it is emitted on the main thread as `{"down": ..}` and its completion is
/// called with the emit result; `Ok` here then means only that it was scheduled. A refused
/// schedule is `schedule_failed=<error>` and the completion is not called.
pub fn emit_shell_event<R: Runtime>(
    app: &AppHandle<R>,
    event: ShellEvent,
    names: &ShellEventNames,
    emit: fn(&AppHandle<R>, &str, &Value) -> Result<(), String>,
) -> Result<(), String> {
    match event {
        ShellEvent::WakeFired(payload) => emit(app, names.wake_fired, &payload),
        ShellEvent::RecordingLevel(payload) => emit(app, names.recording_level, &payload),
        ShellEvent::VadStatus(payload) => emit(app, names.vad_status, &payload),
        ShellEvent::DeliveryRecorded(payload) => emit(app, names.delivery_recorded, &payload),
        ShellEvent::OnboardingShortcut(payload) => emit(app, names.onboarding_shortcut, &payload),
        ShellEvent::OnboardingFn(payload) => emit(app, names.onboarding_fn, &payload),
        ShellEvent::OnboardingMiddleClick => emit(app, names.onboarding_middle_click, &Value::Null),
        ShellEvent::OnboardingPtt { down, complete } => {
            let handle = app.clone();
            let name = names.onboarding_ptt;
            app.run_on_main_thread(move || {
                let result = emit(&handle, name, &serde_json::json!({ "down": down }));
                complete.call(down, result);
            })
            .map_err(|error| format!("schedule_failed={error}"))
        }
    }
}
